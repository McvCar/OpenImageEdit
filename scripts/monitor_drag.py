"""拖动期几何监视器：真实鼠标拖动时按固定间隔截图，记录「蓝色圆」的包围盒。

用途：定位「拖动时图层沿位移轴缩放」。探针走的是 Rust 脚本接口（`gpu-hold`），
和真实鼠标拖动（QML 传 toDispScale + 每帧 transform_update）不是同一条路径，
所以只能在用户真拖的时候采样。

输出 CSV：t_ms, x0, y0, x1, y1, w, h, gpu_live
限定画布区域采样，避免标题栏 / 侧栏的蓝色图标污染。

usage: python scripts/monitor_drag.py [--pid 32588] [--seconds 300] [--interval 0.15]
"""
from __future__ import annotations

import argparse
import os
import sys
import time

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import probe_drag_zoom as base

# 画布区域（100% 缩放下 900x600 画布在窗口里的位置，从截图量得，四周留白）
CANVAS = (100, 87, 1000, 687)


def blue_box(img, box):
    x0, y0, x1, y1 = box
    a = np.asarray(img.convert("RGB")).astype(np.int16)[y0:y1, x0:x1]
    r, g, b = a[:, :, 0], a[:, :, 1], a[:, :, 2]
    m = (b - np.maximum(r, g) > 60) & (b > 150)
    if m.sum() < 200:
        return None
    ys, xs = np.nonzero(m)
    return (int(xs.min()) + x0, int(ys.min()) + y0,
            int(xs.max()) + 1 + x0, int(ys.max()) + 1 + y0)


def gpu_live(pid: int, log_path: str) -> bool:
    """从日志尾部判断当前是否在 GPU 拖动中（gpu-begin 之后没见过落定）。"""
    try:
        with open(log_path, "rb") as f:
            f.seek(0, os.SEEK_END)
            n = min(f.tell(), 20000)
            f.seek(-n, os.SEEK_END)
            tail = f.read().decode("utf-8", "replace")
    except OSError:
        return False
    last_begin = tail.rfind('"event":"gpu-begin"')
    if last_begin < 0:
        return False
    # 落定会打 mark / layer-select 之后再 begin；粗略：begin 之后没有 gpu-hold 结束标记
    return tail.rfind('"event":"gpu-begin"') > tail.rfind('"event":"script-done"')


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--pid", type=int, default=0)
    ap.add_argument("--seconds", type=float, default=300.0)
    ap.add_argument("--interval", type=float, default=0.15)
    ap.add_argument("--out", default=os.path.join(os.environ.get("TEMP", "."), "drag_monitor.csv"))
    ap.add_argument("--log", default="/tmp/ie_run_v4.log")
    args = ap.parse_args()

    hwnd = base.find_main_window(args.pid) if args.pid else None
    if hwnd is None:
        print("no window for pid", args.pid)
        return 1

    f = open(args.out, "w", encoding="utf-8")
    f.write("t_ms,x0,y0,x1,y1,w,h\n")
    t0 = time.perf_counter()
    n = 0
    while time.perf_counter() - t0 < args.seconds:
        img = base.grab(hwnd)
        if img is not None:
            bb = blue_box(img, CANVAS)
            t = int((time.perf_counter() - t0) * 1000)
            if bb:
                f.write("%d,%d,%d,%d,%d,%d,%d\n" % (t, bb[0], bb[1], bb[2], bb[3],
                                                    bb[2] - bb[0], bb[3] - bb[1]))
            else:
                f.write("%d,,,,,,\n" % t)
            f.flush()
            n += 1
        time.sleep(args.interval)
    f.close()
    print("frames", n, "->", args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
