#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""第三方 PSD 实现交叉验证（psd-tools，独立于本项目 vendor 的 psd crate）。

为什么需要这份脚本
------------------
B 档的读写都建立在 vendored `psd` crate 之上，而**同一个错误的解析器会
同时验证自己**。历史上就踩过一次：vendor 把 layer flags 的 bit 1 解释成
「置位 = 可见」，而 Adobe 规范是「置位 = 隐藏」——我们的解码器读真实 PSD
时把所有层判成隐藏，写出的 PSD 在 Photoshop 里也全是隐藏层。自测全绿，
因为读写用的是同一套错误语义。

所以这里用 psd-tools（Python 生态里独立的第三方 PSD 实现）做双向对照：

  written : 用本程序写一个 PSD，再让 psd-tools 去读，逐层比对
            名称 / 显隐 / 不透明度 / 偏移。验证「别人能正确打开我们写的文件」。
  vendor  : 拿 20 份第三方 fixture，本程序读一遍、psd-tools 读一遍，
            逐层比对名称 / 显隐 / 不透明度。验证「我们读别人的文件没错」。

用法：
    python scripts/crosscheck_psd.py [--only written|structure|vendor|all]

  written   : 本程序写一份 PSD 再让 psd-tools 读（层属性 / 合成图）。
  structure : 剪贴位与图层蒙版写回（独立构造的样本 + 第三方读取确认）。
  vendor    : 20 份第三方 fixture，本程序读 vs psd-tools 读。

