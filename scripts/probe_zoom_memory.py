"""测各缩放档的进程常驻内存(WorkingSet/Private),定位「缩放越大越卡」是否回归.

起独立 --script 实例(跳过单实例,不影响用户窗口),加载 cao.jpg(3840x2160),
用 zoom:N 触发预览渲染,等 script-done 后读 RSS/WS,再杀掉.

若 zoom>100% 后内存仍单调上涨 -> preview_target 的 canvas cap 没生效或有泄漏.
"""
from __future__ import annotations

import glob
import os
import shutil
import subprocess
import time

import psutil

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_zoom_memory")
IMG = r"D:/Users/Pictures/cao.jpg"
ZOOMS = [25, 50, 75, 100, 150, 200, 400, 800]


def measure(zoom: int):
    d = os.path.join(TMP, f"z{zoom}")
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d, exist_ok=True)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = d
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(d, "run.log"), "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), IMG,
         f"--script=zoom:{zoom}", "--no-restore-tool"],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    rss = ws = priv = -1
    done = False
    try:
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 25:
            text = open(os.path.join(d, "run.log"), encoding="utf-8",
                        errors="replace").read()
            if "script-done" in text and "zoom" in text:
                done = True
                break
            time.sleep(0.1)
        # 稳定 1.2s 后采样(等 Qt 解码/缓存落定)
        time.sleep(1.2)
        try:
            p = psutil.Process(proc.pid)
            mi = p.memory_info()
            rss, ws = mi.rss, getattr(mi, "wset", -1)
            priv = getattr(mi, "private", -1)
        except Exception as e:
            print("  采样失败", e)
    finally:
        proc.kill()
        try:
            proc.wait(timeout=10)
        except Exception:
            pass
        log.close()
    return rss, ws, priv, done


def mb(v):
    return f"{v/1048576:8.1f}" if v >= 0 else "     n/a"


def main():
    print("zoom |     RSS(MB) |      WS(MB) |   Private(MB) | done")
    print("-----+------------+------------+---------------+-----")
    rows = []
    for z in ZOOMS:
        rss, ws, priv, done = measure(z)
        rows.append((z, rss, ws, priv))
        print(f"{z:4d} | {mb(rss)} | {mb(ws)} | {mb(priv)} | {done}")
    # 结论: 100% 之后 target 封顶, RSS 增长应趋平
    base = next((r for z, r, _, _ in rows if z == 100), None)
    hi = next((r for z, r, _, _ in rows if z == 400), None)
    if base and hi and base > 0:
        growth = (hi - base) / 1048576
        print(f"\n100% -> 400% RSS 增长: {growth:+.1f} MB "
              f"({'异常: 仍在涨' if growth > 40 else '正常: 已封顶'})")


if __name__ == "__main__":
    main()
