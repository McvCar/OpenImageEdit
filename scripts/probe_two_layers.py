"""双图层白线复现探针（替代单图层 PNG 的旧探针）。

素材：probe-two-layers.psd（项目根目录，双图层）
  layers[1] = 深灰不透明底块（下方图层，select-layer:1 拖动它）
  layers[2] = 浅蓝硬边矩形（上方图层，不动，观察它的四边）

对比两种状态，确认白线只在「拖动中(GPU 三明治分层 smooth 采样)」出现，
「落定后(CPU 整图合成)」消失：
  hold   : select-layer:1;gpu-hold:dx,dy   —— 停在拖动中
  landed : select-layer:1;gpu-gesture:dx,dy —— 落定

判据只看画布内浅蓝矩形的四边紧邻外圈，不把窗口 UI / 棋盘格算进去。

usage: python scripts/probe_two_layers.py [--zoom=476] [--keep]
"""
from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import os
import re
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PSD = os.path.join(ROOT, "probe-two-layers.psd")
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_two_layers")
RECT = (70, 120, 200)   # 上层矩形源色
BG = (24, 28, 34)       # 下层深灰源色

user32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
PW_RENDERFULLCONTENT = 0x2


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
    if w <= 0 or h <= 0:
        return None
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
    gdi.DeleteObject(bmp)
    gdi.DeleteDC(mem)
    user32.ReleaseDC(hwnd, hdc)
    return img


def run(mode, zoom, dx, dy, script_suffix):
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = TMP
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(TMP, mode + ".log"), "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), PSD,
         "--script=zoom:%d;select-layer:1;%s" % (zoom, script_suffix)],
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
        proc.kill()
        proc.wait(timeout=10)
        log.close()


def edge_profile(img, label):
    from scipy import ndimage
    a = np.asarray(img).astype(int)
    src = np.array(RECT)
    # 严格匹配浅蓝源色，再取最大连通块（排除窗口 UI 里零星的蓝色控件）。
    mm = (np.abs(a - src).max(axis=2) < 12)
    labs, n = ndimage.label(mm)
    if n == 0:
        print(f"[{label}] 找不到矩形")
        return None
    sizes = ndimage.sum(mm, labs, range(1, n + 1))
    k = int(np.argmax(sizes)) + 1
    ys, xs = np.where(labs == k)
    if len(xs) < 200:
        print(f"[{label}] 最大蓝块太小 (n={len(xs)})")
        return None
    x0, x1, y0, y1 = int(xs.min()), int(xs.max()), int(ys.min()), int(ys.max())
    print(f"[{label}] 矩形 bbox=({x0},{y0})-({x1},{y1}) n={len(xs)}")
    cx = (x0 + x1) // 2
    prof = [(y, a[y, cx].tolist()) for y in range(max(0, y0 - 5), min(a.shape[0], y0 + 3))]
    print(f"[{label}] 上边缘 x={cx}: " + " | ".join(f"y{y}:{c}" for y, c in prof))
    # 四边紧邻外 1-4px：比深灰亮、且泛白(R/G/B 都明显抬高)的像素 = 可疑白线。
    band = np.zeros(a.shape[:2], dtype=bool)
    band[max(0, y0 - 4):y0, x0:x1 + 1] = True
    band[y1 + 1:y1 + 5, x0:x1 + 1] = True
    band[y0:y1 + 1, max(0, x0 - 4):x0] = True
    band[y0:y1 + 1, x1 + 1:x1 + 5] = True
    px = a[band]
    whiteish = px[(px > np.array(BG) + 70).all(axis=1)]
    print(f"[{label}] 四边外4圈泛白像素={len(whiteish)} / {len(px)}")
    return len(whiteish)


def main():
    keep = "--keep" in sys.argv
    zoom = 476
    for a in sys.argv:
        if a.startswith("--zoom="):
            zoom = int(a.split("=", 1)[1])
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    try:
        user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass

    # ★关键：gpu-hold 用真实显示比例(zoom/100)，gpu-gesture 硬编码 scale=1。
    #   要对齐两者的图像坐标位移，gesture 的 dx/dy 必须乘上 zoom/100。
    dx, dy = 24, 16
    scale = zoom / 100.0
    hold = run("hold", zoom, dx, dy, f"gpu-hold:{dx},{dy}")
    gdx, gdy = dx * scale, dy * scale
    landed = run("landed", zoom, gdx, gdy, f"gpu-gesture:{gdx:.1f},{gdy:.1f}")

    print("PSD:", PSD)
    edge_profile(hold, f"拖动中 zoom={zoom}") if hold else None
    edge_profile(landed, f"落定后 zoom={zoom}") if landed else None

    # 可靠判据：同一位置「拖动中 vs 落定后」的像素 diff。
    # 白线 = GPU 分层路径在矩形边缘引入的额外亮像素，落定后(CPU 整图合成)消失。
    # 只看矩形本体 + 边缘外 6px 环带，排除选中框/底层位移的干扰。
    ring_diff = None
    if hold and landed:
        h = np.asarray(hold).astype(int)
        l = np.asarray(landed).astype(int)
        d = np.abs(h - l).max(axis=2)
        mm = (np.abs(h - np.array(RECT)).max(axis=2) < 12)
        from scipy import ndimage
        labs, n = ndimage.label(mm)
        sizes = ndimage.sum(mm, labs, range(1, n + 1))
        k = int(np.argmax(sizes)) + 1
        ys, xs = np.where(labs == k)
        x0, x1, y0, y1 = int(xs.min()), int(xs.max()), int(ys.min()), int(ys.max())
        ring = np.zeros(d.shape[:2], dtype=bool)
        ring[y0 - 6:y1 + 7, x0 - 6:x1 + 7] = True
        body = np.zeros(d.shape[:2], dtype=bool)
        body[y0:y1 + 1, x0:x1 + 1] = True
        ring_diff = int((d[ring] > 8).sum())
        body_diff = int((d[body] > 8).sum())
        print(f"\n[diff] 矩形边缘环带 diff>8: {ring_diff} / {ring.sum()}")
        print(f"[diff] 矩形内部     diff>8: {body_diff} / {body.sum()}")

    if keep:
        if hold:
            hold.save(os.path.join(TMP, "hold.png"))
        if landed:
            landed.save(os.path.join(TMP, "landed.png"))
        print("artifacts ->", TMP)
    else:
        shutil.rmtree(TMP, ignore_errors=True)

    if ring_diff is not None:
        print("结论:", "边缘有差异 -> 复现白线" if ring_diff > 0 else "边缘零差异 -> 当前版本无白线")


if __name__ == "__main__":
    main()