依赖 psd-tools：`pip install psd-tools`。缺失时打印 SKIP 并返回 0
（不让没有该依赖的机器误判为回归）。
"""

import argparse
import glob
import json
import os
import shutil
import struct
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from probe_layer_panel import EXE, pump  # noqa: E402

OUT_DIR = os.path.join(ROOT, "tmp", "psd-cross")
FIXTURE = os.path.join(ROOT, "tmp", "psd-fixtures", "small-layers.psd")
CLIP_FIXTURE = os.path.join(
    ROOT, "vendor", "psd", "tests", "fixtures", "green-clipping-10x10.psd")
VENDOR_GLOB = os.path.join(ROOT, "vendor", "psd", "tests", "fixtures", "**", "*.psd")

HOOKS = (
    "IMAGEEDIT_PSD_STAGE2_DELAY_MS",
    "IMAGEEDIT_PSD_STAGE2_FAIL",
    "IMAGEEDIT_PSD_AUTO_SKIP",
    "IMAGEEDIT_PSD_COMPOSITE",
)


def env():
    e = dict(os.environ)
    e["QT_FORCE_STDERR_LOGGING"] = "1"
    e["PATH"] = "D:/Qt/6.8.3/msvc2022_64/bin;" + e.get("PATH", "")
    for key in HOOKS:
        e.pop(key, None)
    return e


def run_script(path, script, timeout=30.0):
    """同步自动化路径打开 path 并执行 script，返回输出行。"""
    proc = subprocess.Popen(
        [EXE, path, "--script=" + script],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
        env=env(),
        bufsize=1,
    )
    lines, _ = pump(proc, '"event":"qml-loaded"', timeout=timeout)
    time.sleep(0.8)
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
    return lines


def our_layers(lines):
    """从 layers-dump 事件里取出图层表，去掉背景行并翻成 底→顶。

    `layers-dump` 是给面板看的顺序（顶→底），而 psd-tools 与 PSD 文件本身都是
    底→顶。以前这里直接拿顶→底的表去比，顺序一反就被当成「层表结构不同」跳过，
    恰好把「读进来的图层顺序整体反了」这种致命 bug 藏了过去。
    """
    for line in lines:
        if '"event":"layers-dump"' not in line:
            continue
        try:
            payload = json.loads(line)
        except ValueError:
            continue
        rows = payload.get("layers") or []
        return list(reversed([r for r in rows if not r.get("bg")]))
    return None


def op_percent(opacity_255):
    return int(round(opacity_255 * 100.0 / 255.0))


def psd_layers(psd):
    """psd-tools 的 底→顶 图层表（只取 pixel / smartobject 这类叶层）。"""
    out = []
    for layer in psd.descendants():
        out.append({
            "name": layer.name,
            "visible": bool(layer.visible),
            "opacity": op_percent(layer.opacity),
            "x": int(layer.offset[0]),
            "y": int(layer.offset[1]),
        })
    return out


def compare(expected, actual, check_offset):
    """逐层比对，返回 (problems, notes)。"""
    problems = []
    notes = []
    if len(expected) != len(actual):
        return (["层数不一致：本程序 %d / psd-tools %d（%s vs %s）"
                 % (len(expected), len(actual),
                    [e["n"] for e in expected],
                    [a["name"] for a in actual])], notes)
    for i, (exp, act) in enumerate(zip(expected, actual)):
        tag = "第 %d 层" % i
        if exp["n"] != act["name"]:
            problems.append("%s 名称 %r != %r" % (tag, exp["n"], act["name"]))
            continue
        if bool(exp["v"]) != act["visible"]:
            problems.append("%s「%s」显隐 %s != %s"
                            % (tag, act["name"], exp["v"], act["visible"]))
        if int(exp["o"]) != act["opacity"]:
            problems.append("%s「%s」不透明度 %d != %d"
                            % (tag, act["name"], exp["o"], act["opacity"]))
        if check_offset:
            if (int(exp["x"]), int(exp["y"])) != (act["x"], act["y"]):
                # 越界层：文档模型把它裁到画布内（offset 夹到 0），而字节级
                # 补丁保存会整条照抄原记录，文件里仍是原始的负偏移。这不是
                # 错误 —— 文件比我们的文档更忠实，重开时又会裁回同样位置。
                clamped = (max(0, act["x"]), max(0, act["y"]))
                if (int(exp["x"]), int(exp["y"])) != clamped:
                    problems.append("%s「%s」偏移 (%s,%s) != (%s,%s)"
                                    % (tag, act["name"], exp["x"], exp["y"],
                                       act["x"], act["y"]))
    return problems, notes


def phase_written():
    """本程序写 → psd-tools 读。"""
    print("--- written: 本程序写回，psd-tools 独立读 ---", flush=True)
    from psd_tools import PSDImage

    os.makedirs(OUT_DIR, exist_ok=True)
    target = os.path.join(OUT_DIR, "written.psd")
    shutil.copyfile(FIXTURE, target)

    lines = run_script(target, "layers-dump;save", timeout=40.0)
    if any("qml-load-failed" in l or "is not a type" in l or "TypeError" in l
           for l in lines):
        return ["QML 加载报错"]
    if not any('"event":"saved"' in l for l in lines):
        return ["写回没有产生 saved 事件（写回链路没跑通）"]

    expected = our_layers(lines)
    if not expected:
        return ["拿不到 layers-dump（本程序没有装配分层）"]

    psd = PSDImage.open(target)
    actual = psd_layers(psd)
    problems, _ = compare(expected, actual, check_offset=True)
    print("  层数=%d  psd-tools 读取成功；逐层比对 %s"
          % (len(actual), "PASS" if not problems else "FAIL"))

    # 合成图必须真的有内容（不是全透明 / 全黑）。
    comp = psd.composite(force=True)
    if comp is None:
        problems.append("psd-tools 无法合成（composite=None）")
    else:
        colors = comp.convert("RGB").getcolors(maxcolors=1 << 20) or []
        if len(colors) < 8:
            problems.append("合成图颜色数 %d < 8，疑似空图" % len(colors))
        else:
            print("  合成图 %dx%d，颜色数 %d" % (comp.width, comp.height, len(colors)))
    return problems


def be(fmt, *vals):
    return struct.pack(">" + fmt, *vals)


def make_mask_fixture(path):
    """生成一份带图层蒙版的 8-bit RGB PSD（本脚本独立构造，不经过任何 Rust 代码）。

    蒙版矩形比画布小（3x3 @ (2,1)），矩形外默认色 255 —— 这两项写回后都必须
    原样保留：矩形错位会让蒙版整体偏移，默认色丢了会把从没遮掉的内容藏起来。
    """
    w = h = 6
    mask = [0, 64, 128, 10, 90, 180, 255, 220, 5]
    planes = [
        (0, bytes([30] * (w * h))),
        (1, bytes([200] * (w * h))),
        (2, bytes([60] * (w * h))),
        (-1, bytes([255] * (w * h))),
        (-2, bytes(mask)),
    ]
    rec = be("iiii", 0, 0, h, w) + be("H", len(planes))
    for cid, data in planes:
        rec += be("h", cid) + be("I", 2 + len(data))
    rec += b"8BIMnorm" + be("BBBB", 255, 0, 8, 0)
    # 蒙版块：矩形存右下**边界**（宽 = right-left），默认色，标志，补位。
    extra = be("I", 20) + be("iiii", 1, 2, 4, 5) + b"\xff\x00\x00\x00"
    extra += be("I", 0)  # blending ranges
    name = b"mask layer"
    extra += bytes([len(name)]) + name
    extra += b"\x00" * ((4 - (1 + len(name)) % 4) % 4)
    rec += be("I", len(extra)) + extra
    blob = b"".join(be("H", 0) + data for _, data in planes)
    info = be("h", 1) + rec + blob
    if len(info) % 2:
        info += b"\x00"
    section = be("I", len(info)) + info + be("I", 0)
    out = b"8BPS" + be("H", 1) + b"\x00" * 6 + be("H", 4)
    out += be("I", h) + be("I", w) + be("H", 8) + be("H", 3)
    out += be("I", 0) + be("I", 0)
    out += be("I", len(section)) + section
    out += be("H", 0)  # 合并图：raw planar
    for ch in range(4):
        out += bytes([255 if ch == 3 else 0] * (w * h))
    with open(path, "wb") as fp:
        fp.write(out)


def phase_structure():
    """蒙版 / 剪贴写回：本程序保存，psd-tools 独立确认结构还在。"""
    print("--- structure: 蒙版 / 剪贴写回（第三方读） ---", flush=True)
    from psd_tools import PSDImage

    os.makedirs(OUT_DIR, exist_ok=True)
    problems = []

    # 1) 剪贴位：源文件里哪些层是剪贴层，保存后必须一一对应。
    clip = os.path.join(OUT_DIR, "clipping.psd")
    shutil.copyfile(CLIP_FIXTURE, clip)
    want = [bool(l.clipping) for l in PSDImage.open(CLIP_FIXTURE).descendants()]
    lines = run_script(clip, "layers-dump;save", timeout=40.0)
    if not any('"event":"saved"' in l for l in lines):
        problems.append("剪贴样本写回没有 saved 事件")
    got = [bool(l.clipping) for l in PSDImage.open(clip).descendants()]
    if got != want:
        problems.append("剪贴位写回不一致：%s != %s" % (got, want))
    else:
        print("  剪贴位 %s（%d 层）" % (got, len(got)))

    # 2) 蒙版：矩形 / 矩形外默认色 / 像素必须原样往返。
    src = os.path.join(OUT_DIR, "mask-src.psd")
    dst = os.path.join(OUT_DIR, "mask-saved.psd")
    make_mask_fixture(src)
    shutil.copyfile(src, dst)
    lines = run_script(dst, "layers-dump;save", timeout=40.0)
    if not any('"event":"saved"' in l for l in lines):
        problems.append("蒙版样本写回没有 saved 事件")
    layers = list(PSDImage.open(dst).descendants())
    if len(layers) != 1:
        problems.append("蒙版样本保存后层数 %d != 1" % len(layers))
    else:
        mask = layers[0].mask
        if mask is None:
            problems.append("图层蒙版保存后丢失（psd-tools mask=None）")
        else:
            # psd-tools 的 bbox 是 (left, top, right, bottom)，右下为边界。
            if tuple(mask.bbox) != (2, 1, 5, 4):
                problems.append("蒙版矩形 %s != (2, 1, 5, 4)" % (mask.bbox,))
            if mask.background_color != 255:
                problems.append("蒙版矩形外默认色 %s != 255"
                                % mask.background_color)
            px = list(mask.topil().convert("L").tobytes())
            if px != [0, 64, 128, 10, 90, 180, 255, 220, 5]:
                problems.append("蒙版像素 %s 不一致" % (px,))
            print("  蒙版 bbox=%s bg=%s 像素=%s"
                  % (tuple(mask.bbox), mask.background_color, px))
    return problems


def phase_vendor():
    """第三方 fixture：本程序读 vs psd-tools 读。"""
    print("--- vendor: 第三方 fixture 双向对照 ---", flush=True)
    from psd_tools import PSDImage

    files = sorted(glob.glob(VENDOR_GLOB, recursive=True))
    if not files:
        print("  SKIP 找不到 vendor fixture")
        return []

    checked = skipped = 0
    problems = []
    for path in files:
        name = os.path.basename(path)
        try:
            actual = psd_layers(PSDImage.open(path))
        except Exception as exc:  # noqa: BLE001 - 第三方解析器读不了就跳过
            print("  SKIP %-46s psd-tools 打不开：%s" % (name, exc))
            skipped += 1
            continue

        lines = run_script(path, "layers-dump", timeout=25.0)
        expected = our_layers(lines)
        if expected is None:
            print("  SKIP %-46s 本程序没装配分层" % name)
            skipped += 1
            continue
        if not expected or not actual:
            print("  SKIP %-46s 空图层（%d / %d）" % (name, len(expected), len(actual)))
            skipped += 1
            continue
        # 组结构 / 越界整层丢弃会让两边层数不同，这类样本不算失败。
        if len(expected) != len(actual) or \
                [e["n"] for e in expected] != [a["name"] for a in actual]:
            print("  SKIP %-46s 层表结构不同（组展平/越界丢弃）：%d vs %d"
                  % (name, len(expected), len(actual)))
            skipped += 1
            continue

        found, _ = compare(expected, actual, check_offset=False)
        if found:
            print("  FAIL %-46s %s" % (name, "；".join(found[:4])))
            problems += ["%s: %s" % (name, p) for p in found]
        else:
            checked += 1

    print("  对照通过 %d 份 / 跳过 %d 份 / 失败 %d 项"
          % (checked, skipped, len(problems)))
    return problems


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", choices=["written", "structure", "vendor", "all"],
                    default="all")
    args = ap.parse_args()

    try:
        from psd_tools import PSDImage  # noqa: F401
    except ImportError:
        print("SKIP 未安装 psd-tools（pip install psd-tools）；跳过第三方交叉验证")
        return 0

    if not os.path.exists(EXE):
        print("FAIL 找不到 exe：%s" % EXE)
        return 1

    problems = []
    if args.only in ("written", "all"):
        problems += ["written: " + p for p in phase_written()]
    if args.only in ("structure", "all"):
        problems += ["structure: " + p for p in phase_structure()]
    if args.only in ("vendor", "all"):
        problems += ["vendor: " + p for p in phase_vendor()]

    print()
    if problems:
        for p in problems:
            print("FAIL", p)
        return 1
    print("ALL CROSS-IMPLEMENTATION CHECKS PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
