"""忠实复现用户场景：cao.jpg 真实照片 + 椭圆/矩形切出 + 29% 缩放 + 真鼠标拖动。

用户报告：拖动从选区切出的图层，放手后沿移动轴细微缩放；窗口缩放 29%。
之前纯色块探针量到的「腰斩」是智能吸附参考线（品红线）把连通块切开的
测量假象。本探针改用真实照片，并：
  - 避开吸附对齐位置（用非整除位移，且带随机偏移）
  - 抓 still / 拖动中多帧 / after 三态屏幕，目视 + 图像相关比对
用法：python scripts/probe_cao_drag.py [--shape ellipse|rect] [--zoom 29] [--keep]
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
SRC = r"D:\Users\Pictures\cao.jpg"
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_cao_drag")

user32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
PW_RENDERFULLCONTENT = 0x2
WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP = 0x0200, 0x0201, 0x0202
MK_LBUTTON = 0x0001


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


def client_offset(hwnd):
    wr = wt.RECT(); user32.GetWindowRect(hwnd, ctypes.byref(wr))
    pt = wt.POINT(0, 0); user32.ClientToScreen(hwnd, ctypes.byref(pt))
    return pt.x - wr.left, pt.y - wr.top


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


def post(hwnd, msg, x, y, wp=0):
    user32.PostMessageW(hwnd, msg, wp, (int(y) << 16) | (int(x) & 0xFFFF))


def run(shape, zoom, axis, keep):
    tag = "%s_z%d%s" % (shape, zoom, axis)
    tmp = os.path.join(TMP, tag)
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp, exist_ok=True)
    sp = os.path.join(tmp, "cao.jpg")
    shutil.copy(SRC, sp)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = tmp
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(tmp, "run.log"), "w", encoding="utf-8")
    # 3840x2160 源图，中央切一块 1200x800；避开中心对称触发吸附
    x0, y0, x1, y1 = 1327, 643, 2527, 1443
    selop = "sel-%s:%d,%d,%d,%d" % (shape, x0, y0, x1, y1)
    # cut-sel 后必须 sel-none，否则点击落在残存选区上会触发「移动选区」而非拖图层
    script = "zoom:%d;unlock-base;%s;cut-sel;sel-none" % (zoom, selop)
    args = [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), sp,
            "--script-after-paint=" + script, "--script-delay=1100"]
    if "--probe-geom" in sys.argv:
        args.append("--probe-geom")
    proc = subprocess.Popen(
        args, stdout=log, stderr=subprocess.STDOUT, env=env, text=True, bufsize=1)
    shots = []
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
        time.sleep(3.0)
        im0 = grab(hwnd)
        if keep and im0: im0.save(os.path.join(tmp, "still.png"))
        shots.append(im0)
        # 拖动起点：fit 模式画布居中，切出块在画布中心 = 客户区中心。
        # PostMessage 坐标是客户区坐标，直接用 GetClientRect 的中心。
        cr = wt.RECT(); user32.GetClientRect(hwnd, ctypes.byref(cr))
        cx = (cr.right - cr.left) // 2
        cy = (cr.bottom - cr.top) // 2
        print("  客户区 %dx%d 起点 (%d,%d)" % (cr.right-cr.left, cr.bottom-cr.top, cx, cy))
        # 非对称位移，避开吸附点
        dx, dy = (47, 0) if axis == "x" else (0, 41)
        post(hwnd, WM_MOUSEMOVE, cx, cy); time.sleep(0.08)
        post(hwnd, WM_LBUTTONDOWN, cx, cy, MK_LBUTTON); time.sleep(0.12)
        for i in range(1, 17):
            post(hwnd, WM_MOUSEMOVE, cx+dx*i/16, cy+dy*i/16, MK_LBUTTON)
            time.sleep(0.04)
            if keep and i in (6, 12, 16):
                im = grab(hwnd)
                if im: im.save(os.path.join(tmp, "during_%02d.png" % i))
        post(hwnd, WM_LBUTTONUP, cx+dx, cy+dy, 0)
        time.sleep(0.6)
        imA = grab(hwnd)
        if keep and imA: imA.save(os.path.join(tmp, "after.png"))
    finally:
        proc.kill()
        try: proc.wait(timeout=10)
        except Exception: pass
        log.close()
    print("[%s z%d %s] shots -> %s" % (shape, zoom, axis, tmp))
    # 打印切出事件确认
    txt = open(os.path.join(tmp, "run.log"), encoding="utf-8", errors="ignore").read()
    import re
    for ev in re.findall(r'"event":"(selection-cut-to-layer|gpu-begin)"[^}]*', txt):
        print("  ", ev[:120])


def main():
    keep = "--keep" in sys.argv
    shape = "ellipse"
    if "--shape" in sys.argv:
        shape = sys.argv[sys.argv.index("--shape")+1]
    zoom = 29
    if "--zoom" in sys.argv:
        zoom = int(sys.argv[sys.argv.index("--zoom")+1])
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    for axis in ("x", "y"):
        run(shape, zoom, axis, keep)


if __name__ == "__main__":
    main()
