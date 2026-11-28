"""框选拖动中抓屏：验证 selPreview 虚线是否跟手、是否往下偏移。

用法: python probe_rubber_band.py <pid> <out_dir>
先 --script=zoom:100;sel-none 起实例。本脚本用 SetCursorPos（精确屏幕
坐标）+ mouse_event（点击不带坐标，用当前光标位置）在画布内框选，
拖动**过程中**（未松手）抓真实屏幕像素。虚线框左上角必须贴住起点。
"""
import ctypes
import ctypes.wintypes as wt
import os
import sys
import time

from PIL import ImageGrab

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


def main():
    pid = int(sys.argv[1])
    out = sys.argv[2]
    os.makedirs(out, exist_ok=True)
    h, l, t, r, b = window_rect(pid)
    u.SetForegroundWindow(h)
    u.BringWindowToTop(h)
    time.sleep(0.4)
    # 画布可视区大致从窗口 y+72（工具栏下）到 y+732（状态栏上）
    sx, sy = l + 300, t + 250
    ex, ey = l + 620, t + 480
    move_to(sx, sy)
    time.sleep(0.15)
    p = wt.POINT()
    u.GetCursorPos(ctypes.byref(p))
    print("start target", (sx, sy), "actual", (p.x, p.y))
    click(True)
    time.sleep(0.1)
    for i in range(1, 21):
        move_to(sx + (ex - sx) * i / 20, sy + (ey - sy) * i / 20)
        time.sleep(0.02)
    u.GetCursorPos(ctypes.byref(p))
    print("end target", (ex, ey), "actual", (p.x, p.y))
    time.sleep(0.3)
    rr = wt.RECT()
    u.GetWindowRect(h, ctypes.byref(rr))
    im = ImageGrab.grab(bbox=(rr.left, rr.top, rr.right, rr.bottom),
                        all_screens=True)
    path = os.path.join(out, "rubber_during.png")
    im.save(path)
    print("saved", path, im.size,
          "expected box in window coords:",
          (sx - l, sy - t, ex - l, ey - t))
    click(False)
    time.sleep(0.3)
    im2 = ImageGrab.grab(bbox=(rr.left, rr.top, rr.right, rr.bottom),
                         all_screens=True)
    im2.save(os.path.join(out, "rubber_after.png"))


if __name__ == "__main__":
    main()
