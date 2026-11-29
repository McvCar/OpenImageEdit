"""决定性探针：白底 + 硬边蓝矩形，对比「拖动中(GPU三明治)」vs「落定后(CPU帧)」
矩形四边的像素，确认白线是否来自分层 alpha 侵蚀。

用户场景：白色底图上有个刚切出来的浅蓝硬边矩形，拖它下面的图层时矩形
四边出现白线，放手后消失。GPU 三明治把矩形单独烘到透明底(above纹理)，
QML smooth 分层采样可能侵蚀边缘 alpha → 露出白底 → 白线；CPU 落定帧是
一整张合成图(边缘已合成到白底,alpha=255) → 无白线。

usage: python scripts/probe_white_edge_split.py [--keep]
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
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_white_edge_split")
PSD = os.path.join(TMP, "split.psd")
W, H = 800, 600
RECT = dict(top=140, left=200, w=340, h=260)   # 浅蓝硬边矩形
MOVER = dict(top=60, left=60, w=100, h=80)     # 下层小方块(拖动的活动层)
BG = (250, 250, 250)       # 白色底
SRC = (110, 180, 235)      # 浅蓝矩形
MOVER_C = (220, 60, 60)

user32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
PW_RENDERFULLCONTENT = 0x2


def make_psd():
    sys.path.insert(0, os.path.join(ROOT, "scripts"))
    import make_psd_fixture as mk

    def composite_channel(width, height, channel, alpha=255):
        v = BG[channel] if channel < 3 else 255
        return bytes([v]) * (width * height)
    mk.composite_channel = composite_channel

    def channel_data(layer, ci):
        w, h = layer["w"], layer["h"]
        out = bytearray(mk.U16(0))
        if layer["name"] == "top":
            v = SRC[ci] if ci < 3 else 255
        else:
            v = MOVER_C[ci] if ci < 3 else 255
        out += bytes([v]) * (w * h)
        return bytes(out)
    mk.channel_data = channel_data
    mk.write_psd(PSD, W, H, [
        dict(name="top", top=RECT["top"], left=RECT["left"], w=RECT["w"], h=RECT["h"]),
        dict(name="mover", top=MOVER["top"], left=MOVER["left"], w=MOVER["w"], h=MOVER["h"]),
    ])


class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [("biSize", ctypes.c_uint32), ("biWidth", ctypes.c_int32),
                ("biHeight", ctypes.c_int32), ("biPlanes", ctypes.c_uint16),
                ("biBitCount", ctypes.c_uint16), ("biCompression", ctypes.c_uint32),
                ("biSizeImage", ctypes.c_uint32), ("biXPelsPerMeter", ctypes.c_int32),
                ("biYPelsPerMeter", ctypes.c_int32), ("biClrUsed", ctypes.c_uint32),
                ("biClrImportant", ctypes.c_uint32)]


class BITMAPINFO(ctypes.Structure):
    _fields_ = [("bmiHeader", BITMAPINFOHEADER), ("bmiColors", ctypes.c_uint32 * 3)]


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


def run(mode, script_suffix):
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = TMP
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(TMP, mode + ".log"), "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), PSD,
         "--script=zoom:476;select-layer:1;" + script_suffix],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    try:
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 12:
            hwnd = find_main_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        time.sleep(4)
        return grab(hwnd) if hwnd else None
    finally:
        proc.kill(); proc.wait(timeout=10); log.close()


def edge_profile(img, label):
    a = np.asarray(img).astype(int)
    src = np.array(SRC)
    # 找浅蓝矩形：接近 SRC 的像素
    mm = (np.abs(a - src).max(axis=2) < 30)
    ys, xs = np.where(mm)
    if len(xs) < 100:
        print(f"{label}: 找不到矩形 (n={len(xs)})")
        return
    x0, x1, y0, y1 = xs.min(), xs.max(), ys.min(), ys.max()
    print(f"{label}: 矩形 bbox=({x0},{y0})-({x1},{y1}) n={len(xs)}")
    cx = (x0 + x1) // 2
    # 上边缘：从矩形上方 3px 到内部 3px，逐行采样中间列
    print(f"  上边缘 x={cx}:")
    for y in range(y0 - 3, y0 + 4):
        if 0 <= y < a.shape[0]:
            print(f"    y={y}: {a[y, cx].tolist()}")
    # 判断边缘外一圈是否有「比底图白(250)略暗但比矩形亮」的过渡带(侵蚀痕迹)
    # 白线=边缘出现接近白(>235)且紧邻矩形的像素
    band = a[max(0,y0-2):y0, x0:x1+1]
    bright = (band.min(axis=2) > 200).sum() if band.size else 0
    print(f"  上边缘外2行亮像素(>200): {bright}")


def main():
    keep = "--keep" in sys.argv
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    make_psd()
    try:
        user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass

    drag = run("hold", "gpu-hold:20,12")
    landed = run("gesture", "gpu-gesture:20,12")

    if drag:
        drag.save(os.path.join(TMP, "drag.png"))
        edge_profile(drag, "拖动中(GPU三明治)")
    if landed:
        landed.save(os.path.join(TMP, "landed.png"))
        edge_profile(landed, "落定后(CPU帧)")

    if keep:
        print("artifacts ->", TMP)
    else:
        shutil.rmtree(TMP, ignore_errors=True)


if __name__ == "__main__":
    main()
