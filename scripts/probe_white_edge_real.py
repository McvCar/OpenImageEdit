"""硬边矩形白线——真实 PNG + cut-sel + 高缩放复现（对应用户场景）。

用户场景：打开一张普通 PNG（832x1280），从里面切出一个硬边矩形图层
（不移动它），然后拖动它下面的图层 → 切出来的矩形四边出现白线，放手消失。
缩放 476%。

流程：
  imageedit.exe <real.png> --script=sel-all;cut-sel;zoom:476;select-layer:1;gpu-hold:40,30
  - sel-all + cut-sel: 把整幅图切成硬边图层（新层在上，index 1）
  - zoom:476: 真正放大（决定 target 分辨率）
  - select-layer:1: 选中切出的层作活动层？不——要拖它下面的，所以选底层
  - gpu-hold: 停在拖动中，抓 -a-/-o- 纹理 + 存活期屏幕

usage: python scripts/probe_white_edge_real.py [--zoom=476] [--keep]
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
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_white_edge_real")
REAL = r"D:\Users\Pictures\22a558786ba1e50c13a016ffcd000d63_2643636844248590372.png"

user32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
PW_RENDERFULLCONTENT = 0x2
ok = True


def check(name, cond, extra=""):
    global ok
    ok = ok and bool(cond)
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra else ""))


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


def main():
    keep = "--keep" in sys.argv
    zoom = 476
    for a in sys.argv:
        if a.startswith("--zoom="):
            zoom = int(a.split("=", 1)[1])
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    if not os.path.exists(REAL):
        print("REAL image missing", REAL)
        return 1

    try:
        user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass

    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = TMP
    qt_root = env.get("IMAGEEDIT_QT_ROOT", r"D:\Qt\6.8.3\msvc2022_64")
    env["PATH"] = os.path.join(qt_root, "bin") + ";" + env.get("PATH", "")
    # sel-all;cut-sel → 整幅切成硬边层（index 1）；zoom；dump layer-list；
    # 选回底层 0（但底层被挖空了）→ 实际用户是拖"更底的图层"，这里选 1 之外
    # 先 dump 结构看看，再决定拖哪层。
    script = (f"sel-all;cut-sel;zoom:{zoom};layer-list;"
              f"select-layer:1;gpu-hold:40,30")
    log_path = os.path.join(TMP, "run.log")
    log = open(log_path, "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), REAL, "--script=" + script],
        stdout=log, stderr=subprocess.STDOUT, env=env,
    )
    screen = None
    try:
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 14:
            hwnd = find_main_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        time.sleep(5)
        check("主窗口出现", hwnd is not None)
        if hwnd:
            screen = grab(hwnd)
    finally:
        proc.kill()
        proc.wait(timeout=10)
        log.close()

    log_text = open(log_path, encoding="utf-8", errors="replace").read()
    layers = re.findall(r'"event":"layer","index":(\d+),"name":"([^"]*)","w":(\d+),"h":(\d+),"ox":(-?\d+),"oy":(-?\d+),"visible":(\w+)', log_text)
    print("layers:", layers)
    m = re.findall(r'"event":"gpu-hold","began":(\w+)[^}]*"scale":([\d.]+)', log_text)
    print("gpu-hold:", m)
    gb = re.findall(r'"event":"gpu-begin","index":(\d+)[^}]*"target":"(\d+x\d+)"', log_text)
    print("gpu-begin:", gb)

    # above 纹理(alpha 分布)
    o = latest_bmp("o")
    if o:
        arr = np.asarray(Image.open(o).convert("RGBA")).astype(np.int16)
        print("above size", (arr.shape[1], arr.shape[0]))
        alpha = arr[:, :, 3]
        for lo, hi in [(1, 3), (4, 15), (16, 63), (64, 127), (128, 200), (201, 254), (255, 255)]:
            mask = (alpha >= lo) & (alpha <= hi)
            n = int(mask.sum())
            if n:
                rgb = arr[:, :, :3][mask]
                mx = rgb.max(axis=0).tolist()
                mean = rgb.mean(axis=0).round().astype(int).tolist()
                print(f"  alpha {lo:3d}-{hi:3d}: n={n:6d} mean={mean} max={mx}")

    if screen:
        screen.save(os.path.join(TMP, "screen_hold.png"))
        print("screen saved", screen.size)

    if keep:
        print("artifacts ->", TMP)
    else:
        shutil.rmtree(TMP, ignore_errors=True)
    print("\nDONE")
    return 0


if __name__ == "__main__":
    sys.exit(main())
