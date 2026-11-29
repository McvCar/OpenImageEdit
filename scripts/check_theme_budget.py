"""C7 守卫：QML 颜色字面量只允许减少，不允许新增；登记 Theme.qml 语义色。

背景：QML 里 776 处 #RRGGBB 字面量 / 209 个唯一色值散落，改主题要全局搜索
替换，且容易漏改导致深浅不一的控件。计划目标是建 Theme.qml 单例集中色值。

本守卫把当前状态登记为基线（每文件的颜色字面量数），只允许减少：
- 迁移一处颜色到 Theme.xxx → 该文件的字面量数下降，守卫放行；
- 新增一处硬编码色值 → FAIL，逼迫先登记语义色。

用法：
  python scripts/check_theme_budget.py [--update]
"""
import io
import os
import re

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
QML = os.path.join(ROOT, "crates", "ui", "qml")
BASELINE = os.path.join(ROOT, "scripts", "theme_baseline.txt")
PAT = re.compile(r"#[0-9a-fA-F]{6}\b")


def scan():
    found = {}
    for dp, dn, fs in os.walk(QML):
        for f in fs:
            if not f.endswith(".qml"):
                continue
            p = os.path.join(dp, f)
            rel = os.path.relpath(p, ROOT).replace(os.sep, "/")
            n = len(PAT.findall(io.open(p, encoding="utf-8", errors="ignore").read()))
            if n:
                found[rel] = n
    return found


def main():
    cur = scan()
    if not os.path.exists(BASELINE):
        print("SKIP C7 基线不存在，先运行 --update")
        return 0
    base = {}
    for line in io.open(BASELINE, encoding="utf-8"):
        line = line.strip()
        if line and not line.startswith("#"):
            name, sep, count = line.rpartition(" ")
            if sep:
                base[name] = int(count)
    problems = []
    for rel, n in sorted(cur.items()):
        allowed = base.get(rel, 0)
        if n > allowed:
            problems.append(f"新增颜色字面量 {rel}({allowed}->{n})")
    improved = [(rel, base[rel], n) for rel, n in cur.items()
                if rel in base and n < base[rel]]
    for rel, was, now in sorted(improved):
        print(f"  改善: {rel} {was}->{now}")
    if problems:
        print("C7 THEME BUDGET: FAIL")
        for p in problems:
            print("  " + p)
        return 1
    print(f"C7 THEME BUDGET: PASS ({sum(cur.values())} 处颜色字面量，只减不增)")
    return 0


if __name__ == "__main__":
    import sys
    if "--update" in sys.argv:
        cur = scan()
        with io.open(BASELINE, "w", encoding="utf-8", newline="\n") as f:
            f.write("# C7 颜色字面量基线：每 QML 文件当前 #RRGGBB 数量，只减不增\n")
            for rel, n in sorted(cur.items()):
                f.write(f"{rel} {n}\n")
        print(f"已写入基线：{len(cur)} 文件 / {sum(cur.values())} 处")
    else:
        raise SystemExit(main())
