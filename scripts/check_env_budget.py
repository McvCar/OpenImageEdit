"""C6 守卫：禁止新增未登记的 IMAGEEDIT_* 环境变量开关。

规则：
1. 扫描 crates/ 与 scripts/ 里出现的 `IMAGEEDIT_[A-Z0-9_]+`；
2. 每个名字必须在 `scripts/env_baseline.txt` 登记（一行一个，# 开头是注释）；
3. 已有名字只允许减少（清理旧开关），不允许出现新名字未登记。

新增开关必须先登记到 env_baseline.txt 并说明用途 / 分类，避免「散落读取、
无人知晓」继续扩散。用法：python scripts/check_env_budget.py
"""
import io
import os
import re

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "scripts", "env_baseline.txt")
SCAN = ("crates", "scripts")
PAT = re.compile(r"IMAGEEDIT_[A-Z0-9_]+")


def scan():
    found = set()
    for base in SCAN:
        for dp, dn, fs in os.walk(os.path.join(ROOT, base)):
            if "target" in dp.split(os.sep):
                continue
            for f in fs:
                if not f.endswith((".rs", ".py")):
                    continue
                p = os.path.join(dp, f)
                found.update(PAT.findall(
                    io.open(p, encoding="utf-8", errors="ignore").read()))
    return found


def main():
    cur = scan()
    if not os.path.exists(BASELINE):
        print("SKIP C6 基线不存在，先运行 --update")
        return 0
    known = set()
    for line in io.open(BASELINE, encoding="utf-8"):
        line = line.strip()
        if line and not line.startswith("#"):
            known.add(line)
    new = sorted(cur - known)
    gone = sorted(known - cur)
    if new:
        print("C6 ENV BUDGET: FAIL — 新增未登记开关:")
        for n in new:
            print("  " + n)
        return 1
    if gone:
        print("  改善: 已移除的开关（可从基线删除）:", ", ".join(gone))
    print(f"C6 ENV BUDGET: PASS ({len(cur)} 个开关全部已登记)")
    return 0


if __name__ == "__main__":
    import sys
    if "--update" in sys.argv:
        cur = scan()
        with io.open(BASELINE, "w", encoding="utf-8", newline="\n") as f:
            f.write("# C6 环境变量开关登记清单（新增必须先登记用途）\n")
            for n in sorted(cur):
                f.write(n + "\n")
        print(f"已写入基线：{len(cur)} 个开关")
    else:
        raise SystemExit(main())
