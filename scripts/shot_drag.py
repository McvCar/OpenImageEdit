"""抓一张「拖动中」的窗口图 + 一张静止图，供人眼核对（调试用）。

usage: python scripts/shot_drag.py <zoom> <axis>  ->  %TEMP%/shot_drag/*.png
"""
from __future__ import annotations

import ctypes
import os
import shutil
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import probe_drag_mouse as P


def main() -> int:
    pct = int(sys.argv[1]) if len(sys.argv) > 1 else 25
    axis = sys.argv[2] if len(sys.argv) > 2 else "x"
    out = os.path.join(P.TMP, "shots")
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out, exist_ok=True)
    tmp = os.path.join(P.TMP, "shotsrun")
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp, exist_ok=True)
    psd = os.path.join(tmp, "circle.psd")
    P.make_fixture(psd)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = tmp
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(P.ROOT, "target", "debug", "imageedit.exe"), psd,
         "--script-after-paint=zoom:%d;select-layer:1" % pct,
         "--script-delay=900"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
    try:
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 15:
            hwnd = P.find_main_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        time.sleep(2.4)
        img = P.grab(hwnd)
        img.save(os.path.join(out, "still.png"))
        ref = P.measure(img)
        print("still bbox", ref)
        off = P.client_offset(hwnd)
        cx = ref["x0"] + ref["w"] // 2 - off[0]
        cy = ref["y0"] + ref["h"] // 2 - off[1]
        dx, dy = (P.DRAG[0], 0) if axis == "x" else (0, P.DRAG[1])
        P.post(hwnd, P.WM_MOUSEMOVE, cx, cy)
        time.sleep(0.06)
        P.post(hwnd, P.WM_LBUTTONDOWN, cx, cy, P.MK_LBUTTON)
        time.sleep(0.08)
        for i in range(1, 21):
            P.post(hwnd, P.WM_MOUSEMOVE, cx + dx * i / 20, cy + dy * i / 20,
                   P.MK_LBUTTON)
            time.sleep(0.035)
        time.sleep(0.1)
        img = P.grab(hwnd)
        img.save(os.path.join(out, "drag.png"))
        m = P.measure(img)
        print("drag  bbox", m)
        P.post(hwnd, P.WM_LBUTTONUP, cx + dx, cy + dy, 0)
        time.sleep(0.5)
        print("out ->", out)
    finally:
        proc.kill()
        proc.wait(timeout=10)
    return 0


if __name__ == "__main__":
    sys.exit(main())
