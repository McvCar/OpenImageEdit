"""精确复现用户场景：框选区切出 → 拖动（有位移）→ 量切出块尺寸。

用户场景（已确认）：
  - 普通图片（非 PSD 分层）
  - 任何缩放比例都出现
  - 从选区切图层（Ctrl+拖选区 / cut-sel）
  - 没旋转
  - 放手后沿移动轴细微缩放

做法：
  透明底 + 中央红色大块，矩形框选区切出一块（cut-sel），
  用真鼠标拖动这个切出块（有位移），连拍屏幕，量红色块的宽/高：
    - 静止段（切出后未拖）
    - 拖动中
    - 松手后
  若某段宽/高变化 → 抓到缩放。

判据：三段 bbox 宽/高差异 > 1px 即 FAIL。

用法：python scripts/probe_cut_drag_size.py [--zoom=150] [--keep]
"""
from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import math
import os
import re
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_cut_drag_size")
CANVAS = (1000, 700)
RED = (110, 35, 34)
DRAG = (60, 40)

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


def measure(img):
    """量最大红色连通块 bbox（切出块），排除窗口 UI 零星红色。"""
    a = np.asarray(img).astype(int)
    r = (a[:, :, 0] > 70) & (a[:, :, 1] < 90) & (a[:, :, 2] < 90) & \
        (a[:, :, 0] > a[:, :, 1] + 35)
    from scipy import ndimage
    labs, n = ndimage.label(r)
    if n == 0:
        return None
    sizes = ndimage.sum(r, labs, range(1, n + 1))
    k = int(np.argmax(sizes)) + 1
    ys, xs = np.where(labs == k)
    if len(xs) < 40:
        return None
    return dict(w=int(xs.max()-xs.min()), h=int(ys.max()-ys.min()),
                x0=int(xs.min()), y0=int(ys.min()), x1=int(xs.max()), y1=int(ys.max()),
                n=len(xs))


def make_psd(path):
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
                inside = (250 <= x < 550 and 200 <= y < 420)
                row.append((RED[ci] if ci < 3 else 255) if inside else 0)
            out += row
        return bytes(out)
    mk.channel_data = channel_data
    mk.write_psd(path, CANVAS[0], CANVAS[1],
                 [dict(name="redblock", top=0, left=0, w=CANVAS[0], h=CANVAS[1])])


def run(zoom, axis, keep):
    tag = "z%d%s" % (zoom, axis)
    tmp = os.path.join(TMP, tag)
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp, exist_ok=True)
    psd = os.path.join(tmp, "block.psd")
    make_psd(psd)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = tmp
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(tmp, "run.log"), "w", encoding="utf-8")
    # 框选区切出（cut-sel 会选中新层），然后真鼠标拖它
    script = "zoom:%d;select-layer:1;sel-rect:250,200,550,420;cut-sel" % zoom
    args = [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), psd,
            "--script-after-paint=" + script, "--script-delay=900"]
    if "--probe-geom" in sys.argv:
        args.append("--probe-geom")
    proc = subprocess.Popen(
        args, stdout=log, stderr=subprocess.STDOUT, env=env, text=True, bufsize=1)
    still, during, after = [], [], []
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
        time.sleep(2.5)
        for _ in range(10):
            im = grab(hwnd)
            if im:
                m = measure(im)
                if m: still.append(m)
            time.sleep(0.03)
        if not still:
            return None, None, None
        ref = still[-1]
        off = client_offset(hwnd)
        cx = (ref["x0"]+ref["x1"])//2 - off[0]
        cy = (ref["y0"]+ref["y1"])//2 - off[1]
        dx, dy = (DRAG[0], 0) if axis == "x" else (0, DRAG[1])
        post(hwnd, WM_MOUSEMOVE, cx, cy); time.sleep(0.06)
        post(hwnd, WM_LBUTTONDOWN, cx, cy, MK_LBUTTON); time.sleep(0.08)
        for i in range(1, 21):
            post(hwnd, WM_MOUSEMOVE, cx+dx*i/20, cy+dy*i/20, MK_LBUTTON)
            time.sleep(0.03)
            im = grab(hwnd)
            if im:
                m = measure(im)
                # 拖动中（未松手）保存中途帧 + 尺寸异常帧，用于目视确认「腰斩」是真是假
                if keep and i == 15:
                    im.save(os.path.join(tmp, "during_mid.png"))
                if keep and m and (m["w"] < ref["w"] * 0.85 or m["h"] < ref["h"] * 0.85):
                    im.save(os.path.join(tmp, "during_shrink_i%02d.png" % i))
                if m: during.append(m)
        post(hwnd, WM_LBUTTONUP, cx+dx, cy+dy, 0)
        time.sleep(0.5)
        for _ in range(8):
            im = grab(hwnd)
            if im:
                m = measure(im)
                if m: after.append(m)
            time.sleep(0.03)
        if keep:
            for name, arr in (("still", still), ("during", during), ("after", after)):
                if arr:
                    im = grab(hwnd)
                    if im: im.save(os.path.join(tmp, name + ".png"))
    finally:
        proc.kill()
        try: proc.wait(timeout=10)
        except Exception: pass
        log.close()
    return still, during, after


def main():
    keep = "--keep" in sys.argv
    zooms = [150]
    if "--zoom" in sys.argv:
        zooms = [int(v) for v in sys.argv[sys.argv.index("--zoom")+1].split(",")]
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    for z in zooms:
        for axis in ("x", "y"):
            print("---- zoom %d  拖 %s 轴（选区切出块）----" % (z, axis))
            s, d, a = run(z, axis, keep)
            if not s or not d:
                print("  缺数据"); continue
            import statistics as st
            sw, sh = st.median([x["w"] for x in s]), st.median([x["h"] for x in s])
            dw, dh = st.median([x["w"] for x in d]), st.median([x["h"] for x in d])
            print("  静止 %gx%g → 拖动 %gx%g  逐帧宽:%s 逐帧高:%s"
                  % (sw, sh, dw, dh,
                     ",".join(str(x["w"]) for x in d),
                     ",".join(str(x["h"]) for x in d)))
            if a:
                aw, ah = st.median([x["w"] for x in a]), st.median([x["h"] for x in a])
                print("  松手后 %gx%g" % (aw, ah))
            else:
                print("  松手后 无数据")


if __name__ == "__main__":
    main()
