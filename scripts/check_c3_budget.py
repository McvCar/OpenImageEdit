"""C3 守卫：锁定 `use super::*` 与上帝文件规模，只允许减少。

背景（评估 P2-x）：4 个上帝文件（EditorContent.qml / session.rs / mod.rs /
core/lib.rs）与 41 处 `use super::*` 是历史积累的代码异味。完全拆到单文件
≤800 行、glob 导入清零是高风险大改（QML 拆分历史上多次触发 qml-load-failed，
bridge 的 glob 导入是 ops 子模块访问祖先私有助手的显式设计）。

本守卫把**当前状态登记为基线**：
- 每个 .rs 文件的 `use super::*` 数量只允许减少，不允许增加；
- file_budget_baseline.txt 已冻结超长文件行数（ci_gate 的 file_budget 项）。
这样任何新增的 glob 导入或超长文件增长都会被 CI 拦下，防止继续恶化；
减少（逐步拆分）则畅通无阻。

用法：python scripts/check_c3_budget.py
"""
import io
import os
import re

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "scripts", "c3_glob_baseline.txt")
SCAN_DIRS = ("crates",)


def scan_globs():
    found = {}
    for base in SCAN_DIRS:
        for dp, dn, fs in os.walk(os.path.join(ROOT, base)):
            if "target" in dp.split(os.sep):
                continue
            for f in fs:
                if not f.endswith(".rs"):
                    continue
                path = os.path.join(dp, f)
                rel = os.path.relpath(path, ROOT).replace(os.sep, "/")
                n = sum(
                    1 for line in io.open(path, encoding="utf-8", errors="ignore")
                    if re.match(r"\s*use\s+super::\*\s*;", line)
                )
                if n:
                    found[rel] = n
    return found


def main():
    if not os.path.exists(BASELINE):
        print("SKIP C3 基线不存在，先运行 --update")
        return 0
    baseline = {}
    for line in io.open(BASELINE, encoding="utf-8"):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        name, _, count = line.rpartition(" ")
        baseline[name] = int(count)

    current = scan_globs()
    problems = []
    for rel, n in sorted(current.items()):
        allowed = baseline.get(rel, 0)
        if n > allowed:
            problems.append(f"新增 use super::* {rel}({allowed}->{n})")
    for rel, n in sorted(baseline.items()):
        if rel not in current:
            print(f"  改善: {rel} glob 导入已清零 ({n}->0)")

    if problems:
        print("C3 GLOB BUDGET: FAIL")
        for p in problems:
            print("  " + p)
        return 1
    total = sum(current.values())
    print(f"C3 GLOB BUDGET: PASS (当前 {total} 处，基线 {sum(baseline.values())} 处，只减不增)")
    return 0


if __name__ == "__main__":
    import sys
    if "--update" in sys.argv:
        cur = scan_globs()
        with io.open(BASELINE, "w", encoding="utf-8", newline="\n") as f:
            f.write("# C3 glob 导入基线：每文件当前 use super::* 数量，只减不增\n")
            for rel, n in sorted(cur.items()):
                f.write(f"{rel} {n}\n")
        print(f"已写入基线：{len(cur)} 文件 / {sum(cur.values())} 处")
    else:
        raise SystemExit(main())
