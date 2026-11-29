"""真鼠标拖动回归：拖动期圆的**宽/高**是否沿位移轴变化。

为什么需要它（2026-11-23，用户第 4 次反馈）：
`probe_drag_pixel` / `probe_drag_zoom` 走的是 `--script=gpu-hold`，那条路径
只调 `transform_begin/update`，**不经过 QML 的 MouseArea**。用户看到的
「水平拖只有 x 轴缩、垂直拖只有 y 轴缩」在脚本路径上完全复现不出来 ——
差异只可能在 QML 那一段（`toDispScale()` 的预测值、liveTimer、pickDrag）。

做法：
  * 正圆图层（洋红），定档 25% / 100%；
  * 用 PostMessage 往主窗口投**真实鼠标消息**：按下 → 24 段 move → 松手，
    全程用 PrintWindow 连拍（`win` 前后景都拍得到，不抢用户鼠标）；
  * 每帧量圆的外接框 **宽和高分别记录**（圆是各向同性的，宽高不等就是
    被沿某一轴压了 —— 这正是用户描述的现象）。

断言：拖动段的宽/高中位数与静止段相差 ≤ 0.8%（140px 圆 ≈ 1px）。

usage: python scripts/probe_drag_mouse.py [--zoom 25,100] [--keep]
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
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_drag_mouse")

CANVAS = (1200, 800)
DIAM = 560                   # 圆直径（doc px）；25% 下 = 140 显示像素
LAYER_AT = (120, 320)          # (top, left)：25% 下圆正好落在画布中央，位移不顶边
DRAG = (48, 24)              # 显示像素位移（横拖只用 dx，竖拖只用 dy）
MAGENTA = (255, 0, 255)
# 正片叠底 → `gpu_begin` 主动回退 CPU（非 Normal 混合表达不了），用来覆盖
# 「没有 GPU 快路径时每帧全幅重合成」这条路径。
CPU_PATH = "--cpu" in sys.argv
# 适应窗口模式：用 SetWindowPos 改窗口尺寸（不指定 zoom），复现用户说的
# 「缩放窗口 50% / 25%」—— 这条路上 `shownWidth` 走 fitScalePreview 预测值。
FIT = "--fit" in sys.argv
WIN_SIZES = [(900, 700), (620, 500), (480, 420)]

user32 = ctypes.windll.user32
gdi = ctypes.windll.gdi32
PW_RENDERFULLCONTENT = 0x2
WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP = 0x0200, 0x0201, 0x0202
MK_LBUTTON = 0x0001

ok = True


def check(name: str, cond: bool, extra: str = "") -> None:
    global ok
    ok = ok and bool(cond)
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra else ""))


# ---------------------------------------------------------------- fixture
def make_fixture(path: str, blend: bytes = b"norm") -> None:
    sys.path.insert(0, os.path.join(ROOT, "scripts"))
    import make_psd_fixture as mk

    size, r = DIAM, DIAM / 2.0
    cov = bytearray(size * size)
    for y in range(size):
        dy = (y + 0.5) - r
        for x in range(size):
            d = math.hypot((x + 0.5) - r, dy)
            a = r - d + 0.5
            if a <= 0.0:
                continue
            cov[y * size + x] = 255 if a >= 1.0 else int(round(a * 255.0))

    def channel_data(layer, ci):
        w, h = layer["w"], layer["h"]
        if ci == 3:
            return b"\x00\x00" + bytes(cov)
        return b"\x00\x00" + bytes([layer["color"][ci]]) * (w * h)

    mk.channel_data = channel_data
    mk.write_psd(path, CANVAS[0], CANVAS[1],
                 [dict(name="circle", top=LAYER_AT[0], left=LAYER_AT[1],
                       w=size, h=size, color=MAGENTA, blend=blend)])


# ---------------------------------------------------------------- win32
class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [("biSize", ctypes.c_uint32), ("biWidth", ctypes.c_int32),
                ("biHeight", ctypes.c_int32), ("biPlanes", ctypes.c_uint16),
                ("biBitCount", ctypes.c_uint16), ("biCompression", ctypes.c_uint32),
                ("biSizeImage", ctypes.c_uint32), ("biXPelsPerMeter", ctypes.c_int32),
                ("biYPelsPerMeter", ctypes.c_int32), ("biClrUsed", ctypes.c_uint32),
                ("biClrImportant", ctypes.c_uint32)]


class BITMAPINFO(ctypes.Structure):
    _fields_ = [("bmiHeader", BITMAPINFOHEADER), ("bmiColors", ctypes.c_uint32 * 3)]


def find_main_window(pid: int):
    found = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, wt.HWND, wt.LPARAM)
    def cb(hwnd, _l):
        wpid = wt.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(wpid))
        if wpid.value == pid and user32.IsWindowVisible(hwnd):
            r = wt.RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(r))
            area = (r.right - r.left) * (r.bottom - r.top)
            if area > 0:
                found.append((area, hwnd))
        return True

    user32.EnumWindows(cb, 0)
    return max(found)[1] if found else None


def client_offset(hwnd):
    """窗口图（GetWindowRect 原点）→ 客户区坐标 的偏移。"""
    wr = wt.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(wr))
    pt = wt.POINT(0, 0)
    user32.ClientToScreen(hwnd, ctypes.byref(pt))
    return pt.x - wr.left, pt.y - wr.top


def grab(hwnd) -> Image.Image | None:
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
    buf = ctypes.create_string_buffer(w * h * 4)
    gdi.GetDIBits(mem, bmp, 0, h, buf, ctypes.byref(bmi), 0)
    img = Image.frombuffer("RGBA", (w, h), buf.raw, "raw", "BGRA", 0, 1).convert("RGB")
    gdi.DeleteObject(bmp)
    gdi.DeleteDC(mem)
    user32.ReleaseDC(hwnd, hdc)
    return img


def post(hwnd, msg, x, y, wp=0):
    user32.PostMessageW(hwnd, msg, wp, (int(y) << 16) | (int(x) & 0xFFFF))


# ---------------------------------------------------------------- measure
def mask(img: Image.Image) -> np.ndarray:
    a = np.asarray(img.convert("RGB")).astype(np.int16)
    r, g, b = a[:, :, 0], a[:, :, 1], a[:, :, 2]
    w = np.minimum(r - g, b - g).astype(np.float32) / 255.0
    np.clip(w, 0.0, 1.0, out=w)
    # 拖动期会出现紫色对齐参考线 (224,64,251) —— 也是红蓝高绿低，会把 bbox
    # 拖到整块画布。它比洋红亮得多（g=64)，按绿通道切掉。
    w[g > 32] = 0.0
    return w


def bridge(flags: np.ndarray, gap: int = 4) -> np.ndarray:
    """把 ≤gap 像素的**内部**空洞补上（只用 AND，绝不向外扩边界）。

    拖动期有一条竖直的紫色对齐参考线正好压在圆上（x = 对齐位置）——它在
    `mask()` 里被绿通道阈值切掉，于是列投影被劈成两半，最长行程只剩 69 列
    （实测：圆 140px 被量成 69px，完全是量测假象，不是产品 bug）。
    """
    out = flags.copy()
    for k in range(1, gap + 1):
        # 空洞宽 k：两侧各 k+1 处是实心 → 中间这段填空
        lo, hi = k, len(out) - k
        if hi <= lo:
            break
        out[lo:hi] |= out[lo - k:hi - k] & out[lo + k:hi + k]
    return out


def longest_run(flags: np.ndarray) -> tuple[int, int]:
    best = (0, 0)
    start = None
    for i, f in enumerate(flags):
        if f and start is None:
            start = i
        elif not f and start is not None:
            if i - start > best[1] - best[0]:
                best = (start, i)
            start = None
    if start is not None and len(flags) - start > best[1] - best[0]:
        best = (start, len(flags))
    return best


def measure(img: Image.Image):
    """返回圆的宽/高（px）+ 面积积分。用最长连续行程取主块，避开图层面板缩略图。"""
    w = mask(img)
    cols = bridge((w > 0.5).sum(axis=0) > 0)
    rows = bridge((w > 0.5).sum(axis=1) > 0)
    if not cols.any():
        return None
    x0, x1 = longest_run(cols)
    y0, y1 = longest_run(rows)
    if x1 - x0 < 8 or y1 - y0 < 8:
        return None
    mass = float(w[y0:y1, x0:x1].sum())
    return dict(w=x1 - x0, h=y1 - y0, x0=x0, y0=y0,
                mass=mass, dia=2.0 * math.sqrt(mass / math.pi))


# ---------------------------------------------------------------- one run
def run_case(pct: int, axis: str, keep: bool):
    """axis = 'x' 横拖 / 'y' 竖拖。返回 (静止, 拖动中, 日志文本)。"""
    tag = ("fit%s" % axis) if FIT else ("z%d%s" % (pct, axis))
    tmp = os.path.join(TMP, tag)
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp, exist_ok=True)
    psd = os.path.join(tmp, "circle.psd")
    make_fixture(psd, b"mul " if CPU_PATH else b"norm")

    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = tmp
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log_path = os.path.join(tmp, "run.log")
    log = open(log_path, "w", encoding="utf-8")
    script = "select-layer:1" if FIT else "zoom:%d;select-layer:1" % pct
    args = [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), psd,
            "--script-after-paint=" + script,
            "--script-delay=900"]
    if "--probe-geom" in sys.argv:
        args.append("--probe-geom")
    proc = subprocess.Popen(
        args, stdout=log, stderr=subprocess.STDOUT, env=env, text=True, bufsize=1)

    still, during, after = [], [], []
    try:
        hwnd = None
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 15:
            hwnd = find_main_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        if hwnd is None:
            check("[%d%%/%s] 主窗口出现" % (pct, axis), False)
            return None, None, ""
        # 脚本 900ms 才开始执行，之前画面还停在「适应窗口」档 —— 那些帧的
        # 圆直径是 fit 尺寸，混进来会把基准量成 312px（实测坑）。
        time.sleep(2.4)
        if FIT:
            # 连续改几次窗口尺寸（模拟用户拖窗口边），最后一次停在中档，
            # 然后**紧接着**在被预测的档位上起手拖动。
            for w, h in WIN_SIZES:
                user32.SetWindowPos(hwnd, 0, 60, 60, w, h, 0x0004)
                time.sleep(0.45)
            time.sleep(0.35)
        for _ in range(12):
            img = grab(hwnd)
            if img is not None:
                mm = measure(img)
                if mm:
                    still.append(mm)
            time.sleep(0.03)
        if not still:
            check("[%d%%/%s] 静止段有圆" % (pct, axis), False)
            return None, None, ""
        ref = still[len(still) // 2]
        off = client_offset(hwnd)
        cx = ref["x0"] + ref["w"] // 2 - off[0]
        cy = ref["y0"] + ref["h"] // 2 - off[1]
        dx, dy = (DRAG[0], 0) if axis == "x" else (0, DRAG[1])

        post(hwnd, WM_MOUSEMOVE, cx, cy)
        time.sleep(0.06)
        post(hwnd, WM_LBUTTONDOWN, cx, cy, MK_LBUTTON)
        time.sleep(0.08)
        steps = 20
        for i in range(1, steps + 1):
            post(hwnd, WM_MOUSEMOVE, cx + dx * i / steps, cy + dy * i / steps,
                 MK_LBUTTON)
            time.sleep(0.035)
            img = grab(hwnd)
            if img is not None:
                if keep and i == 12:
                    img.save(os.path.join(os.path.dirname(log_path), "during.png"))
                mm = measure(img)
                if mm:
                    during.append(mm)
        post(hwnd, WM_MOUSEMOVE, cx + dx, cy + dy, MK_LBUTTON)
        time.sleep(0.10)
        img = grab(hwnd)
        if img is not None:
            mm = measure(img)
            if mm:
                during.append(mm)
        post(hwnd, WM_LBUTTONUP, cx + dx, cy + dy, 0)
        time.sleep(0.45)
        for j in range(8):
            img = grab(hwnd)
            if img is not None:
                if keep and j == 3:
                    img.save(os.path.join(os.path.dirname(log_path), "after.png"))
                mm = measure(img)
                if mm:
                    after.append(mm)
            time.sleep(0.03)
    finally:
        proc.kill()
        proc.wait(timeout=10)
        log.close()

    text = open(log_path, encoding="utf-8", errors="replace").read()
    if keep:
        print("      log ->", log_path)
    return still, during, (text, after)


def main() -> int:
    zooms = [25, 100]
    if "--zoom" in sys.argv:
        zooms = [int(v) for v in sys.argv[sys.argv.index("--zoom") + 1].split(",")]
    keep = "--keep" in sys.argv
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    try:
        user32.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass

    for pct in zooms:
        for axis in ("x", "y"):
            print("---- zoom %d%%  拖 %s 轴 ----" % (pct, axis))
            still, during, tail = run_case(pct, axis, keep)
            if not still or not during:
                check("[%d%%/%s] 拖动段有圆" % (pct, axis), False)
                continue
            text, after = tail
            began = '"event":"gpu-begin"' in text
            print("      gpu-begin: %s" % ("yes" if began else "NO（走 CPU 路径）"))
            m = re.search(r'\{"phase":"ui","event":"gpu-begin".*?\}', text)
            if m:
                print("      " + m.group(0), "")
            sw = float(np.median([r["w"] for r in still]))
            sh = float(np.median([r["h"] for r in still]))
            dw = float(np.median([r["w"] for r in during]))
            dh = float(np.median([r["h"] for r in during]))
            print("      静止 %gx%g → 拖动 %gx%g   逐帧宽: %s"
                  % (sw, sh, dw, dh, ",".join(str(r["w"]) for r in during)))
            print("      逐帧高: %s" % ",".join(str(r["h"]) for r in during))
            ew = (dw - sw) / sw * 100.0
            eh = (dh - sh) / sh * 100.0
            check("[%d%%/%s] 拖动期宽度不变" % (pct, axis), abs(ew) <= 0.8, "%+.2f%%" % ew)
            check("[%d%%/%s] 拖动期高度不变" % (pct, axis), abs(eh) <= 0.8, "%+.2f%%" % eh)
            if after:
                print("      松手后 %gx%g  %+.2f%%/%+.2f%%"
                      % (np.median([r["w"] for r in after]),
                         np.median([r["h"] for r in after]),
                         (np.median([r["w"] for r in after]) - sw) / sw * 100.0,
                         (np.median([r["h"] for r in after]) - sh) / sh * 100.0))
            # 面积/等效直径：采样差异会让 bbox 差 1-2px，但 mass/dia 几乎不变；
            # 真缩放则 mass 成比例变化。用它们区分「采样」vs「真尺寸改变」。
            sm = float(np.median([r["mass"] for r in still]))
            dm = float(np.median([r["mass"] for r in during]))
            sdia = float(np.median([r["dia"] for r in still]))
            ddia = float(np.median([r["dia"] for r in during]))
            print("      mass 静止%.0f 拖动%.0f (%+.2f%%)  dia 静止%.1f 拖动%.1f (%+.2f%%)"
                  % (sm, dm, (dm-sm)/sm*100.0, sdia, ddia, (ddia-sdia)/sdia*100.0))
    print("RESULT", "PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
