"""C7 守卫：检测 Shortcut 冲突，允许带 enabled 条件的互斥快捷键。

规则：
- 跨文件重复一律允许（60 个 Shortcut 分布多个面板，靠 enabled 互斥）；
- 同一文件内重复 sequence：只有当至少一处**没有** `enabled:` 条件时才 FAIL
  （两个无条件 Shortcut 抢同一个键，后一个永远不触发，历史上多次导致工具键
  "莫名失效"）；若每处都有 enabled 条件，视为合法互斥（如 Left/Right 分别用于
  导航与图层微移，靠 canNavigate() / selected_layer 区分）。

用法：python scripts/check_shortcuts.py
"""
import collections
import io
import os
import re

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
QML = os.path.join(ROOT, "crates", "ui", "qml")
PAT = re.compile(r'sequence:\s*"([^"]+)"')


def main():
    problems = []
    total = 0
    for dp, dn, fs in os.walk(QML):
        for f in fs:
            if not f.endswith(".qml"):
                continue
            p = os.path.join(dp, f)
            rel = os.path.relpath(p, ROOT).replace(os.sep, "/")
            text = io.open(p, encoding="utf-8", errors="ignore").read()
            seqs = PAT.findall(text)
            total += len(seqs)
            dup = {k: v for k, v in collections.Counter(seqs).items() if v > 1}
            if dup:
                # 只报告"至少一处没有 enabled 条件"的重复；都有 enabled
                # 说明是合法互斥（项目里 Right/Left 导航 vs 微移就是这种）。
                for key in dup:
                    lines = [
                        line for line in text.splitlines()
                        if f'sequence: "{key}"' in line
                    ]
                    if not all("enabled:" in line for line in lines):
                        problems.append(f"{rel}: {key} 重复且存在无 enabled 的 Shortcut")
    if problems:
        print("C7 SHORTCUT BUDGET: FAIL — 同文件内重复 sequence:")
        for p in problems:
            print("  " + p)
        return 1
    print(f"C7 SHORTCUT BUDGET: PASS ({total} 个 Shortcut sequence，无同文件冲突)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
