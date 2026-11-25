#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成双图层复现素材 probe-two-layers.psd（放在项目根目录）。

对应 bug：切出的硬边矩形图层不动，拖动其下方图层时矩形四边出现白线，
放手后白线消失。单图层 PNG 复现不了，必须两个图层。

忠实复现用户真实场景：从深灰底上「切出」蓝块后——
  layers[1] = 底层深灰块，但蓝块原位置被挖成透明洞（选中它拖动）
  layers[2] = 浅蓝硬边矩形（切出的块，不动，盖在洞上，观察四边）
拖底层时透明洞跟着移开，蓝块边缘混到棋盘格 → 白线。这才是能测出的双图层。

用法： python scripts/make_two_layer_probe.py
"""
import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
import make_psd_fixture as mk

OUT = ROOT / "probe-two-layers.psd"
# 画布刻意做小：200% 缩放时整幅(600x480)仍在视口内，能同时看到矩形四边 + 洞。
W, H = 300, 240
BG = (24, 28, 34)        # 下方可拖动层：深灰
RECT = (70, 120, 200)    # 上层硬边矩形：浅蓝
RECT_BOX = dict(top=40, left=50, w=200, h=160)


def main():
    def composite_channel(width, height, channel, alpha=255):
        v = BG[channel] if channel < 3 else 255
        return bytes([v]) * (width * height)

    mk.composite_channel = composite_channel

    def channel_data(layer, ci):
        w, h = layer["w"], layer["h"]
        out = bytearray(mk.U16(0))
        color = RECT if layer["name"] == "upper" else BG
        v = color[ci] if ci < 3 else 255
        if layer["name"] == "lower":
            # 底层在蓝块原位置挖一个透明洞：alpha=0（RGB 保持深灰）。
            # 洞的矩形坐标与上层 RECT_BOX 一致。
            for y in range(h):
                row = bytearray()
                for x in range(w):
                    if ci == 3 and (RECT_BOX["left"] <= x < RECT_BOX["left"] + RECT_BOX["w"]
                                    and RECT_BOX["top"] <= y < RECT_BOX["top"] + RECT_BOX["h"]):
                        row.append(0)
                    else:
                        row.append(v)
                out += row
        else:
            out += bytes([v]) * (w * h)
        return bytes(out)

    mk.channel_data = channel_data

    # 注意：make_psd_fixture.write_psd 传入列表的【第一个最终在最上层】，
    # 即 upper 落到 layers[2]，lower 落到 layers[1]。
    mk.write_psd(OUT, W, H, [
        dict(name="upper", **RECT_BOX),
        dict(name="lower", top=0, left=0, w=W, h=H),
    ])
    print("%s  %d bytes" % (OUT, OUT.stat().st_size))


if __name__ == "__main__":
    main()
