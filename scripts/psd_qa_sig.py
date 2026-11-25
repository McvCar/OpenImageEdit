#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""PSD 结构签名 / 差异比对（第三方 psd-tools 实现，不用本项目任何 Rust 代码）。

用途：给「打开 → 保存」前后各做一份结构签名，逐项 diff，回答
「原样保存到底改了哪些数据」。

    dump : python scripts/psd_qa_sig.py dump <psd> <out.json>
    diff : python scripts/psd_qa_sig.py diff <a.json> <b.json> [--json]

签名包含每个节点的：层级、类型、名称、显隐、不透明度、混合模式、偏移/尺寸、
剪贴位、蒙版（bbox + 默认色）、组标记。
"""

import json
import sys

from psd_tools import PSDImage


def _rect(layer):
    try:
        l, t, r, b = layer.bbox
        return [int(l), int(t), int(r - l), int(b - t)]  # x, y, w, h
    except Exception:  # noqa: BLE001 - 组/空层没有 bbox
        return None


def _mask(layer):
    m = getattr(layer, "mask", None)
    if m is None:
        return None
    try:
        return {"bbox": [int(v) for v in m.bbox],
                "bg": int(m.background_color),
                "disabled": bool(getattr(m, "disabled", False))}
    except Exception:  # noqa: BLE001
        return {"bbox": None, "bg": None, "disabled": None}


def walk(layer, depth, path, out):
    rec = {
        "path": path,
        "depth": depth,
        "name": layer.name,
        "kind": str(layer.kind),
        "group": bool(layer.is_group()),
        "visible": bool(layer.visible),
        "opacity": int(layer.opacity),
        "blend": str(layer.blend_mode),
        "clipping": bool(getattr(layer, "clipping", False)),
        "rect": _rect(layer),
        "mask": _mask(layer),
        "nested": bool(getattr(layer, "is_group", lambda: False)() and
                       getattr(layer, "is_nested", lambda: False)()),
    }
    if not rec["group"]:
        rec["offset"] = [int(v) for v in layer.offset]
    out.append(rec)
    if layer.is_group():
        for child in layer:
            walk(child, depth + 1, path + "/" + child.name, out)


def dump(path):
    psd = PSDImage.open(path)
    out = []
    for layer in psd:  # 顶层，底 -> 顶
        walk(layer, 0, layer.name, out)
    return {
        "file": path,
        "size": list(psd.size),
        "depth": psd.depth,
        "mode": int(psd.color_mode),
        "count": len(out),
        "groups": sum(1 for r in out if r["group"]),
        "masks": sum(1 for r in out if r["mask"]),
        "clips": sum(1 for r in out if r["clipping"]),
        "hidden": sum(1 for r in out if not r["visible"]),
        "nodes": out,
    }


def key(rec):
    return (rec["depth"], rec["name"])


def diff(a, b, verbose=True):
    """按「深度 + 名称」对齐（改名会让整段错位 → 也照实报）。"""
    diffs = {"missing": [], "added": [], "changed": [], "meta": []}
    for f in ("size", "depth", "mode", "count", "groups", "masks", "clips", "hidden"):
        if a.get(f) != b.get(f):
            diffs["meta"].append("%s: %s -> %s" % (f, a.get(f), b.get(f)))

    ia = {i: r for i, r in enumerate(a["nodes"])}
    ib = {i: r for i, r in enumerate(b["nodes"])}
    n = max(len(ia), len(ib))
    for i in range(n):
        ra, rb = ia.get(i), ib.get(i)
        if ra is None:
            diffs["added"].append(_fmt(rb))
            continue
        if rb is None:
            diffs["missing"].append(_fmt(ra))
            continue
        for f in ("name", "kind", "visible", "opacity", "blend", "clipping",
                  "rect", "mask", "offset", "group"):
            if ra.get(f) != rb.get(f):
                diffs["changed"].append("%s [%s] %s: %r -> %r"
                                        % ("  " * ra["depth"] + ra["name"],
                                           ra["kind"], f, ra.get(f), rb.get(f)))
    if verbose:
        print("A: %s" % a["file"])
        print("B: %s" % b["file"])
        for m in diffs["meta"]:
            print("  META  " + m)
        for m in diffs["missing"][:40]:
            print("  GONE  " + m)
        for m in diffs["added"][:40]:
            print("  NEW   " + m)
        shown = 0
        for m in diffs["changed"]:
            if shown >= 80:
                print("  ... (%d more changed)" % (len(diffs["changed"]) - shown))
                break
            print("  DIFF  " + m)
            shown += 1
        print("总计：缺失 %d / 新增 %d / 字段变化 %d"
              % (len(diffs["missing"]), len(diffs["added"]), len(diffs["changed"])))
    return diffs


def _fmt(r):
    return "[%s] %s%s rect=%s clip=%s mask=%s" % (
        r["kind"], "  " * r["depth"], r["name"], r["rect"],
        r["clipping"], bool(r["mask"]))


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    cmd = sys.argv[1]
    if cmd == "dump":
        data = dump(sys.argv[2])
        with open(sys.argv[3], "w", encoding="utf-8") as fp:
            json.dump(data, fp, ensure_ascii=False, indent=1)
        print("nodes=%d groups=%d masks=%d clips=%d hidden=%d -> %s"
              % (data["count"], data["groups"], data["masks"],
                 data["clips"], data["hidden"], sys.argv[3]))
        return 0
    if cmd == "diff":
        a = json.load(open(sys.argv[2], encoding="utf-8"))
        b = json.load(open(sys.argv[3], encoding="utf-8"))
        as_json = "--json" in sys.argv
        if as_json:
            print(json.dumps(diff(a, b, verbose=False), ensure_ascii=False))
        else:
            diff(a, b)
        return 0
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
