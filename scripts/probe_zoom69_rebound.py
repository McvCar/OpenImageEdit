"""69% 缩放: 方向键 nudge 1px 后 GPU 帧与 CPU 落定帧同位置(不弹回).

用户视频现象: 69% 缩放选中图层, 左右键反复移动 1px, 在特定位置
无论往哪个方向移动都会"重置到原来位置"——图层动一下又弹回.

根因: GPU 帧位移用 round(dx*disp_scale*dpr) (相对位移取整), CPU 落定
帧把活动层放在 floor(offset*sx) (绝对位置). 69% 下 offset=96->97:
  floor(96*.69)=66, floor(97*.69)=66  -> CPU 落定位移 0
  round(1*.69)=1                      -> GPU 帧动 1px
  松开后 GPU 帧消失, CPU 帧画回 66 -> 视觉上"弹回原位".
  某些 offset 下左右两个方向都会命中 (见 geom.rs 数值表).

本探针从 nudge-gesture 日志读 gpuRectBeforeEnd.x (GPU 帧位移), 与
CPU 落点差 floor((off+dx)*s)-floor(off*s) * disp/sx 对比, 断言相等.
"""
from __future__ import annotations

import glob
import json
import math
import os
import re
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_zoom69_rebound")

CANVAS_W, CANVAS_H = 1200, 800
SIZE = 300
S = 0.69  # 69% 逻辑缩放 (dpr=1, 无 cap: sx = disp = 0.69)


def make_fixture(path: str, offset: int):
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import make_psd_fixture as mk
    mk.write_psd(path, CANVAS_W, CANVAS_H,
                 [dict(name="rect", top=100, left=offset, w=SIZE, h=220,
                       color=(220, 40, 40), blend=b"norm")])


def run(tag: str, offset: int, dx: int):
    d = os.path.join(TMP, tag)
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d, exist_ok=True)
    psd = os.path.join(d, "rect.psd")
    make_fixture(psd, offset)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = d
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    script = "select-layer:1;zoom:69;nudge-gesture:%d,0,1" % dx
    log = open(os.path.join(d, "run.log"), "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), psd,
         "--script=" + script, "--no-restore-tool"],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    try:
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 20:
            text = open(os.path.join(d, "run.log"), encoding="utf-8",
                        errors="replace").read()
            # script-done 在 nudge-gesture 之后, 标志整行已完整 flush.
            if "script-done" in text:
                break
            time.sleep(0.05)
        time.sleep(0.3)
    finally:
        proc.kill()
        try:
            proc.wait(timeout=10)
        except Exception:
            pass
        log.close()
    text = open(os.path.join(d, "run.log"), encoding="utf-8", errors="replace").read()
    for line in reversed(text.splitlines()):
        if '"event":"nudge-gesture"' in line:
            # 日志里 offset:(97,100) 是 Rust tuple, 非合法 JSON —— 不能整体
            # json.loads, 用正则抠出需要的字段.
            ev = {"began": False, "gpuRectBeforeEnd": {}}
            mb = re.search(r'"began":(true|false)', line)
            ev["began"] = bool(mb and mb.group(1) == "true")
            mx = re.search(r'"gpuRectBeforeEnd":\{"x":(-?[\d.]+)', line)
            ev["gpuRectBeforeEnd"] = {"x": float(mx.group(1)) if mx else 0.0}
            return ev
    return None


def cpu_landing_shift(offset: int, dx: int, s: float) -> float:
    return math.floor((offset + dx) * s + 1e-6) - math.floor(offset * s + 1e-6)


def main():
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    # 触发点: offset=96 右移(dx=1) CPU落点0; offset=97 左移(dx=-1) CPU落点0.
    # 对照点: offset=95 右移 CPU落点1; offset=97 右移 CPU落点1.
    cases = [
        ("rebound-right", 96, 1),
        ("rebound-left", 97, -1),
        ("normal-right", 95, 1),
        ("normal-left", 98, -1),
    ]
    ok = True
    for tag, offset, dx in cases:
        ev = run(tag, offset, dx)
        print("---- %s (offset=%d dx=%+d) ----" % (tag, offset, dx))
        if not ev:
            print("  RESULT: FAIL - 无 nudge-gesture 日志")
            ok = False
            continue
        gpu_rect = ev.get("gpuRectBeforeEnd", {})
        gpu_x = float(gpu_rect.get("x", 0))
        cpu = cpu_landing_shift(offset, dx, S)  # disp/sx=1, 逻辑==纹理像素
        print("  began=%s gpuRect.x=%+.3f  CPU落点位移=%+.3f" %
              (ev.get("began"), gpu_x, cpu))
        if abs(gpu_x - cpu) < 1e-6:
            print("  RESULT: PASS - GPU帧与落定帧同位置(不弹回)")
        else:
            print("  RESULT: FAIL - GPU帧位移 %.3f != 落定 %.3f (会弹回)" % (gpu_x, cpu))
            ok = False
    print()
    print("== 总结: %s ==" % ("ALL PASS" if ok else "HAS FAIL"))
    print("artifacts ->", TMP)


if __name__ == "__main__":
    main()
