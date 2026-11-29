"""纹理级：零位移拖动时 GPU 拖动帧 vs CPU 落定帧是否逐像素一致。

若一致 → 用户看到的「放手缩放」不是渲染差异，而是显示几何/采样问题。
若不一致 → 直接 diff 出差异区域，定位根因。

场景：单层红块 + 透明背景，zoom=150%，gpu-hold:0,0（零位移）导出
active 纹理；gpu-gesture:0,0 落定导出 preview。两者都是 canvas 尺寸，
理论上逐像素相同（活动层单独合成 = 整图合成，因为其它层全透明）。

用法：python scripts/probe_drag_texture_diff.py [--zoom=150]
"""
from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import glob
import os
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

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
            r = wt.RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(r))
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
    hdc = user32.GetWindowDC(hwnd)
    mem = gdi.CreateCompatibleDC(hdc)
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

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PY = sys.executable
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_drag_texture_diff")
PSD = os.path.join(TMP, "block.psd")
W, H, RED = 400, 300, (110, 35, 34)


def make_psd():
    sys.path.insert(0, os.path.join(ROOT, "scripts"))
    import make_psd_fixture as mk

    def composite_channel(width, height, channel, alpha=255):
        v = RED[channel] if channel < 3 else 255
        return bytes([v]) * (width * height)
    mk.composite_channel = composite_channel

    def channel_data(layer, ci):
        w, h = layer["w"], layer["h"]
        out = bytearray(mk.U16(0))
        for y in range(h):
            row = bytearray()
            for x in range(w):
                inside = (100 <= x < 260 and 70 <= y < 200)
                row.append((RED[ci] if ci < 3 else 255) if inside else 0)
            out += row
        return bytes(out)
    mk.channel_data = channel_data
    mk.write_psd(PSD, W, H, [dict(name="redblock", top=0, left=0, w=W, h=H)])


def run(zoom, mode, subdir):
    d = os.path.join(TMP, subdir)
    os.makedirs(d, exist_ok=True)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = d
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(d, "run.log"), "w", encoding="utf-8")
    disp = zoom / 100.0
    if mode == "hold":
        op = "gpu-hold:0,0,%.6f" % disp   # 真实显示比例，与 QML toDispScale 一致
    else:
        op = "gpu-gesture:0,0"   # 注意此 op 硬编码 scale=1.0
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), PSD,
         "--script=zoom:%d;select-layer:1;%s" % (zoom, op)],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    screen = None
    try:
        try:
            user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
        except Exception:
            pass
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 12:
            hwnd = find_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        time.sleep(5)
        if hwnd:
            screen = grab(hwnd)
            if screen:
                screen.save(os.path.join(d, "screen.png"))
    finally:
        proc.kill()
        try:
            proc.wait(timeout=10)
        except Exception:
            pass
        log.close()
    return d, screen


def newest(d, pattern):
    fs = glob.glob(os.path.join(d, pattern))
    if not fs:
        return None
    return max(fs, key=lambda p: int(os.path.basename(p).split("-")[-1].split(".")[0]))


def main():
    zoom = 150
    for a in sys.argv:
        if a.startswith("--zoom="):
            zoom = int(a.split("=", 1)[1])
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    make_psd()

    hd, hs = run(zoom, "hold", "hold")
    ld, ls = run(zoom, "land", "land")

    fa = newest(hd, "imageedit-gpu-*-a-*.bmp")
    fp = newest(ld, "imageedit-preview-*.bmp")
    print("active:", fa)
    print("preview:", fp)
    if not fa or not fp:
        print("纹理缺失"); return

    a = np.asarray(Image.open(fa).convert("RGBA")).astype(int)
    p = np.asarray(Image.open(fp).convert("RGBA")).astype(int)
    print("sizes:", a.shape, p.shape)
    if a.shape != p.shape:
        print("尺寸不同，无法直接比"); return

    diff = np.abs(a - p).max(axis=2)
    print("diff>0 像素:", (diff > 0).sum(), " diff>8:", (diff > 8).sum(),
          " 最大diff:", diff.max())
    # 找 diff 区域 bbox
    ys, xs = np.where(diff > 8)
    if len(xs):
        print("diff bbox:", (xs.min(), ys.min(), xs.max(), ys.max()))
        cy = (ys.min() + ys.max()) // 2
        print("diff 行剖面 y=%d:" % cy,
              [(x, a[cy, x].tolist(), p[cy, x].tolist())
               for x in range(max(0, xs.min()-2), min(a.shape[1], xs.min()+8))])
    # 红块内部/边缘 mass
    for name, arr in (("active", a), ("preview", p)):
        red = (arr[:, :, 0] > 80) & (arr[:, :, 1] < 80) & (arr[:, :, 2] < 80)
        print(name, "红像素:", red.sum(), "非透明:", (arr[:, :, 3] > 0).sum())

    # 屏幕级：零位移下拖动帧 vs 落定帧，红块 bbox/面积应完全相同
    def screen_red(screen):
        if screen is None:
            return None
        ar = np.asarray(screen).astype(int)
        r = (ar[:, :, 0] > 70) & (ar[:, :, 1] < 90) & (ar[:, :, 2] < 90) & \
            (ar[:, :, 0] > ar[:, :, 1] + 35)
        ys, xs = np.where(r)
        if len(xs) < 50:
            return None
        return dict(bbox=(int(xs.min()), int(ys.min()), int(xs.max()), int(ys.max())),
                    n=len(xs), size=np.asarray(screen).shape)
    rh, rl = screen_red(hs), screen_red(ls)
    print("screen hold:", rh)
    print("screen land:", rl)
    if rh and rl and rh["size"] == rl["size"]:
        h = np.asarray(hs).astype(int); l = np.asarray(ls).astype(int)
        d = np.abs(h - l).max(axis=2)
        print("screen diff>8:", (d > 8).sum(), "max:", d.max())


if __name__ == "__main__":
    main()
