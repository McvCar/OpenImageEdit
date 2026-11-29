"""用 cao.jpg 真实素材验证「放手边缘重绘」：gpu-hold vs gpu-gesture 屏幕 diff。

场景：cao.jpg 椭圆切出（人物块）→ 29% fit → 零位移拖动
  - gpu-hold:0,0,disp 停在拖动中（GPU 三纹理显示）
  - gpu-gesture:0,0 落定（CPU preview 显示）
零位移下两者应逐像素一致；若只有边缘不同 → 采样条件不一致。

用法：python scripts/probe_cao_edge_diff.py [--zoom=29] [--keep]
"""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

import ctypes
import ctypes.wintypes as wt

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = r"D:\Users\Pictures\cao.jpg"
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_cao_edge_diff")
user32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
PW_RENDERFULLCONTENT = 0x2


class BIH(ctypes.Structure):
    _fields_ = [("biSize", ctypes.c_uint32), ("biWidth", ctypes.c_int32),
                ("biHeight", ctypes.c_int32), ("biPlanes", ctypes.c_uint16),
                ("biBitCount", ctypes.c_uint16), ("biCompression", ctypes.c_uint32),
                ("biSizeImage", ctypes.c_uint32), ("biXPelsPerMeter", ctypes.c_int32),
                ("biYPelsPerMeter", ctypes.c_int32), ("biClrUsed", ctypes.c_uint32),
                ("biClrImportant", ctypes.c_uint32)]


class BI(ctypes.Structure):
    _fields_ = [("bmiHeader", BIH), ("bmiColors", ctypes.c_uint32 * 3)]


def find_window(pid):
    found = []
    @ctypes.WINFUNCTYPE(ctypes.c_bool, wt.HWND, wt.LPARAM)
    def cb(hwnd, _):
        wpid = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(wpid))
        if wpid.value == pid and user32.IsWindowVisible(hwnd):
            r = wt.RECT(); user32.GetWindowRect(hwnd, ctypes.byref(r))
            if r.right > r.left and r.bottom > r.top:
                found.append(((r.right-r.left)*(r.bottom-r.top), hwnd))
        return True
    user32.EnumWindows(cb, 0)
    return max(found)[1] if found else None


def grab(hwnd):
    r = wt.RECT(); user32.GetWindowRect(hwnd, ctypes.byref(r))
    w, h = r.right-r.left, r.bottom-r.top
    if w <= 0 or h <= 0:
        return None
    hdc = user32.GetWindowDC(hwnd); mem = gdi.CreateCompatibleDC(hdc)
    bmp = gdi.CreateCompatibleBitmap(hdc, w, h)
    gdi.SelectObject(mem, bmp)
    user32.PrintWindow(hwnd, mem, PW_RENDERFULLCONTENT)
    bmi = BI(); bmi.bmiHeader.biSize = ctypes.sizeof(BIH)
    bmi.bmiHeader.biWidth = w; bmi.bmiHeader.biHeight = -h
    bmi.bmiHeader.biPlanes = 1; bmi.bmiHeader.biBitCount = 32
    buf = ctypes.create_string_buffer(w*h*4)
    gdi.GetDIBits(mem, bmp, 0, h, buf, ctypes.byref(bmi), 0)
    im = Image.frombuffer("RGBA", (w, h), buf.raw, "raw", "BGRA", 0, 1).convert("RGB")
    gdi.DeleteObject(bmp); gdi.DeleteDC(mem); user32.ReleaseDC(hwnd, hdc)
    return im


def run(mode, zoom, keep):
    d = os.path.join(TMP, mode)
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d, exist_ok=True)
    sp = os.path.join(d, "cao.jpg")
    shutil.copy(SRC, sp)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = d
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(d, "run.log"), "w", encoding="utf-8")
    # 椭圆切出人物块；零位移；hold 用真实 disp，gesture 硬编码 1.0（target 都是 canvas，无妨）
    x0, y0, x1, y1 = 1327, 643, 2527, 1443
    disp = zoom / 100.0
    if mode == "hold":
        drag = "gpu-hold:0,0,%.6f" % disp
    else:
        drag = "gpu-gesture:0,0,%.6f" % disp   # 同 disp，干净 A/B
    script = "zoom:%d;unlock-base;sel-ellipse:%d,%d,%d,%d;cut-sel;sel-none;%s" % (
        zoom, x0, y0, x1, y1, drag)
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), sp,
         "--script=" + script],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    screen = None
    try:
        try:
            user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
        except Exception:
            pass
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 15:
            hwnd = find_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        time.sleep(4)
        if hwnd:
            screen = grab(hwnd)
            if keep and screen:
                screen.save(os.path.join(d, "screen.png"))
    finally:
        proc.kill()
        try: proc.wait(timeout=10)
        except Exception: pass
        log.close()
    return d, screen


def main():
    keep = "--keep" in sys.argv
    zoom = 29
    for a in sys.argv:
        if a.startswith("--zoom="):
            zoom = int(a.split("=", 1)[1])
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    hd, hs = run("hold", zoom, keep)
    ld, ls = run("land", zoom, keep)
    if not hs or not ls:
        print("抓屏失败"); return
    if hs.size != ls.size:
        print("屏幕尺寸不同", hs.size, ls.size); return
    a = np.asarray(hs).astype(int); b = np.asarray(ls).astype(int)
    d = np.abs(a-b).max(axis=2)
    print("hold vs land: diff>0:", (d>0).sum(), " diff>10:", (d>10).sum(),
          " diff>30:", (d>30).sum(), " max:", d.max())
    ys, xs = np.where(d>10)
    if len(xs):
        print("  diff bbox:", (xs.min(), ys.min(), xs.max(), ys.max()))
    # 保存 diff 可视化
    vis = a.copy(); vis[d>10] = [255, 0, 0]
    Image.fromarray(vis.astype(np.uint8)).save(os.path.join(TMP, "diff.png"))
    print("artifacts ->", TMP)


if __name__ == "__main__":
    main()
