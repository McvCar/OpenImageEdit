"""T0-3 基线采集（只读，不改产品代码）。

采四项：
1. 撤销历史内存峰值：4K 图连续擦除 50 次，采样进程 WorkingSet 峰值。
2. %TEMP% 下 imageedit-* 文件数量与总字节，编辑一轮后复测。
3. 三条热路径耗时（打开 4K / 拖动 100% / 保存），各若干次取中位数。
4. cargo test --workspace 通过数与耗时由调用方另行记录。

用法：python scripts/collect_baseline.py [exe]
输出：docs/baseline-2026-11-30.md 的素材数字（打印到 stdout，人工落盘）。
"""
from __future__ import annotations

import glob
import json
import os
import shutil
import statistics
import subprocess
import tempfile
import time

import psutil

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
EXE = os.environ.get("IMAGEEDIT_EXE") or os.path.join(
    ROOT, "target", "debug", "imageedit.exe")
QT_BIN = r"D:\Qt\6.8.3\msvc2022_64\bin"
SRC4K = os.path.join(ROOT, "bench-data", "medium-4000x3000.jpg")
TMP = os.environ.get("TEMP", ".")


def env_with_qt():
    env = dict(os.environ)
    env["PATH"] = QT_BIN + os.pathsep + env.get("PATH", "")
    return env


def temp_stat():
    files = glob.glob(os.path.join(TMP, "imageedit-*"))
    total = 0
    for f in files:
        try:
            total += os.path.getsize(f)
        except OSError:
            pass
    return len(files), total


def run_collect(tag, script, poll_ws=False, timeout=180):
    """启动实例执行 script，返回结果事件 + 可选的工作集峰值。"""
    dst = os.path.join(TMP, "baseline_%s.jpg" % tag)
    shutil.copyfile(SRC4K, dst)
    logp = os.path.join(TMP, "baseline_%s.log" % tag)
    with open(logp, "w", encoding="utf-8") as log:
        p = subprocess.Popen(
            [EXE, dst, "--script=" + script, "--auto-quit"],
            stdout=log, stderr=subprocess.STDOUT, env=env_with_qt())
        peak_ws = 0
        t0 = time.perf_counter()
        done = False
        while time.perf_counter() - t0 < timeout:
            try:
                text = open(logp, encoding="utf-8", errors="replace").read()
            except OSError:
                text = ""
            if poll_ws and p.poll() is None:
                try:
                    ws = getattr(psutil.Process(p.pid).memory_info(), "wset", 0)
                    peak_ws = max(peak_ws, ws or 0)
                except Exception:
                    pass
            if "script-done" in text:
                done = True
                # 稍等让峰值采样追上历史提交
                if poll_ws:
                    for _ in range(20):
                        try:
                            ws = getattr(psutil.Process(p.pid).memory_info(), "wset", 0)
                            peak_ws = max(peak_ws, ws or 0)
                        except Exception:
                            pass
                        time.sleep(0.02)
                break
            time.sleep(0.03)
        if p.poll() is None:
            p.kill()
            try:
                p.wait(timeout=5)
            except Exception:
                pass
    ev = []
    for line in open(logp, encoding="utf-8", errors="replace"):
        line = line.strip()
        if line.startswith("{"):
            try:
                ev.append(json.loads(line))
            except json.JSONDecodeError:
                pass
    return ev, peak_ws, done, (time.perf_counter() - t0) * 1000


def ms_of(ev, event):
    for e in ev:
        if e.get("event") == event and "ms" in e:
            return e["ms"]
    return None


def main():
    print("=== T0-3 基线采集 %s ===" % time.strftime("%Y-%m-%d %H:%M"))
    print("exe:", EXE)
    print("素材:", SRC4K)

    # 1. 临时文件基线
    n0, b0 = temp_stat()
    print("\n[临时文件] 编辑前: %d 个 / %.1f MB" % (n0, b0 / 1048576))

    # 2. 撤销历史内存峰值：50 次擦除（每次不同位置，避免空操作被跳过）
    ops = []
    for i in range(50):
        x = 200 + (i % 10) * 300
        y = 200 + (i // 10) * 400
        ops.append("erase:%d,%d,120,120" % (x, y))
    ev, peak_ws, done, _ = run_collect("undo50", ";".join(ops), poll_ws=True)
    print("[撤销内存] 50 次擦除完成=%s 工作集峰值=%.1f MB" %
          (done, peak_ws / 1048576))
    info = [e for e in ev if e.get("event") == "script-done"]
    if info:
        print("  script-done: undo=%s history 相关=%s" %
              (info[-1].get("undo"), info[-1].get("history", "n/a")))

    # 3. 临时文件编辑后复测
    n1, b1 = temp_stat()
    print("[临时文件] 编辑后: %d 个 / %.1f MB (增 %d 个 / %.1f MB)" %
          (n1, b1 / 1048576, n1 - n0, (b1 - b0) / 1048576))

    # 4. 三条热路径耗时，各 3 次
    for label, script, event, use_wall in [
        ("打开 4K", "", "qml-loaded", False),
        ("拖动 100%", "zoom:100;gpu-gesture:40,30", None, True),
        ("保存", "erase:200,200,120,120;save", "save-started", False),
    ]:
        samples = []
        for _ in range(3):
            ev, _, d, wall = run_collect("hot", script or "transform-state")
            v = wall if use_wall else ms_of(ev, event)
            if v is not None:
                samples.append(v)
        if samples:
            print("[热路径] %-10s 中位=%.1f ms  样本=%s" %
                  (label, statistics.median(samples),
                   [round(x, 1) for x in samples]))


if __name__ == "__main__":
    main()
