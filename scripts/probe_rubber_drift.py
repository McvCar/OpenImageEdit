"""框选拖动中连续抓多帧：验证 selPreview 虚线不再逐帧往下漂移。

修复前：Qt Canvas 的 Context2D translate 在重绘间累积，虚线每帧下移，
        很快跑出鼠标位置（用户报「虚线自己往下跑 / 消失」）。
修复后：onPaint 开头 setTransform 重置，虚线必须稳定贴住鼠标起点。

用法: python probe_rubber_drift.py <pid> <out_dir>
"""
import ctypes
import ctypes.wintypes as wt
import os
import sys
import time

import numpy as np
from PIL import Image, ImageGrab

u = ctypes.windll.user32
u.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))


def move_to(x, y):
    u.SetCursorPos(int(x), int(y))


def click(down):
    u.mouse_event(0x0002 if down else 0x0004, 0, 0, 0, 0)


def window_rect(pid):
    res = []

    @ctypes.WINFUNCTYPE(ctypes.c_bool, wt.HWND, wt.LPARAM)
    def cb(h, _):
        p = wt.DWORD()
        u.GetWindowThreadProcessId(h, ctypes.byref(p))
        if p.value == pid and u.IsWindowVisible(h):
            r = wt.RECT()
            u.GetWindowRect(h, ctypes.byref(r))
            if (r.right - r.left) * (r.bottom - r.top) > 100000:
                res.append((h, r.left, r.top, r.right, r.bottom))
        return True

    u.EnumWindows(cb, 0)
    return res[0] if res else None


def line_y_in_col(arr, x, y_lo, y_hi):
    """在给定列找虚线（深色像素）的 y 位置集合。"""
    col = arr[y_lo:y_hi, x, :3]
    dark = np.where(col.mean(axis=1) < 90)[0] + y_lo
    return dark


def main():
    pid = int(sys.argv[1])
    out = sys.argv[2]
    os.makedirs(out, exist_ok=True)
    h, l, t, r, b = window_rect(pid)
    u.SetForegroundWindow(h)
    u.BringWindowToTop(h)
    time.sleep(0.5)

    sx, sy = l + 300, t + 250
    ex, ey = l + 620, t + 480
    move_to(sx, sy)
    time.sleep(0.15)
    click(True)
    time.sleep(0.1)

    frames = []
    for i in range(1, 16):
        move_to(sx + (ex - sx) * i / 15, sy + (ey - sy) * i / 15)
        time.sleep(0.06)
        if i in (3, 6, 9, 12, 15):
            im = ImageGrab.grab(bbox=(l, t, r, b), all_screens=True)
            p = os.path.join(out, "frame_%02d.png" % i)
            im.save(p)
            frames.append((i, p))

    click(False)
    time.sleep(0.3)

    print("frames:", [os.path.basename(p) for _, p in frames])
    print("expected box (window coords):",
          (sx - l, sy - t, ex - l, ey - t))
    # 分析每帧中「起点附近那一列」的虚线 y：稳定 = 修复有效
    for i, p in frames:
        arr = np.asarray(Image.open(p).convert("RGB")).astype(int)
        # 起点 x=300 附近，向下找虚线（避开鼠标光标圈）
        ys = line_y_in_col(arr, 300, 230, 500)
        print("frame %02d: dark pixels near x=300 y=230..500 -> %d, first=%s last=%s"
              % (i, len(ys),
                 int(ys[0]) if len(ys) else None,
                 int(ys[-1]) if len(ys) else None))


if __name__ == "__main__":
    main()
