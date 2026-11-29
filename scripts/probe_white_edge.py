"""GPU 三明治白线探针：上层（above）图层带羽化边缘时，拖动其下方图层，
检查 above 纹理（-o-.bmp）与屏幕上边缘是否出现比源色亮得多的白线。

背景：用户报「刚切出来的图层没动，但移动比它更低的图层时四边有白线，
放手后消失」。怀疑 straighten_texture 的 unpremultiply 在低 alpha 边缘
把预乘 u8 舍入误差放大成 255。

构造：
  layers[0] = 深蓝不透明底（PSD composite）
  layers[1] = mover（将被拖动的活动层）
  layers[2] = feather（最上层，浅蓝矩形，四边 alpha 羽化 0..230）
select-layer:1 + gpu-gesture 触发三明治，抓 -o-.bmp，检查 feather 边缘。

usage: python scripts/probe_white_edge.py [--keep]
"""
from __future__ import annotations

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
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_white_edge")
PSD = os.path.join(TMP, "feather.psd")

W, H = 400, 300
FEATHER = dict(name="feather", top=60, left=90, w=220, h=170)
MOVER = dict(name="mover", top=40, left=40, w=120, h=100)
BG = (28, 42, 78)           # 深蓝底
SRC = (110, 180, 235)       # feather 浅蓝
EDGE = 12                   # 羽化宽度（像素），alpha 从 1 渐变到 230

ok = True


def check(name: str, cond: bool, extra: str = "") -> None:
    global ok
    ok = ok and cond
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra else ""))


def make_psd(path: str) -> None:
    import make_psd_fixture as mk
    sys.path.insert(0, os.path.join(ROOT, "scripts"))
    import make_psd_fixture as mk  # noqa

    def composite_channel(width, height, channel, alpha=255):
        v = BG[channel] if channel < 3 else 255
        return bytes([v]) * (width * height)

    mk.composite_channel = composite_channel

    def channel_data(layer, ci):
        w, h = layer["w"], layer["h"]
        out = bytearray(mk.U16(0))
        if layer["name"] == "feather":
            for y in range(h):
                for x in range(w):
                    d = min(x, y, w - 1 - x, h - 1 - y)
                    # 边缘第一圈 alpha=1（unpremultiply 放大最严重），向内渐增
                    a = 230 if d >= EDGE else max(1, round(230 * d / EDGE))
                    if ci == 3:
                        out.append(a)
                    else:
                        out.append(SRC[ci])
        else:
            if ci == 3:
                out += bytes([255]) * (w * h)
            else:
                out += bytes([MOVER["color"][ci] if "color" in MOVER else (200, 120, 60)[ci]]) * (w * h)
        return bytes(out)
    mk.channel_data = channel_data

    # specs[0] = 最高 z = layers[2] = feather；specs[1] = layers[1] = mover
    mk.write_psd(path, W, H, [
        dict(name="feather", top=FEATHER["top"], left=FEATHER["left"],
             w=FEATHER["w"], h=FEATHER["h"]),
        dict(name="mover", top=MOVER["top"], left=MOVER["left"],
             w=MOVER["w"], h=MOVER["h"]),
    ])


def latest_bmp(kind: str) -> str | None:
    files = glob.glob(os.path.join(TMP, f"imageedit-gpu-*-{kind}-*.bmp"))
    return max(files, key=lambda f: int(re.search(r"-(\d+)\.bmp$", f).group(1))) if files else None


def main() -> int:
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    make_psd(PSD)

    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = TMP
    qt_root = env.get("IMAGEEDIT_QT_ROOT", r"D:\Qt\6.8.3\msvc2022_64")
    env["PATH"] = os.path.join(qt_root, "bin") + ";" + env.get("PATH", "")
    log_path = os.path.join(TMP, "run.log")
    SCRIPT = "select-layer:1;gpu-hold:30,20"
    log = open(log_path, "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), PSD, "--script=" + SCRIPT],
        stdout=log, stderr=subprocess.STDOUT, env=env,
    )
    try:
        time.sleep(7)
    finally:
        proc.kill()
        proc.wait(timeout=10)
        log.close()

    log_text = open(log_path, encoding="utf-8", errors="replace").read()
    print("gpu-begin:", re.findall(r'"event":"gpu-begin","index":(\d+),"full":(\w+)', log_text))
    print("gesture:", '"event":"gpu-gesture","began":true,"landed":true' in log_text)

    o = latest_bmp("o")
    check("above 纹理已落盘", o is not None)
    if not o:
        return 1
    im = Image.open(o).convert("RGBA")
    a = np.asarray(im).astype(np.int16)
    print("above size", im.size)
    # feather 在目标分辨率的位置：纹理是整幅画布 target，需按缩放换算。
    # 直接找 alpha 在 (0,255) 之间的「半透明边缘」像素。
    alpha = a[:, :, 3]
    edge = (alpha > 0) & (alpha < 200)
    n = int(edge.sum())
    check("找到羽化边缘像素", n > 20, "n=%d" % n)
    if n == 0:
        return 1
    # 边缘像素里，RGB 各通道的分布
    rgb = a[:, :, :3][edge]
    al = alpha[edge]
    print("边缘 RGB min/max:", rgb.min(axis=0).tolist(), rgb.max(axis=0).tolist())
    print("边缘 alpha min/max:", int(al.min()), int(al.max()))
    # ★根因判据：极低 alpha(1-3) 的羽化边像素 straighten 后 RGB 绝不能
    #   超过源色 SRC。旧 unpremultiply 除以 a=1 把它放大成 (0,255,255)
    #   （G/B 从 180/235 冲到 255），QML smooth 缩放时这条高亮边污染邻居
    #   → 用户看到的白线。
    tiny = (alpha >= 1) & (alpha <= 3)
    tiny_rgb = a[:, :, :3][tiny]
    tiny_max = tiny_rgb.max(axis=0).tolist() if tiny.any() else []
    src = np.array(SRC)
    check("极低 alpha(1-3) 羽化边未放大成满值",
          (not tiny.any()) or (np.asarray(tiny_max) <= src + 8).all(),
          "n=%d max=%s src=%s" % (int(tiny.sum()), tiny_max, SRC))

    if "--keep" not in sys.argv:
        shutil.rmtree(TMP, ignore_errors=True)
    print("RESULT", "PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
