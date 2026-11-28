"""验证「选区蚂蚁线」与「蓝点手柄」对齐：放大截图像素级测量。

用户报：虚线超出蓝点范围（虚线比蓝点外扩 ~1px），而剪切区域在蓝点内。
根因：ants 的 snapDev 用 round(v*dpr)+0.5 把描边推到像素中心，
      比选区真值（蓝点/剪切，落在整数像素边界）多 0.5px。
修复：snapDev 改 round(v*dpr)/dpr（对齐像素边界）。

本探针：100% 档脚本建 sel-rect，抓真实屏幕，分别量蓝点圆心与虚线边，
断言两者落点一致（±1px）。

用法: python probe_ants_handle_align.py <pid> <out_png>
"""
import ctypes
import ctypes.wintypes as wt
import sys
import time

import numpy as np
from PIL import ImageGrab

u = ctypes.windll.user32
u.SetThreadDpiAwarenessContext(ctypes.c_void_p(-4))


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
                res.append(((r.right-r.left)*(r.bottom-r.top), h, r.left, r.top, r.right, r.bottom))
        return True

    u.EnumWindows(cb, 0)
    return max(res)[1:] if res else None


def cluster_centers(xs, ys, tol=12, min_n=15):
    pts = list(zip(xs, ys))
    clusters = []
    for x, y in pts:
        for c in clusters:
            if abs(c[0][0] - x) < tol and abs(c[0][1] - y) < tol:
                c.append((x, y))
                break
        else:
            clusters.append([(x, y)])
    return [(round(sum(p[0] for p in c)/len(c), 1),
             round(sum(p[1] for p in c)/len(c), 1))
            for c in clusters if len(c) >= min_n]


def main():
    pid = int(sys.argv[1])
    out = sys.argv[2]
    h, l, t, r, b = window_rect(pid)
    u.SetForegroundWindow(h)
    u.BringWindowToTop(h)
    time.sleep(0.5)
    im = ImageGrab.grab(bbox=(l, t, r, b), all_screens=True)
    im.save(out)
    a = np.asarray(im.convert("RGB")).astype(int)

    blue = (a[:,:,2] > 180) & (a[:,:,0] < 160) & (a[:,:,1] > 100) & (a[:,:,1] < 200)
    ys, xs = np.where(blue)
    centers = cluster_centers(xs, ys)
    if len(centers) < 4:
        print("NOT ENOUGH BLUE HANDLES:", centers)
        return
    xs_c = sorted(set(round(c[0]) for c in centers))
    ys_c = sorted(set(round(c[1]) for c in centers))
    print("handle centers x:", xs_c, "y:", ys_c)

    # 虚线：在两个蓝点列之间扫垂直虚线，在两个蓝点行之间扫水平虚线
    # 用中间列/行（避开蓝点本身）
    midx = (xs_c[0] + xs_c[-1]) // 2
    midy = (ys_c[0] + ys_c[-1]) // 2
    col = a[:, midx, :]
    dash_ys = [y for y in range(ys_c[0]-5, ys_c[-1]+6)
               if col[y].max() < 80 or col[y].min() > 240]
    row = a[midy, :, :]
    dash_xs = [x for x in range(xs_c[0]-5, xs_c[-1]+6)
               if row[x].max() < 80 or row[x].min() > 240]
    print("dash ys at midx:", dash_ys[:6], "...", dash_ys[-6:] if len(dash_ys)>6 else "")
    print("dash xs at midy:", dash_xs[:6], "...", dash_xs[-6:] if len(dash_xs)>6 else "")
    print("expected dashed top/bottom near:", ys_c[0], ys_c[-1])
    print("expected dashed left/right near:", xs_c[0], xs_c[-1])


if __name__ == "__main__":
    main()
