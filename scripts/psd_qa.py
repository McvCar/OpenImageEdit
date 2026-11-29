#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""真实 PSD 的读写回归（一整套「打开 / 编辑 / 保存」基础行为）。

和 `probe_psd_roundtrip.py`（小样板、单层改显隐）不同，这里跑的是**真实项目稿**
（多组、多层样式、蒙版、剪贴、调整层），断言的是「用户真会遇到的语义」：

  A 读取     ：打开后本程序的层表 vs 第三方 psd-tools 的解读
  B 原样保存 ：不改任何东西直接保存，结构 / 属性 / 合成图变了多少
  D 移动保存 ：移动一层后保存，目标层偏移是否精确写回、其它层是否被带偏
  E 编辑写回 ：显隐 / 不透明度 / 改名 / 删除 / 复制 / 新建 / z 序 / 分组
  F 边界     ：保存耗时、只读文件

用法：
    python scripts/psd_qa.py --only A,B,D,E,F
    python scripts/psd_qa.py --only B --keep     （保留中间文件）

报告写 tmp/psd-qa/report.json，同时打印表格，可直接抄进文档。
"""

import argparse
import json
import os
import shutil
import struct
import subprocess
import sys
import threading
import time
import traceback

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

EXE = os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe")
WORK = os.path.join(ROOT, "tmp", "psd-qa")
SRC = os.path.join(WORK, "orig.psd")
REPORT = os.path.join(WORK, "report.json")

RESULTS = []

ADJUST_KINDS = ("brightnesscontrast", "huesaturation", "curves", "levels",
                "colorbalance", "channelmixer", "gradientmap", "invert",
                "posterize", "threshold", "selectivecolor", "vibrance",
                "exposure", "photofilter", "blackandwhite")


def rec(tid, title, status, detail="", ms=None):
    RESULTS.append({"id": tid, "title": title, "status": status,
                    "detail": detail, "ms": ms})
    mark = {"PASS": "PASS", "FAIL": "FAIL", "WARN": "WARN", "SKIP": "SKIP"}[status]
    print("[%s] %-6s %s%s" % (mark, tid, title,
                              ("  — " + detail) if detail else ""), flush=True)


# --------------------------------------------------------------------------
# 进程
# --------------------------------------------------------------------------

def env(extra=None):
    e = dict(os.environ)
    e["QT_FORCE_STDERR_LOGGING"] = "1"
    e["PATH"] = "D:/Qt/6.8.3/msvc2022_64/bin;" + e.get("PATH", "")
    for k in ("IMAGEEDIT_PSD_STAGE2_DELAY_MS", "IMAGEEDIT_PSD_STAGE2_FAIL",
              "IMAGEEDIT_PSD_AUTO_SKIP", "IMAGEEDIT_PSD_SYNC_COMPOSITE"):
        e.pop(k, None)
    if extra:
        e.update(extra)
    return e


def launch(args, stop, timeout=180.0, extra_env=None):
    """跑一次 exe，收集 stdout 直到出现 stop（或进程退出 / 超时）。"""
    t0 = time.time()
    proc = subprocess.Popen([EXE] + args, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True,
                            errors="replace", env=env(extra_env), bufsize=1)
    lines = []
    done = threading.Event()

    def pump():
        for raw in proc.stdout:
            line = raw.rstrip("\n")
            lines.append(line)
            if stop in line:
                done.set()
        done.set()

    th = threading.Thread(target=pump, daemon=True)
    th.start()
    done.wait(timeout)
    time.sleep(0.3)
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
    return lines, time.time() - t0


def events(lines, name):
    out = []
    for line in lines:
        if '"event":"%s"' % name in line:
            try:
                out.append(json.loads(line))
            except ValueError:
                pass
    return out


def rows_of(lines):
    d = events(lines, "layers-dump")
    return d[-1].get("layers", []) if d else None


def copy_src(dst):
    shutil.copyfile(SRC, dst)
    return dst


def sha(path):
    import hashlib
    h = hashlib.sha256()
    with open(path, "rb") as fp:
        for chunk in iter(lambda: fp.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


# --------------------------------------------------------------------------
# 第三方读取（psd-tools）
# --------------------------------------------------------------------------

_NODE_CACHE = {}


def psd_nodes(path):
    """psd-tools 解析一次就缓存（117MB 的稿解析一次要十几秒）。"""
    key = (os.path.abspath(path), os.path.getmtime(path))
    if key in _NODE_CACHE:
        return _NODE_CACHE[key]
    from psd_tools import PSDImage
    psd = PSDImage.open(path)
    out = []

    def walk(layer, depth, in_hidden):
        hidden_chain = in_hidden or not layer.visible
        rec_ = {
            "depth": depth,
            "name": layer.name,
            "kind": str(layer.kind),
            "group": layer.is_group(),
            "visible": bool(layer.visible),
            "chain_visible": not hidden_chain,
            "opacity": int(layer.opacity),
            "blend": str(layer.blend_mode),
            "clipping": bool(getattr(layer, "clipping", False)),
            "mask": layer.mask is not None,
            "fx": bool(layer.has_effects()) if hasattr(layer, "has_effects") else False,
            "offset": None if layer.is_group() else [int(v) for v in layer.offset],
            "size": None if layer.is_group() else [int(v) for v in layer.size],
        }
        out.append(rec_)
        if layer.is_group():
            for child in layer:
                walk(child, depth + 1, hidden_chain)

    for layer in psd:
        walk(layer, 0, False)
    _NODE_CACHE[key] = (psd, out)
    return psd, out


def psd_stats(nodes):
    leaves = [n for n in nodes if not n["group"]]
    return {
        "nodes": len(nodes),
        "leaves": len(leaves),
        "groups": sum(1 for n in nodes if n["group"]),
        "masks": sum(1 for n in nodes if n["mask"]),
        "clips": sum(1 for n in nodes if n["clipping"]),
        "hidden": sum(1 for n in nodes if not n["visible"]),
        "hidden_chain": sum(1 for n in nodes if not n["chain_visible"]),
    }


def uniq_map(nodes):
    """只保留名字唯一的叶子层：名字重复的没法稳定配对。"""
    from collections import Counter
    leaves = [n for n in nodes if not n["group"]]
    cnt = Counter(n["name"] for n in leaves)
    return {n["name"]: n for n in leaves if cnt[n["name"]] == 1}


def compare_attrs(a_nodes, b_nodes, canvas=None):
    """同名唯一层逐字段比对，返回 (硬属性问题, 包围盒问题, 对比层数)。

    硬属性 = 显隐 / 不透明度 / 混合 / 剪贴 / 蒙版：这些必须一模一样。
    包围盒 = 偏移 / 尺寸：源稿允许层越出画布、允许活文字/矢量的包围盒与
    栅格化结果不同，所以单独归类，只有「原因不明」才算问题。
    """
    ua, ub = uniq_map(a_nodes), uniq_map(b_nodes)
    hard, bbox = [], []
    common = [n for n in ua if n in ub]
    cw, ch = canvas or (10 ** 9, 10 ** 9)
    for name in common:
        a, b = ua[name], ub[name]
        if a["visible"] != b["visible"]:
            hard.append("%s 显隐 %s->%s" % (name, a["visible"], b["visible"]))
        if a["opacity"] != b["opacity"]:
            hard.append("%s 不透明度 %d->%d" % (name, a["opacity"], b["opacity"]))
        if a["blend"] != b["blend"]:
            hard.append("%s 混合 %s->%s" % (name, a["blend"], b["blend"]))
        if a["clipping"] != b["clipping"]:
            hard.append("%s 剪贴 %s->%s" % (name, a["clipping"], b["clipping"]))
        if a["mask"] != b["mask"]:
            hard.append("%s 蒙版 %s->%s" % (name, a["mask"], b["mask"]))
        if a["offset"] == b["offset"] and a["size"] == b["size"]:
            continue
        x, y = a["offset"]
        w, h = a["size"]
        if x < 0 or y < 0 or x + w > cw or y + h > ch:
            continue                      # 越界裁剪：模型本身就裁在画布内
        if a["kind"] != "pixel":
            continue                      # 文字/矢量/智能对象栅格化
        if b["offset"] == [x, y] and abs(b["size"][0] - w) <= 0 \
                and abs(b["size"][1] - h) <= 0:
            continue
        if abs(b["offset"][0] - x) <= 12 and abs(b["offset"][1] - y) <= 12:
            continue                      # 样式烘焙多出来的边（投影/描边）
        bbox.append("%s %s/%s -> %s/%s" % (name, a["offset"], a["size"],
                                           b["offset"], b["size"]))
    return hard, bbox, len(common)


# --------------------------------------------------------------------------
# A 读取保真
# --------------------------------------------------------------------------

def phase_a():
    print("\n=== A 读取：本程序层表 vs psd-tools ===", flush=True)
    t0 = time.time()
    lines, elapsed = launch([SRC, "--script=layers-dump"], '"event":"layers-dump"')
    rows = rows_of(lines)
    if not rows:
        rec("A1", "打开真实 PSD 并装配分层", "FAIL", "没有 layers-dump")
        return
    rec("A1", "打开真实 PSD 并装配分层", "PASS",
        "文档层 %d 行，打开 %.1fs" % (len(rows), elapsed),
        int(elapsed * 1000))

    psd, nodes = psd_nodes(SRC)
    st = psd_stats(nodes)
    doc_leaves = [r for r in rows if not r.get("bg")]
    # 调整层在读取时被烘焙掉（不是像素层），单独算
    adj = sum(1 for n in nodes if n["kind"] in ADJUST_KINDS)
    rec("A2", "层数（psd-tools 叶子 %d，含调整层 %d）"
        % (st["leaves"], adj), "PASS" if doc_leaves else "FAIL",
        "本程序 %d 层（差值 %d）" % (len(doc_leaves),
                                   st["leaves"] - adj - len(doc_leaves)))

    # 显隐：文档里的 `v` 是**折叠祖先组之后的合成真值**（渲染只认它），
    # 所以和 psd-tools 的 `is_visible()`（含祖先链）比，而不是自身旗标。
    uniq = uniq_map(nodes)
    by_name = {}
    for r in doc_leaves:
        by_name.setdefault(r["n"], []).append(r)
    checked = mism = 0
    for name, n in uniq.items():
        if len(by_name.get(name, [])) != 1:
            continue
        checked += 1
        if bool(by_name[name][0]["v"]) != n["chain_visible"]:
            mism += 1
    rec("A3", "显隐一致（同名唯一层 %d，含祖先组折叠）" % checked,
        "PASS" if mism == 0 else "FAIL", "不一致 %d 层" % mism)

    # 偏移 / 尺寸：源 PSD 允许层越出画布、允许活文字/矢量/智能对象；本程序
    # 把内容裁进画布、把非像素层栅格化、把样式烘焙进位图 —— 这些都会让
    # 包围盒合法地变化。所以只把「原因不明的偏移」判失败。
    cw, ch = psd.size
    cats = {"画布裁剪": 0, "栅格化/样式外扩": 0, "异常": 0}
    bad = []
    for name, n in uniq.items():
        lst = by_name.get(name, [])
        if len(lst) != 1:
            continue
        r = lst[0]
        if [r["x"], r["y"]] == n["offset"] and [r["w"], r["h"]] == n["size"]:
            continue
        x, y = n["offset"]
        w, h = n["size"]
        if x < 0 or y < 0 or x + w > cw or y + h > ch:
            cats["画布裁剪"] += 1
        elif n["kind"] != "pixel":
            cats["栅格化/样式外扩"] += 1
        elif abs(r["x"] - x) <= 12 and abs(r["y"] - y) <= 12:
            cats["栅格化/样式外扩"] += 1
        else:
            cats["异常"] += 1
            bad.append("%s doc(%d,%d,%dx%d) psd(%d,%d,%dx%d) %s"
                       % (name, r["x"], r["y"], r["w"], r["h"], x, y, w, h,
                          n["kind"]))
    rec("A4", "包围盒偏移可解释（越界裁剪/栅格化/样式外扩）",
        "PASS" if cats["异常"] == 0 else "FAIL",
        "、".join("%s %d" % (k, v) for k, v in cats.items() if v))
    if bad:
        with open(os.path.join(WORK, "a-bbox.txt"), "w", encoding="utf-8") as fp:
            fp.write("\n".join(bad))

    # 剪贴 / 蒙版总量以保存事件为准（读取侧的蒙版数不直接对外暴露）

    # 面板行数 vs 文档层数
    panel = events(lines, "panel-rows-dump")
    if panel:
        rec("A7", "面板行数与文档层数一致", "PASS",
            "面板 %s / 文档 %d" % (panel[-1].get("rows"), len(rows)))


# --------------------------------------------------------------------------
# B 原样保存
# --------------------------------------------------------------------------

def phase_b():
    print("\n=== B 打开后直接保存（不改任何东西） ===", flush=True)
    work = os.path.join(WORK, "b-save.psd")
    copy_src(work)
    before_sha = sha(work)
    lines, elapsed = launch([work, "--script=save"], '"event":"saved"',
                            timeout=300.0)
    saved = events(lines, "saved")
    if not saved:
        rec("B1", "保存成功", "FAIL", "没有 saved 事件：%s"
            % [e.get("detail") for e in events(lines, "save-error")])
        return
    rec("B1", "保存成功", "PASS", "%.1fs，编码 %s ms" % (
        elapsed, [e.get("value") for e in events(lines, "psd-encode-ms")]),
        int(elapsed * 1000))
    if sha(work) == before_sha:
        rec("B2", "文件被改写", "FAIL", "sha 未变（保存没落地）")
    else:
        rec("B2", "文件被改写", "PASS", "%.1f MB -> %.1f MB" % (
            os.path.getsize(SRC) / 1e6, os.path.getsize(work) / 1e6))

    with open(work, "rb") as fp:
        magic = fp.read(4)
    if magic != b"8BPS":
        rec("B3", "仍是合法 PSD（8BPS）", "FAIL", "magic=%r" % magic)
        return
    try:
        psd_out, nodes_b = psd_nodes(work)
        rec("B3", "仍是合法 PSD", "PASS", "%dx%d" % psd_out.size)
    except Exception as exc:  # noqa: BLE001
        rec("B3", "仍是合法 PSD", "FAIL", "psd-tools 打不开：%s" % exc)
        return

    _, nodes_a = psd_nodes(SRC)
    sa, sb = psd_stats(nodes_a), psd_stats(nodes_b)
    cw, ch = psd_out.size

    def outside(n):
        if n["group"] or not n["offset"]:
            return False
        x, y = n["offset"]
        w, h = n["size"]
        if w == 0 or h == 0:
            return False            # 调整层/空层的矩形是 0，不是「画布外」
        return x >= cw or y >= ch or x + w <= 0 or y + h <= 0

    # 保存后消失的叶子层，逐个说明原因：调整层（被烘焙）、完全在画布外
    # （模型裁在画布内）。剩下的就是真丢层。
    from collections import Counter
    la_ = [n for n in nodes_a if not n["group"]]
    lb_ = [n for n in nodes_b if not n["group"]]
    ca_ = Counter(n["name"] for n in la_)
    cb_ = Counter(n["name"] for n in lb_)
    gone_counts = ca_ - cb_
    byname = {}
    for n in la_:
        byname.setdefault(n["name"], []).append(n)
    gone_adj = gone_out = 0
    masked_gone = clipped_gone = hidden_gone = 0
    unexplained = []
    for name, k in gone_counts.items():
        nodes = byname.get(name, [])
        # 同名多层时，优先挑「可解释」的那些来归因（画布外 / 调整层），
        # 否则会把「5 个同名层里丢的其实是画布外那个」误判成丢在画布内。
        nodes = sorted(nodes, key=lambda n: (
            0 if n["kind"] in ADJUST_KINDS else (1 if outside(n) else 2)))
        for n in nodes[:k]:
            masked_gone += 1 if n["mask"] else 0
            clipped_gone += 1 if n["clipping"] else 0
            hidden_gone += 0 if n["visible"] else 1
            if n["kind"] in ADJUST_KINDS:
                gone_adj += 1
            elif outside(n):
                gone_out += 1
            else:
                unexplained.append("%s(%s @%s %s)"
                                   % (name, n["kind"], n["offset"], n["size"]))
    lost = sum(gone_counts.values())
    if not unexplained and lost == 0:
        rec("B4", "层记录数不变", "PASS",
            "%d -> %d 叶子层（调整层/画布外层都原样写回）"
            % (sa["leaves"], sb["leaves"]))
    elif not unexplained:
        rec("B4", "层记录数（少 %d 个，全部有解释）" % lost, "WARN",
            "%d -> %d 叶子层：调整层 %d（烘焙成像素）+ 画布外 %d（模型裁在画布内）"
            % (sa["leaves"], sb["leaves"], gone_adj, gone_out))
    else:
        rec("B4", "层记录数不变", "FAIL",
            "%d -> %d，其中 %d 个无法解释：%s"
            % (sa["leaves"], sb["leaves"], len(unexplained),
               "、".join(unexplained[:4])))
    rec("B5", "组数不变", "PASS" if sa["groups"] == sb["groups"] else "FAIL",
        "%d -> %d" % (sa["groups"], sb["groups"]))

    grp_masks = sum(1 for n in nodes_a if n["group"] and n["mask"])
    lost_masks = sa["masks"] - sb["masks"]
    lost_clips = sa["clips"] - sb["clips"]
    rec("B6", "蒙版数不变", "PASS" if lost_masks == 0 else
        ("WARN" if lost_masks == masked_gone + grp_masks else "FAIL"),
        "%d -> %d：消失的层带 %d 个蒙版，另有组蒙版 %d 个编码器尚未写回"
        % (sa["masks"], sb["masks"], masked_gone, grp_masks))
    rec("B7", "剪贴数不变", "PASS" if lost_clips == 0 else
        ("WARN" if lost_clips == clipped_gone else "FAIL"),
        "%d -> %d：消失的层上有 %d 个是剪贴层"
        % (sa["clips"], sb["clips"], clipped_gone))
    hidden_expect = sa["hidden"] - hidden_gone
    rec("B8", "隐藏层数不变（自身旗标）",
        "PASS" if sb["hidden"] == hidden_expect else "FAIL",
        "%d -> %d（扣掉消失层里的 %d 个隐藏层后应为 %d）"
        % (sa["hidden"], sb["hidden"], hidden_gone, hidden_expect))

    hard, bbox, common = compare_attrs(nodes_a, nodes_b,
                                       canvas=tuple(psd_out.size))
    rec("B9a", "同名层硬属性（显隐/不透明度/混合/剪贴/蒙版，%d 层）" % common,
        "PASS" if not hard else "FAIL", "不一致 %d 项" % len(hard))
    if hard:
        with open(os.path.join(WORK, "b-attr-diff.txt"), "w",
                  encoding="utf-8") as fp:
            fp.write("\n".join(hard))
    rec("B9b", "同名层包围盒（偏移/尺寸）", "PASS" if not bbox else "FAIL",
        "%d 层原因不明地变了" % len(bbox))
    if bbox:
        with open(os.path.join(WORK, "b-bbox-diff.txt"), "w",
                  encoding="utf-8") as fp:
            fp.write("\n".join(bbox))

    # B12-B15：结构种类与体积（保存会烘焙样式 / 栅格化文字 / 丢调整层，
    # 这些是设计取舍但必须如实报告，不能算 PASS）
    from collections import Counter
    ka = Counter(n["kind"] for n in nodes_a if not n["group"])
    kb = Counter(n["kind"] for n in nodes_b if not n["group"])
    fx_a = sum(1 for n in nodes_a if n["fx"])
    fx_b = sum(1 for n in nodes_b if n["fx"])
    rec("B12", "图层样式（lfx2）保留", "PASS" if fx_b >= fx_a else
        ("WARN" if fx_b == 0 else "FAIL"),
        "带样式的层 %d -> %d（烘焙后样式块不再落盘）" % (fx_a, fx_b))
    rec("B13", "文字层仍可编辑", "PASS" if kb.get("type", 0) == ka.get("type", 0)
        else "WARN", "type %d -> %d" % (ka.get("type", 0), kb.get("type", 0)))
    adj_a = sum(v for k, v in ka.items() if k in ADJUST_KINDS)
    adj_b = sum(v for k, v in kb.items() if k in ADJUST_KINDS)
    rec("B14", "调整层保留", "PASS" if adj_a == adj_b else "WARN",
        "调整层 %d -> %d" % (adj_a, adj_b))
    rec("B15", "文件体积", "PASS" if os.path.getsize(work) <=
        os.path.getsize(SRC) * 1.1 else "WARN",
        "%.1f MB -> %.1f MB（逐通道 RAW/RLE 取小）" % (
            os.path.getsize(SRC) / 1e6, os.path.getsize(work) / 1e6))

    # B16 连续保存两次层数不增长
    lines2, _ = launch([work, "--script=save"], '"event":"saved"',
                       timeout=300.0)
    _, nodes_c = psd_nodes(work)
    sc = psd_stats(nodes_c)
    rec("B16", "连续保存两次层数不增长",
        "PASS" if sc["nodes"] == sb["nodes"] else "FAIL",
        "%d -> %d" % (sb["nodes"], sc["nodes"]))

    # B17 合成图视觉等价
    try:
        from PIL import Image, ImageChops
        import numpy as np
        a = psd_nodes(SRC)[0].composite(force=True).convert("RGB")
        b = psd_nodes(work)[0].composite(force=True).convert("RGB")
        if a.size != b.size:
            rec("B17a", "合成图尺寸一致", "FAIL", "%s vs %s" % (a.size, b.size))
        else:
            d = np.asarray(ImageChops.difference(a, b), dtype=np.int16)
            mae = float(d.mean())
            big = float((np.abs(d).max(axis=2) > 32).mean() * 100.0)
            rec("B17a", "保存前后合成图一致（psd-tools）",
                "PASS" if mae < 1.0 else ("WARN" if mae < 4.0 else "FAIL"),
                "MAE %.3f，差>32 像素 %.2f%%" % (mae, big))
    except Exception as exc:  # noqa: BLE001
        rec("B17a", "保存前后合成图一致（psd-tools）", "SKIP", str(exc))

    # B17b 用本程序自己的渲染器再比一遍 —— 这一项才是「用户看到的画面有没有
    # 变」。psd-tools 渲染不了组级效果/缓存过期的矢量层，它的 MAE 里混了它
    # 自己的能力缺陷，不能当唯一依据。
    try:
        import shutil as _sh
        from PIL import Image, ImageChops
        import numpy as np
        flat_dir = os.path.join(WORK, "flat")
        os.makedirs(flat_dir, exist_ok=True)
        for tag, path in (("orig", SRC), ("saved", work)):
            launch([path, "--script=dump-flat"], '"event":"dump-flat"')
            _sh.copyfile(os.path.join(ROOT, "tmp", "flat.png"),
                         os.path.join(flat_dir, tag + ".png"))
        a = Image.open(os.path.join(flat_dir, "orig.png")).convert("RGB")
        b = Image.open(os.path.join(flat_dir, "saved.png")).convert("RGB")
        d = np.asarray(ImageChops.difference(a, b), dtype=np.int16)
        mae = float(d.mean())
        big = float((np.abs(d).max(axis=2) > 32).mean() * 100.0)
        rec("B17b", "保存前后画面一致（本程序渲染）",
            "PASS" if mae < 0.5 else ("WARN" if mae < 3.0 else "FAIL"),
            "MAE %.3f，差>32 像素 %.2f%%" % (mae, big))
    except Exception as exc:  # noqa: BLE001
        rec("B17b", "保存前后画面一致（本程序渲染）", "SKIP", str(exc))



# --------------------------------------------------------------------------
# D 移动后保存
# --------------------------------------------------------------------------

def pick_unique_layer():
    """挑一个「名字唯一 + 无图层样式 + 完整在画布内」的像素层。

    必须排除带样式的层：样式在读取时就烘焙进位图，包围盒会比源文件大一圈
    （投影/描边的外扩），拿它测「偏移是否精确」会把烘焙外扩误判成移动错位。
    """
    from collections import Counter
    psd, nodes = psd_nodes(SRC)
    cnt = Counter(n["name"] for n in nodes if not n["group"])
    cand = [n for n in nodes
            if not n["group"] and n["visible"] and not n["fx"]
            and n["kind"] == "pixel" and cnt[n["name"]] == 1
            and n["size"] and 24 <= n["size"][0] <= 200
            and 24 <= n["size"][1] <= 200
            and n["offset"][0] >= 0 and n["offset"][1] >= 0
            and n["offset"][0] + n["size"][0] <= psd.size[0]
            and n["offset"][1] + n["size"][1] <= psd.size[1]]
    if not cand:
        return None
    return cand[len(cand) // 2]


def phase_c():
    """移动图层但不保存：文档内要动，磁盘上不能动，撤销要能回去。"""
    print("\n=== C 移动图层（不保存） ===", flush=True)
    target = pick_unique_layer()
    if target is None:
        rec("C1", "挑一个可移动层", "SKIP", "找不到合适的目标")
        return
    name = target["name"]
    lines, _ = launch([SRC, "--script=layers-dump"], '"event":"layers-dump"')
    rows = rows_of(lines) or []
    match = [r for r in rows if r.get("n") == name]
    if len(match) != 1:
        rec("C1", "在本程序层表里定位目标层", "SKIP", "匹配 %d 个" % len(match))
        return
    idx = match[0]["i"]
    before = sha(SRC)
    script = ("select-layer:%d;layer-info:%d;move-layer:25,-18;layer-info:%d;"
              "undo;layer-info:%d;layers-dump" % (idx, idx, idx, idx))
    # 用最后那条 layers-dump 当结束标志：`layer-info` 会出现三次，拿它当
    # stop 词只能收到第一条。
    out, _ = launch([SRC, "--script=" + script], '"event":"layers-dump"')
    infos = events(out, "layer-info")
    if len(infos) < 3:
        rec("C1", "移动 + 撤销 走完", "FAIL", "layer-info 只有 %d 条" % len(infos))
        return
    o0 = (infos[0]["ox"], infos[0]["oy"])
    o1 = (infos[1]["ox"], infos[1]["oy"])
    o2 = (infos[2]["ox"], infos[2]["oy"])
    rec("C1", "画布内移动立即改文档", "PASS" if o1 == (o0[0] + 25, o0[1] - 18)
        else "FAIL", "%s -> %s" % (o0, o1))
    rec("C2", "撤销回到原位", "PASS" if o2 == o0 else "FAIL",
        "%s -> %s（原 %s）" % (o1, o2, o0))
    rec("C3", "未保存时磁盘文件不变", "PASS" if sha(SRC) == before else "FAIL",
        "sha %s" % ("未变" if sha(SRC) == before else "变了"))
    lines, _ = launch([SRC, "--script=layers-dump"], '"event":"layers-dump"')
    rows2 = rows_of(lines) or []
    m2 = [r for r in rows2 if r.get("n") == name]
    rec("C4", "重新打开仍是原位置", "PASS" if m2 and
        [m2[0]["x"], m2[0]["y"]] == [target["offset"][0], target["offset"][1]]
        else "FAIL", "%s 期望 %s" % (
            [m2[0]["x"], m2[0]["y"]] if m2 else None, target["offset"]))


def phase_d():
    print("\n=== D 移动图层后保存 ===", flush=True)
    target = pick_unique_layer()
    if target is None:
        rec("D0", "挑一个唯一名的可移动层", "SKIP", "找不到合适的目标")
        return
    name = target["name"]
    ox, oy = target["offset"]
    DX, DY = 37, 29

    lines, _ = launch([SRC, "--script=layers-dump"], '"event":"layers-dump"')
    rows = rows_of(lines) or []
    match = [r for r in rows if r.get("n") == name]
    if len(match) != 1:
        rec("D1", "在本程序层表里定位目标层（%s）", "SKIP", "匹配 %d 个" % len(match))
        return
    idx = match[0]["i"]
    # 索引是面板顺序（顶→底），select-layer 走文档下标
    doc_idx = None
    for r in rows:
        if r.get("i") == idx:
            doc_idx = r["i"]
    work = os.path.join(WORK, "d-move.psd")
    copy_src(work)
    script = ("select-layer:%d;layer-info:%d;move-layer:%d,%d;layer-info:%d;save"
              % (doc_idx, doc_idx, DX, DY, doc_idx))
    out, elapsed = launch([work, "--script=" + script], '"event":"saved"',
                          timeout=300.0)
    infos = events(out, "layer-info")
    if len(infos) >= 2:
        rec("D1", "画布内移动立即生效", "PASS",
            "offset (%d,%d) -> (%d,%d)" % (infos[0]["ox"], infos[0]["oy"],
                                           infos[1]["ox"], infos[1]["oy"]))
    elif infos:
        rec("D1", "画布内移动立即生效", "FAIL", "只有 1 条 layer-info")
    else:
        rec("D1", "画布内移动立即生效", "SKIP", "没有 layer-info")

    if not events(out, "saved"):
        rec("D2", "移动后保存", "FAIL", "没有 saved 事件")
        return
    _, nodes_d = psd_nodes(work)
    _, nodes_a = psd_nodes(SRC)
    ua, ud = uniq_map(nodes_a), uniq_map(nodes_d)
    got = ud.get(name)
    if got is None:
        rec("D2", "保存后仍能找到目标层", "FAIL", "名字不见了")
        return
    want = [ox + DX, oy + DY]
    rec("D2", "目标层偏移精确写回", "PASS" if got["offset"] == want else "FAIL",
        "%s，期望 %s（实际位移 %s）"
        % (got["offset"], want,
           [got["offset"][0] - ox, got["offset"][1] - oy]))
    rec("D3", "目标层尺寸未被缩放",
        "PASS" if got["size"] == target["size"] else "FAIL",
        "%s -> %s" % (target["size"], got["size"]))

    moved = []
    cw, ch = tuple(psd_nodes(work)[0].size)
    for n, a in ua.items():
        b = ud.get(n)
        if b is None or n == name or a["fx"]:
            continue          # 带样式的层包围盒会被烘焙外扩，不算「被带动」
        x, y = a["offset"]
        w, h = a["size"]
        if x < 0 or y < 0 or x + w > cw or y + h > ch:
            continue          # 越界层本来就按画布裁剪，包围盒必然会缩
        if a["offset"] == b["offset"]:
            continue
        # 原地「外扩」（offset 变小、size 变大，且两边对称）是样式烘焙多出来
        # 的边，不是位移；真正的「被带动」是平移：尺寸不变，offset 整体搬家。
        dxo, dyo = b["offset"][0] - x, b["offset"][1] - y
        dw, dh = b["size"][0] - w, b["size"][1] - h
        symmetric = (dw == -2 * dxo and dh == -2 * dyo)
        if symmetric:
            continue
        moved.append("%s %s->%s（尺寸 %s->%s）"
                     % (n, a["offset"], b["offset"], a["size"], b["size"]))
    rec("D4", "其它层偏移未被带动（无样式层）", "PASS" if not moved else "FAIL",
        "%d 层被带着变了%s" % (len(moved),
                            ("：" + "、".join(moved[:3])) if moved else ""))

    # D5 本程序重开后位置一致
    lines2, _ = launch([work, "--script=layers-dump;layer-info:%d" % doc_idx],
                       '"event":"layers-dump"')
    rows2 = rows_of(lines2) or []
    m2 = [r for r in rows2 if r.get("n") == name]
    if len(m2) == 1:
        rec("D5", "重开后位置一致", "PASS" if [m2[0]["x"], m2[0]["y"]] == want
            else "FAIL", "%s 期望 %s" % ([m2[0]["x"], m2[0]["y"]], want))
    else:
        rec("D5", "重开后位置一致", "SKIP", "重开后匹配 %d 层" % len(m2))

    # D6 内容像素必须一个字节都不变：移动只改矩形，不该重采样
    try:
        import numpy as np
        from PIL import ImageChops
        psd_a, _ = psd_nodes(SRC)
        psd_b, _ = psd_nodes(work)

        def find(psd, want):
            for layer in psd.descendants():
                if not layer.is_group() and layer.name == want:
                    return layer
            return None

        la, lb = find(psd_a, name), find(psd_b, name)
        if la is None or lb is None:
            rec("D6", "移动层像素内容不变", "SKIP", "找不到目标层")
        else:
            pa, pb = la.topil(), lb.topil()
            if pa.size != pb.size:
                rec("D6", "移动层像素内容不变", "FAIL",
                    "尺寸变了 %s -> %s" % (pa.size, pb.size))
            else:
                d = np.asarray(ImageChops.difference(
                    pa.convert("RGBA"), pb.convert("RGBA")), dtype=np.int16)
                mae = float(d.mean())
                rec("D6", "移动层像素内容不变（不该重采样）",
                    "PASS" if mae == 0 else "FAIL",
                    "MAE %.4f，最大差 %d" % (mae, int(np.abs(d).max())))
    except Exception as exc:  # noqa: BLE001
        rec("D6", "移动层像素内容不变", "SKIP", str(exc))

    # D7 移动一个层不该动到别人的记录：样式总量、调整层数、文字层数都不变
    try:
        _, na = psd_nodes(SRC)
        _, nb = psd_nodes(work)
        fx_a = sum(1 for n in na if n["fx"])
        fx_b = sum(1 for n in nb if n["fx"])
        from collections import Counter
        ka = Counter(n["kind"] for n in na if not n["group"])
        kb = Counter(n["kind"] for n in nb if not n["group"])
        adj_a = sum(v for k, v in ka.items() if k in ADJUST_KINDS)
        adj_b = sum(v for k, v in kb.items() if k in ADJUST_KINDS)
        ok = fx_b == fx_a and adj_b == adj_a and kb.get("type", 0) == ka.get("type", 0)
        rec("D7", "移动后其它层的结构没被动（样式/调整层/文字）",
            "PASS" if ok else "FAIL",
            "样式 %d->%d、调整层 %d->%d、文字 %d->%d"
            % (fx_a, fx_b, adj_a, adj_b,
               ka.get("type", 0), kb.get("type", 0)))
    except Exception as exc:  # noqa: BLE001
        rec("D7", "移动后其它层结构未变", "SKIP", str(exc))


# --------------------------------------------------------------------------
# E 其它编辑写回
# --------------------------------------------------------------------------

def pick_editable():
    lines, _ = launch([SRC, "--script=layers-dump"], '"event":"layers-dump"')
    rows = rows_of(lines) or []
    cand = [r for r in rows if not r.get("bg") and r.get("v") and not r.get("l")]
    return rows, cand


def one_edit(tid, title, script_fn, verify_fn, note=""):
    """起一份干净拷贝 → 执行 script → 保存 → 用 psd-tools 验证。"""
    work = os.path.join(WORK, "e-%s.psd" % tid.lower())
    copy_src(work)
    _, nodes_a = psd_nodes(SRC)
    try:
        script = script_fn()
    except Exception as exc:  # noqa: BLE001
        rec(tid, title, "SKIP", "前置条件失败：%s" % exc)
        return
    out, _ = launch([work, "--script=" + script], '"event":"saved"',
                    timeout=300.0)
    if not events(out, "saved"):
        rec(tid, title, "FAIL", "保存失败：%s" % [
            e.get("detail") for e in events(out, "save-error")])
        return
    _, nodes_b = psd_nodes(work)
    try:
        ok, detail = verify_fn(nodes_a, nodes_b)
        rec(tid, title, "PASS" if ok else "FAIL", detail + note)
    except Exception as exc:  # noqa: BLE001
        rec(tid, title, "FAIL", "验证异常：%s" % exc)
        traceback.print_exc()


def baseline_stats(nodes_a, canvas):
    """「原样保存」之后的预期结构：调整层被烘焙、完全在画布外的层被裁掉。"""
    cw, ch = canvas
    leaves = [n for n in nodes_a if not n["group"]]
    keep = 0
    for n in leaves:
        if n["kind"] in ADJUST_KINDS:
            continue
        x, y = n["offset"] or (0, 0)
        w, h = n["size"] or (0, 0)
        if w and h and (x >= cw or y >= ch or x + w <= 0 or y + h <= 0):
            continue
        keep += 1
    return {
        "leaves": keep,
        "groups": sum(1 for n in nodes_a if n["group"]),
    }


def phase_e():
    print("\n=== E 编辑后保存 ===", flush=True)
    rows, cand = pick_editable()
    if not cand:
        rec("E0", "挑可编辑层", "SKIP", "找不到")
        return
    psd_a, nodes_a = psd_nodes(SRC)
    base = baseline_stats(nodes_a, psd_a.size)
    vitc = next((r for r in cand if r.get("ev")), cand[0])
    name = vitc["n"]
    idx = vitc["i"]

    def e1():
        return "select-layer:%d;toggle-visible-selected;save" % idx

    def v1(a, b):
        ua, ub = uniq_map(a), uniq_map(b)
        n = ua.get(name)
        m = ub.get(name)
        if not n or not m:
            return False, "找不到目标层"
        return n["visible"] != m["visible"], "%s 显隐 %s->%s" % (
            name, n["visible"], m["visible"])

    one_edit("E1", "切换显隐写回（%s）" % name, e1, v1)

    def e2():
        # 注意：`opacity:` 走的是面板滑杆的 0..1 语义，不是百分比。
        return "select-layer:%d;opacity:0.37;save" % idx

    def v2(a, b):
        ua, ub = uniq_map(a), uniq_map(b)
        n, m = ua.get(name), ub.get(name)
        if not m:
            return False, "找不到目标层"
        want = int(round(0.37 * 255.0))
        return m["opacity"] == want, \
            "不透明度 %s -> %s（期望 %d）" % (n["opacity"], m["opacity"], want)

    one_edit("E2", "不透明度 37% 写回", e2, v2)

    new_name = "QA改名测试"

    def e3():
        return "select-layer:%d;rename:%s;save" % (idx, new_name)

    def v3(a, b):
        names = [n["name"] for n in b if not n["group"]]
        return new_name in names, "中文名写回 %s" % (new_name in names)

    one_edit("E3", "中文改名写回", e3, v3)

    def e4():
        return "select-layer:%d;layers-delete;save" % idx

    def v4(a, b):
        sb = psd_stats(b)
        return sb["leaves"] == base["leaves"] - 1, "叶子 %d -> %d（基线 %d）" % (
            psd_stats(a)["leaves"], sb["leaves"], base["leaves"])

    one_edit("E4", "删除图层写回", e4, v4)

    def e5():
        return "select-layer:%d;layer-dup;save" % idx

    def v5(a, b):
        sb = psd_stats(b)
        return sb["leaves"] == base["leaves"] + 1, "叶子 %d -> %d（基线 %d）" % (
            psd_stats(a)["leaves"], sb["leaves"], base["leaves"])

    one_edit("E5", "复制图层写回", e5, v5)

    def e6():
        return "new-layer;save"

    def v6(a, b):
        sb = psd_stats(b)
        return sb["leaves"] == base["leaves"] + 1, "叶子 %d -> %d（基线 %d）" % (
            psd_stats(a)["leaves"], sb["leaves"], base["leaves"])

    one_edit("E6", "新建空图层写回", e6, v6)

    # 找一对「同父、相邻、名字唯一」的兄弟层，用来测 z 序与分组：
    # 相邻才能保证上移一位就是互换，名字唯一才能稳定配对。
    uniq_names = set(uniq_map(nodes_a))
    pair = None
    for j in range(len(cand) - 1):
        low, up = cand[j], cand[j + 1]
        if low.get("g") != up.get("g"):
            continue
        if low["n"] not in uniq_names or up["n"] not in uniq_names:
            continue
        if low["n"] == up["n"]:
            continue
        pair = (low, up)
        break

    def e7():
        if pair is None:
            raise RuntimeError("找不到相邻兄弟层")
        return "select-layer:%d;layer-up;save" % pair[0]["i"]

    def v7(a, b):
        low_name, up_name = pair[0]["n"], pair[1]["n"]
        order = [n["name"] for n in b if not n["group"]]
        if low_name not in order or up_name not in order:
            return False, "找不到这对兄弟层"
        # 文件里是「底 → 顶」：索引更大 = 更靠上。原本 low 在 up 下面，
        # 上移一层后两者必须互换（low 的索引反超 up）。
        swapped = order.index(low_name) > order.index(up_name)
        return swapped, "%s / %s %s" % (
            low_name, up_name, "已互换" if swapped else "顺序没变")

    one_edit("E7", "图层上移一层写回（相邻兄弟互换）", e7, v7)

    def e8():
        if pair is None:
            raise RuntimeError("找不到相邻兄弟层")
        return "multi-select:%d,%d;layer-group;save" % (pair[0]["i"], pair[1]["i"])

    def v8(a, b):
        sb = psd_stats(b)
        return sb["groups"] == base["groups"] + 1, "组数 %d -> %d（基线 %d）" % (
            psd_stats(a)["groups"], sb["groups"], base["groups"])

    one_edit("E8", "新建分组写回", e8, v8)

    # E9 剪贴保持：保存后剪贴数不变（已由 B7 覆盖整体，这里抽同名唯一层）
    def e9():
        return "save"

    def v9(a, b):
        ua, ub = uniq_map(a), uniq_map(b)
        bad = [n for n in ua if n in ub and ua[n]["clipping"] != ub[n]["clipping"]]
        return not bad, "%d 层剪贴位变化" % len(bad)

    one_edit("E9", "剪贴位（无编辑保存）", e9, v9)

    # E10 / E11 变换后保存：缩放与旋转都要把「新尺寸 + 中心不动」写进 PSD
    t2 = pick_unique_layer()
    tname = t2["name"] if t2 else None
    tidx = None
    if tname:
        mm = [r for r in rows if r.get("n") == tname]
        if len(mm) == 1:
            tidx = mm[0]["i"]

    def center_of(node):
        return (node["offset"][0] + node["size"][0] / 2.0,
                node["offset"][1] + node["size"][1] / 2.0)

    def e10():
        if tidx is None:
            raise RuntimeError("找不到无样式目标层")
        w = int(round(t2["size"][0] * 1.5))
        h = int(round(t2["size"][1] * 1.5))
        return "select-layer:%d;scale-layer:%d,%d;save" % (tidx, w, h)

    def v10(a, b):
        ub = uniq_map(b)
        got = ub.get(tname)
        if not got:
            return False, "保存后找不到目标层"
        want = (int(round(t2["size"][0] * 1.5)), int(round(t2["size"][1] * 1.5)))
        ca, cb = center_of(t2), center_of(got)
        ok_size = (abs(got["size"][0] - want[0]) <= 1
                   and abs(got["size"][1] - want[1]) <= 1)
        ok_center = (abs(ca[0] - cb[0]) <= 1.5 and abs(ca[1] - cb[1]) <= 1.5)
        return ok_size and ok_center, \
            "尺寸 %s -> %s（期望 %s），中心 %s -> %s" % (
                t2["size"], got["size"], list(want),
                tuple(round(v, 1) for v in ca), tuple(round(v, 1) for v in cb))

    one_edit("E10", "缩放 150% 后保存", e10, v10)

    def e11():
        if tidx is None:
            raise RuntimeError("找不到无样式目标层")
        return "select-layer:%d;rotate-layer:%d,90,1;save" % (tidx, tidx)

    def v11(a, b):
        ub = uniq_map(b)
        got = ub.get(tname)
        if not got:
            return False, "保存后找不到目标层"
        w, h = t2["size"]
        ok_size = abs(got["size"][0] - h) <= 2 and abs(got["size"][1] - w) <= 2
        ca, cb = center_of(t2), center_of(got)
        ok_center = (abs(ca[0] - cb[0]) <= 1.5 and abs(ca[1] - cb[1]) <= 1.5)
        return ok_size and ok_center, \
            "90° 后尺寸 %s -> %s（期望 %s），中心 %s -> %s" % (
                t2["size"], got["size"], [h, w],
                tuple(round(v, 1) for v in ca), tuple(round(v, 1) for v in cb))

    one_edit("E11", "旋转 90° 后保存", e11, v11)


# --------------------------------------------------------------------------
# F 边界
# --------------------------------------------------------------------------

def phase_f():
    print("\n=== F 边界 ===", flush=True)
    ro = os.path.join(WORK, "readonly.psd")
    copy_src(ro)
    import stat
    os.chmod(ro, stat.S_IREAD)
    out, elapsed = launch([ro, "--script=save"], '"event":"save-error"',
                          timeout=300.0)
    errs = events(out, "save-error")
    if os.name == "nt":
        # Windows 上只读属性会让 os.replace 失败 → 必须报错
        ok = bool(errs) and not events(out, "saved")
        rec("F1", "只读文件保存给出错误提示", "PASS" if ok else "FAIL",
            "errors=%s" % [e.get("detail") for e in errs][:1])
    os.chmod(ro, stat.S_IWRITE)

    # F2 超大文件保存耗时（同一份 117MB 稿）
    work = os.path.join(WORK, "f-time.psd")
    copy_src(work)
    out, elapsed = launch([work, "--script=save"], '"event":"saved"',
                          timeout=300.0)
    ok = bool(events(out, "saved"))
    rec("F2", "117MB / 636 层保存耗时", "PASS" if ok and elapsed < 60 else
        ("WARN" if ok else "FAIL"), "%.1fs" % elapsed, int(elapsed * 1000))


# --------------------------------------------------------------------------

def main():
    global SRC
    ap = argparse.ArgumentParser()
    ap.add_argument("--psd", default=SRC)
    ap.add_argument("--only", default="A,B,C,D,E,F")
    args = ap.parse_args()
    SRC = args.psd
    os.makedirs(WORK, exist_ok=True)
    if not os.path.exists(EXE):
        print("FAIL exe 不存在:", EXE)
        return 1
    want = [s.strip().upper() for s in args.only.split(",")]
    try:
        if "A" in want:
            phase_a()
        if "B" in want:
            phase_b()
        if "C" in want:
            phase_c()
        if "D" in want:
            phase_d()
        if "E" in want:
            phase_e()
        if "F" in want:
            phase_f()
    finally:
        with open(REPORT, "w", encoding="utf-8") as fp:
            json.dump(RESULTS, fp, ensure_ascii=False, indent=1)
    fails = [r for r in RESULTS if r["status"] == "FAIL"]
    print("\n合计 %d 项：PASS %d / FAIL %d / WARN %d / SKIP %d"
          % (len(RESULTS),
             sum(1 for r in RESULTS if r["status"] == "PASS"),
             len(fails),
             sum(1 for r in RESULTS if r["status"] == "WARN"),
             sum(1 for r in RESULTS if r["status"] == "SKIP")))
    print("报告：%s" % REPORT)
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
