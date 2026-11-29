"""带位移时：GPU 拖动帧 vs CPU 落定帧里"活动层"的尺寸是否一致。

用户报告：放手后切出块视觉缩小，且下次拖动保持、再放手刷新。
GEOM 探针证明文档 bounds 不变 → 问题在显示帧。零位移已证纹理一致，
本探针测**有位移**路径：gpu-hold 导出 active 纹理（层在原位），
gpu-gesture 导出 preview（层在 offset+delta），提取各自图层 bbox 比尺寸。

用法：python scripts/probe_disp_size.py [--zoom=29] [--keep]
"""
from __future__ import annotations

import glob
import os
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = r"D:\Users\Pictures\cao.jpg"
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_disp_size")


def run(mode, zoom, dx, dy, keep):
    d = os.path.join(TMP, mode)
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d, exist_ok=True)
    sp = os.path.join(d, "cao.jpg")
    shutil.copy(SRC, sp)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = d
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(d, "run.log"), "w", encoding="utf-8")
    disp = zoom / 100.0
    if mode == "hold":
        drag = "gpu-hold:%d,%d,%.6f" % (dx, dy, disp)
    else:
        drag = "gpu-gesture:%d,%d,%.6f" % (dx, dy, disp)
    # 选区 1200x800，与视频比例接近；切出后选中新层
    script = ("zoom:%d;unlock-base;sel-rect:1327,643,2527,1443;cut-sel;sel-none;%s"
              % (zoom, drag))
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), sp, "--script=" + script],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    try:
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 12:
            if glob.glob(os.path.join(d, "imageedit-gpu-*-a-*.bmp")) or glob.glob(
                    os.path.join(d, "imageedit-preview-*.bmp")):
                break
            time.sleep(0.05)
        time.sleep(2)
    finally:
        proc.kill()
        try: proc.wait(timeout=10)
        except Exception: pass
        log.close()
    return d


def newest(d, pat):
    fs = glob.glob(os.path.join(d, pat))
    if not fs:
        return None
    return max(fs, key=lambda p: int(os.path.basename(p).split("-")[-1].split(".")[0]))


def red_bbox(path):
    a = np.asarray(Image.open(path).convert("RGBA")).astype(int)
    # 绿色衣服块：G明显>B 且 G>R？cao.jpg人物衣服偏绿；用非透明+绿判定
    r, g, b, al = a[:, :, 0], a[:, :, 1], a[:, :, 2], a[:, :, 3]
    m = (al > 100) & (g > b + 8) & (g > r + 3) & (g > 40)
    ys, xs = np.where(m)
    if len(xs) < 100:
        return None
    return (int(xs.min()), int(ys.min()), int(xs.max()), int(ys.max()), len(xs))


def main():
    keep = "--keep" in sys.argv
    zoom = 29
    dx, dy = 100, 60
    for a in sys.argv:
        if a.startswith("--zoom="):
            zoom = int(a.split("=", 1)[1])
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    hd = run("hold", zoom, dx, dy, keep)
    ld = run("land", zoom, dx, dy, keep)
    fa = newest(hd, "imageedit-gpu-*-a-*.bmp")
    fp = newest(ld, "imageedit-preview-*.bmp")
    print("GPU active:", fa)
    print("CPU preview:", fp)
    if not fa or not fp:
        print("纹理缺失"); return
    ba = red_bbox(fa)
    bp = red_bbox(fp)
    print("GPU 图层 bbox:", ba)
    print("CPU 图层 bbox:", bp)
    if ba and bp:
        print("GPU 图层尺寸: %dx%d" % (ba[2]-ba[0], ba[3]-ba[1]))
        print("CPU 图层尺寸: %dx%d" % (bp[2]-bp[0], bp[3]-bp[1]))
    # 纹理尺寸
    print("纹理尺寸:", Image.open(fa).size, Image.open(fp).size)
    print("artifacts ->", TMP)


if __name__ == "__main__":
    main()
