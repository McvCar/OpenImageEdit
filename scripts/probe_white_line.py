"""决定性白线探针：复现用户「切出矩形块→拖底层→矩形四边白线」。

用户确认：按住低层图层不放手就一直有白线；切出的是矩形图片块（直边）；
所有图片都能复现（给了 probe_move_group_state.png：深灰底+蓝块+红块）。

流程（脚本 op 串联）：
  sel-rect:40,40,261,201  框住蓝块
  cut-sel                  切成独立图层(layers[1])，底层被挖空
  unlock-base             解开背景锁，允许选它
  select-layer:0          选中底层（用户拖的是「比切出层更底」的）
  gpu-hold:30,20          停在拖动中（不落定）
然后进程存活期 PrintWindow 抓屏，检查切出的蓝块四边有没有白/亮线。

usage: python scripts/probe_white_line.py [--keep]
"""
from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import os
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_white_line")
SRC_IMG = os.path.join(ROOT, "probe_move_group_state.png")
# 蓝块在原图 40,40 - 261,201（脚本 cut 后 layers[1]）
BLUE = (70, 120, 200)
BG = (24, 28, 34)

user32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
PW_RENDERFULLCONTENT = 0x2


def find_main_window(pid):
    found = []
    @ctypes.WINFUNCTYPE(ctypes.c_bool, wt.HWND, wt.LPARAM)
    def cb(hwnd, _l):
        wpid = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(wpid))
        if wpid.value == pid and user32.IsWindowVisible(hwnd):
            r = wt.RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(r))
            if (r.right - r.left) > 0 and (r.bottom - r.top) > 0:
                found.append(((r.right - r.left) * (r.bottom - r.top), hwnd))
        return True
    user32.EnumWindows(cb, 0)
    return max(found)[1] if found else None


class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [("biSize", ctypes.c_uint32), ("biWidth", ctypes.c_int32),
                ("biHeight", ctypes.c_int32), ("biPlanes", ctypes.c_uint16),
                ("biBitCount", ctypes.c_uint16), ("biCompression", ctypes.c_uint32),
                ("biSizeImage", ctypes.c_uint32), ("biXPelsPerMeter", ctypes.c_int32),
                ("biYPelsPerMeter", ctypes.c_int32), ("biClrUsed", ctypes.c_uint32),
                ("biClrImportant", ctypes.c_uint32)]


class BITMAPINFO(ctypes.Structure):
    _fields_ = [("bmiHeader", BITMAPINFOHEADER), ("bmiColors", ctypes.c_uint32 * 3)]


def grab(hwnd):
    r = wt.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(r))
    w, h = r.right - r.left, r.bottom - r.top
    hdc = user32.GetWindowDC(hwnd)
    mem = gdi.CreateCompatibleDC(hdc)
    bmp = gdi.CreateCompatibleBitmap(hdc, w, h)
    gdi.SelectObject(mem, bmp)
    user32.PrintWindow(hwnd, mem, PW_RENDERFULLCONTENT)
    bmi = BITMAPINFO()
    bmi.bmiHeader.biSize = ctypes.sizeof(BITMAPINFOHEADER)
    bmi.bmiHeader.biWidth = w
    bmi.bmiHeader.biHeight = -h
    bmi.bmiHeader.biPlanes = 1
    bmi.bmiHeader.biBitCount = 32
    bmi.bmiHeader.biCompression = 0
    buf = ctypes.create_string_buffer(w * h * 4)
    gdi.GetDIBits(mem, bmp, 0, h, buf, ctypes.byref(bmi), 0)
    img = Image.frombuffer("RGBA", (w, h), buf.raw, "raw", "BGRA", 0, 1).convert("RGB")
    gdi.DeleteObject(bmp); gdi.DeleteDC(mem); user32.ReleaseDC(hwnd, hdc)
    return img


def main():
    keep = "--keep" in sys.argv
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    try:
        user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass

    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = TMP
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    zoom = 100
    for a in sys.argv:
        if a.startswith("--zoom="):
            zoom = int(a.split("=", 1)[1])
    script = (f"zoom:{zoom};sel-rect:40,40,261,201;cut-sel;unlock-base;"
              f"select-layer:0;gpu-hold:30,20")
    log = open(os.path.join(TMP, "run.log"), "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), SRC_IMG,
         "--script=" + script], stdout=log, stderr=subprocess.STDOUT, env=env)
    screen = None
    try:
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 12:
            hwnd = find_main_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        time.sleep(4)
        print("hwnd:", hwnd)
        if hwnd:
            screen = grab(hwnd)
    finally:
        proc.kill(); proc.wait(timeout=10); log.close()

    lt = open(os.path.join(TMP, "run.log"), encoding="utf-8", errors="replace").read()
    import re
    print("gpu-hold:", re.findall(r'"event":"gpu-hold","began":(\w+)', lt))
    print("gpu-begin:", re.findall(r'"event":"gpu-begin","index":(\d+)', lt))

    if screen:
        screen.save(os.path.join(TMP, "screen.png"))
        a = np.asarray(screen).astype(int)
        # 找纯蓝块（B 高、G 中、R 低）：RGB≈(70,120,200)
        mm = (a[:, :, 2] > 170) & (a[:, :, 1] > 95) & (a[:, :, 1] < 150) & (a[:, :, 0] < 110)
        ys, xs = np.where(mm)
        print("blue px:", len(xs))
        if len(xs) > 500:
            x0, x1, y0, y1 = int(xs.min()), int(xs.max()), int(ys.min()), int(ys.max())
            print("blue bbox:", (x0, y0, x1, y1), "size", (x1 - x0 + 1, y1 - y0 + 1))
            # 上边缘：在蓝块正上方几行找异常亮/白像素（白线）
            cy = (x0 + x1) // 2
            print("上边缘竖切 x=%d:" % cy)
            for y in range(y0 - 5, y0 + 3):
                if 0 <= y < a.shape[0]:
                    print("  y=%d %s" % (y, a[y, cy].tolist()))
            # 统计四条边外1圈里「比底色(24,28,34)亮很多」的像素(白线)
            border = np.zeros(a.shape[:2], dtype=bool)
            border[max(0,y0-2):y0, x0:x1+1] = True
            border[y1+1:y1+3, x0:x1+1] = True
            border[y0:y1+1, max(0,x0-2):x0] = True
            border[y0:y1+1, x1+1:x1+3] = True
            px = a[border]
            bright = ((px > np.array(BG) + 40).any(axis=1)).sum()
            print("四边外2圈亮像素:", int(bright), "/", len(px))

    if keep:
        print("artifacts ->", TMP)
    else:
        shutil.rmtree(TMP, ignore_errors=True)


if __name__ == "__main__":
    main()
