"""框选区切出块 + 高倍放大拖动：验证白线（纹理级 + 屏幕级）。

复现用户场景：
  1. 单层红色可编辑位图，矩形框选区切出一条（无羽化，硬边）
  2. 高倍放大（zoom 150/250/400%）
  3. 拖这个活动块不放手（gpu-hold）
  4. 同时验证：
     - 纹理级：三张 GPU 纹理 alpha 只有 0/255（aa96240 的硬切）
     - 屏幕级：抓窗口截图，看切出块贴透明洞那条边的像素过渡
       （QML nearest 采样下应为硬切，无泛白中间带）

判据：
  - 纹理：中间 alpha 像素数 = 0
  - 屏幕：洞边缘红色→棋盘格白之间不应有 0.35/0.84 这类中间覆盖率带

usage: python scripts/probe_cut_edge_alpha.py [--zoom=250] [--keep]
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

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PY = sys.executable
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_cut_edge_alpha")
PSD = os.path.join(TMP, "cut.psd")

W, H = 1926, 1109
RED = (110, 35, 34)
SEL = dict(x0=850, y0=480, x1=1050, y1=630)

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
                inside = (300 <= x < 500 and 250 <= y < 400)
                v = (RED[ci] if ci < 3 else 255) if inside else 0
                row.append(v)
            out += row
        return bytes(out)
    mk.channel_data = channel_data
    mk.write_psd(PSD, W, H, [dict(name="redblock", top=0, left=0, w=W, h=H)])


def run(zoom):
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = TMP
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(TMP, "run.log"), "w", encoding="utf-8")
    script = "zoom:%d;select-layer:1;gpu-hold:120,80" % zoom
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), PSD,
         "--script=" + script], stdout=log, stderr=subprocess.STDOUT, env=env)
    screen = None
    try:
        try:
            user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
        except Exception:
            pass
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 12:
            hwnd = find_main_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        time.sleep(6)  # 等 GPU 纹理烘好 + 拖动状态稳定
        if hwnd:
            screen = grab(hwnd)
    finally:
        proc.kill()
        try:
            proc.wait(timeout=10)
        except Exception:
            pass
        log.close()
    return screen


def analyze_textures():
    print("\n=== GPU 纹理 alpha 分析 ===")
    found = {}
    for f in sorted(glob.glob(os.path.join(TMP, "imageedit-gpu-*.bmp"))):
        try:
            im = Image.open(f).convert("RGBA")
        except Exception:
            continue
        key = os.path.basename(f).split("-")[-2]
        tag = int(os.path.basename(f).split("-")[-1].split(".")[0])
        if key not in found or tag > found[key][0]:
            found[key] = (tag, im)
    ok = True
    for key, (tag, im) in sorted(found.items()):
        a = np.asarray(im).astype(int)
        al = a[:, :, 3]
        vals = np.unique(al)
        mids = vals[(vals > 0) & (vals < 255)]
        n_mid = int(((al > 0) & (al < 255)).sum())
        print(f"[{key}] tag={tag} size={im.size} alpha={vals.tolist()[:8]} "
              f"中间alpha像素={n_mid}")
        if n_mid > 0:
            ok = False
    return ok, found


def analyze_screen(screen):
    """屏幕级：找切出块贴透明洞的边，看有没有泛白中间带。"""
    if screen is None:
        print("\n[screen] 抓屏失败，跳过屏幕级判据")
        return None
    screen.save(os.path.join(TMP, "hold.png"))
    a = np.asarray(screen).astype(int)
    print(f"\n[screen] 截图 {a.shape}")
    # 红色内容附近 classify：红、棋盘白(255)、棋盘灰(204)、泛白中间
    # 先定位红块最大连通区
    from scipy import ndimage
    red = (a[:, :, 0] > 80) & (a[:, :, 1] < 90) & (a[:, :, 2] < 90) & \
          (a[:, :, 0] > a[:, :, 1] + 40)
    labs, n = ndimage.label(red)
    if n == 0:
        print("[screen] 找不到红色内容")
        return None
    sizes = ndimage.sum(red, labs, range(1, n + 1))
    k = int(np.argmax(sizes)) + 1
    ys, xs = np.where(labs == k)
    x0, x1, y0, y1 = int(xs.min()), int(xs.max()), int(ys.min()), int(ys.max())
    print(f"[screen] 红色块 bbox=({x0},{y0})-({x1},{y1}) n={len(xs)}")
    # 在红块右边缘中点做水平剖面：红 → 洞(棋盘格) 的过渡
    cy = (y0 + y1) // 2
    prof = [(x, a[cy, x].tolist()) for x in range(x1 - 2, min(a.shape[1], x1 + 14))]
    print("[screen] 右边缘 x 剖面: " + " | ".join(f"{x}:{c}" for x, c in prof))
    # 中间覆盖率带：非纯红非纯棋盘(255/204)、且比红亮的像素
    band = np.zeros(a.shape[:2], bool)
    band[y0:y1+1, x1+1:x1+8] = True
    px = a[band]
    mid = px[(px[:, 0] > 120) & (px[:, 0] < 250) &
             (px[:, 1] > 60) & (px[:, 1] < 240)]
    print(f"[screen] 右边缘中间过渡像素={len(mid)} / {len(px)}")
    return len(mid)


def main():
    keep = "--keep" in sys.argv
    zoom = 250
    for arg in sys.argv:
        if arg.startswith("--zoom="):
            zoom = int(arg.split("=", 1)[1])
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    make_psd()
    print("PSD:", PSD, "zoom=", zoom)
    screen = run(zoom)
    print("--- gpu-begin ---")
    logp = os.path.join(TMP, "run.log")
    if os.path.exists(logp):
        import re
        txt = open(logp, encoding="utf-8", errors="ignore").read()
        for m in re.findall(r'\{"phase":"ui","event":"gpu-begin"[^}]*\}', txt):
            print(m[:200])
    tex_ok, _ = analyze_textures()
    mid = analyze_screen(screen)
    print("\n结论:", "纹理 alpha 硬切" if tex_ok else "纹理仍有中间 alpha")
    if mid is not None:
        print("屏幕右边缘中间过渡像素:", mid,
              "→", "无白线" if mid == 0 else "可能有白线，看图确认")
    if keep:
        print("artifacts ->", TMP)
    else:
        shutil.rmtree(TMP, ignore_errors=True)


if __name__ == "__main__":
    main()
