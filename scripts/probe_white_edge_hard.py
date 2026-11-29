"""硬边矩形上层白线探针（对应用户 476% 缩放的真实场景）。

上一轮 probe_white_edge.py 用的是羽化软边（alpha 1..230），修复只钳了
alpha<16。用户截图是「刚切出来的硬边矩形」，高倍缩放下重采样会产生
alpha 16..200 的中间边缘像素 —— 那段完全没被覆盖。

构造：
  layers[0] = 深蓝不透明底
  layers[1] = mover（拖动的活动层，不透明橙）
  layers[2] = 硬边矩形（最上，浅蓝 SRC，四边 alpha 硬切）
select-layer:1 + gpu-hold 停在拖动中 → 进程存活期抓屏幕 + 抓 -o- 纹理，
检查矩形四边有没有比源色亮得多的像素（白线）。

usage: python scripts/probe_white_edge_hard.py [--scale=N] [--keep]
"""
from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import glob
import os
import re
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PY = sys.executable
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_white_edge_hard")
PSD = os.path.join(TMP, "hard.psd")

W, H = 800, 600
RECT = dict(name="top", top=140, left=200, w=340, h=260)
MOVER = dict(name="mover", top=60, left=60, w=180, h=140)
BG = (28, 42, 78)          # 深蓝底
SRC = (110, 180, 235)      # 硬边矩形浅蓝
MOVER_C = (200, 120, 60)   # 活动层橙

user32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
PW_RENDERFULLCONTENT = 0x2
ok = True


def check(name, cond, extra=""):
    global ok
    ok = ok and bool(cond)
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra else ""))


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
            # 硬边矩形：alpha 恒 235，RGB 恒 SRC（无羽化）
            v = SRC[ci] if ci < 3 else 235
            out += bytes([v]) * (w * h)
        else:
            v = MOVER_C[ci] if ci < 3 else 255
            out += bytes([v]) * (w * h)
        return bytes(out)

    mk.channel_data = channel_data
    # specs[0] = 最高 z = layers[2] = top 矩形；specs[1] = layers[1] = mover
    mk.write_psd(PSD, W, H, [
        dict(name="top", top=RECT["top"], left=RECT["left"],
             w=RECT["w"], h=RECT["h"]),
        dict(name="mover", top=MOVER["top"], left=MOVER["left"],
             w=MOVER["w"], h=MOVER["h"]),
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


def latest_bmp(kind):
    files = glob.glob(os.path.join(TMP, f"imageedit-gpu-*-{kind}-*.bmp"))
    return max(files, key=lambda f: int(re.search(r"-(\d+)\.bmp$", f).group(1))) if files else None


def edge_stats(arr, label):
    """统计一层图像里「比源色 SRC 每个通道都亮很多」的异常像素。"""
    rgb = arr[:, :, :3].astype(np.int16)
    src = np.array(SRC, dtype=np.int16)
    # 白线：G/B 冲到 255（源 180/235）且 R 也明显偏高
    hot = (rgb > src + 12).all(axis=2)
    n = int(hot.sum())
    if n:
        mx = rgb[hot].max(axis=0).tolist()
    else:
        mx = []
    print(f"  {label}: hot={n} max={mx}")
    return n, mx


def main():
    keep = "--keep" in sys.argv
    scale = 0.0
    for a in sys.argv:
        if a.startswith("--scale="):
            scale = float(a.split("=", 1)[1])
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    make_psd()

    try:
        user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass

    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = TMP
    qt_root = env.get("IMAGEEDIT_QT_ROOT", r"D:\Qt\6.8.3\msvc2022_64")
    env["PATH"] = os.path.join(qt_root, "bin") + ";" + env.get("PATH", "")
    script = "select-layer:1;gpu-hold:36,24" + (f",{scale}" if scale else "")
    log_path = os.path.join(TMP, "run.log")
    log = open(log_path, "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), PSD, "--script=" + script],
        stdout=log, stderr=subprocess.STDOUT, env=env,
    )
    screen = None
    try:
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 12:
            hwnd = find_main_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        # gpu-hold 是同步路径，脚本跑完窗口就停在拖动中；多等一拍让纹理上屏
        time.sleep(4)
        check("主窗口出现", hwnd is not None)
        if hwnd:
            screen = grab(hwnd)
        log_text = open(log_path, encoding="utf-8", errors="replace").read()
        m = re.findall(r'"event":"gpu-hold","began":(\w+)', log_text)
        check("gpu-hold 起手成功", bool(m) and "true" in "".join(m), "holds=%s" % m)
    finally:
        proc.kill()
        proc.wait(timeout=10)
        log.close()

    # --- above 纹理判据 ---
    o = latest_bmp("o")
    check("above 纹理已落盘", o is not None)
    if o:
        arr = np.asarray(Image.open(o).convert("RGBA")).astype(np.int16)
        print("above size", (arr.shape[1], arr.shape[0]))
        n, mx = edge_stats(arr, "above 纹理")
        check("above 纹理无白线（无超出源色亮边）", n == 0, "hot=%d max=%s" % (n, mx))

    # --- 屏幕判据 ---
    if screen:
        screen.save(os.path.join(TMP, "screen_hold.png"))
        sa = np.asarray(screen).astype(np.int16)
        n, mx = edge_stats(sa, "屏幕")
        # 屏幕上浅蓝矩形正常显示就应接近 SRC；白线是冲到 255 的青白边
        check("屏幕无白线（浅蓝矩形边未冲到满值）", n < 50, "hot=%d max=%s" % (n, mx))

    if keep:
        print("artifacts ->", TMP)
    else:
        shutil.rmtree(TMP, ignore_errors=True)
    print("\nRESULT", "PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
