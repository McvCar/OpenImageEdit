"""框选区切出块 + 高倍放大拖动：直接断言 GPU 纹理边缘 alpha 硬切。

复现用户场景：
  1. 一张红色内容图（模拟海报），矩形框选区选中其中一条，ctrl+拖动切出成独立层
  2. 高倍放大（zoom 250/300%）
  3. 拖这个活动块不放手（gpu-hold）
  4. 抓 GPU 活动纹理 (-a-) 和上层纹理 (-o-)，直接看切出块边缘 alpha

判据（纹理级，不受棋盘格/窗口 UI 干扰）：
  - 切出块的直边 alpha 必须只有 0 或 255（无 1..254 中间值）
  - 有中间值 = resize_to 上采样把硬切边插成半透明 = 放大后的渐变白边根因

usage: python scripts/probe_cut_edge_alpha.py [--zoom=250] [--keep]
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
PY = sys.executable
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_cut_edge_alpha")
PSD = os.path.join(TMP, "cut.psd")

W, H = 1926, 1109
RED = (110, 35, 34)       # 用户截图里的深红内容
# 选区：画布中部一条横带
SEL = dict(x0=400, y0=300, x1=1200, y1=800)


def make_psd():
    sys.path.insert(0, os.path.join(ROOT, "scripts"))
    import make_psd_fixture as mk

    def composite_channel(width, height, channel, alpha=255):
        v = RED[channel] if channel < 3 else 255
        return bytes([v]) * (width * height)

    mk.composite_channel = composite_channel

    # ★单层红色可编辑图层：切出后洞直接透到透明背景 layers[0]，
    #   洞边缘才会透出棋盘格 —— 这才是用户真实场景。
    #   （若放不透明 bg 层，洞被 bg 填满就看不出渐变，之前的探针就栽在这。）
    def channel_data(layer, ci):
        w, h = layer["w"], layer["h"]
        out = bytearray(mk.U16(0))
        v = RED[ci] if ci < 3 else 255
        out += bytes([v]) * (w * h)
        return bytes(out)

    mk.channel_data = channel_data
    mk.write_psd(PSD, W, H, [dict(name="poster", top=0, left=0, w=W, h=H)])


def run(zoom, keep):
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = TMP
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(TMP, "run.log"), "w", encoding="utf-8")
    script = (
        "zoom:%d;"
        "select-layer:1;"
        "sel-rect:%d,%d,%d,%d;"
        "cut-sel;"
        "gpu-hold:12,8"
    ) % (zoom, SEL["x0"], SEL["y0"], SEL["x1"], SEL["y1"])
    proc = subprocess.Popen(
        [os.path.join(ROOT, "target", "debug", "imageedit.exe"), PSD,
         "--script=" + script],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    try:
        time.sleep(6)
    finally:
        proc.kill()
        try:
            proc.wait(timeout=10)
        except Exception:
            pass
        log.close()


def analyze():
    """抓所有 GPU 纹理，看红色块边缘 alpha。"""
    print("\n=== GPU 纹理 alpha 分析 ===")
    found = {}
    for f in sorted(glob.glob(os.path.join(TMP, "imageedit-gpu-*.bmp"))):
        try:
            im = Image.open(f).convert("RGBA")
        except Exception:
            continue
        key = os.path.basename(f).split("-")[-2]  # s/a/o
        # 取 tag 最大的（最新一帧）
        tag = int(os.path.basename(f).split("-")[-1].split(".")[0])
        if key not in found or tag > found[key][0]:
            found[key] = (tag, im)
    if not found:
        print("没找到 GPU 纹理")
        return False

    ok = True
    for key, (tag, im) in sorted(found.items()):
        a = np.asarray(im).astype(int)
        al = a[:, :, 3]
        vals = np.unique(al)
        mids = vals[(vals > 0) & (vals < 255)]
        print(f"[{key}] tag={tag} size={im.size} alpha唯一值={vals.tolist()[:20]}"
              + ("..." if len(vals) > 20 else ""))
        print(f"      中间alpha(1..254)像素数={(al>0).sum() and ((al>0)&(al<255)).sum()}")
        # 判定：三张纹理都不该有中间 alpha。挖洞后的 static(s) 边缘
        # 最容易出现 Triangle 插值残留，必须一起查。
        if key in ("a", "o", "s") and len(mids) > 0:
            # 统计中间 alpha 像素
            n_mid = int(((al > 0) & (al < 255)).sum())
            if n_mid > 0:
                print(f"      ★中间alpha像素={n_mid} —— 放大双线性插值痕迹")
                ok = False
    return ok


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
    run(zoom, keep)
    print("--- gpu-begin 日志 ---")
    logp = os.path.join(TMP, "run.log")
    if os.path.exists(logp):
        import re
        txt = open(logp, encoding="utf-8", errors="ignore").read()
        for m in re.findall(r'\{"phase":"ui","event":"gpu-begin"[^}]*\}', txt):
            print(m[:220])
    ok = analyze()
    print("\n结论:", "PASS 纹理边缘 alpha 硬切（无中间值）" if ok
          else "FAIL 仍有中间 alpha —— 渐变白边未消除")
    if keep:
        print("artifacts ->", TMP)
    else:
        shutil.rmtree(TMP, ignore_errors=True)


if __name__ == "__main__":
    main()
