"""C8 守卫：探针脚本不允许裸写 exe 路径，必须支持 IMAGEEDIT_EXE 覆盖。

背景：49 个探针脚本各自硬编码 target/debug/imageedit.exe，D 盘 exe 受
os error 5 影响时全部跑不了；历史上逐个加覆盖漏了 40 个。本守卫按**文件级**
检测：含 `imageedit.exe` 且引用了 target 路径的脚本，必须同时出现
`IMAGEEDIT_EXE`（或 import probe_lib），否则 FAIL。

新探针请直接用 probe_lib.exe_path()，不要自己拼路径。

用法：python scripts/check_probe_exe.py
"""
import glob
import io
import os
import re

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def main():
    bad = []
    total = 0
    for f in glob.glob(os.path.join(ROOT, "scripts", "*.py")):
        name = os.path.basename(f)
        if name in ("probe_lib.py", "check_probe_exe.py"):
            continue
        text = io.open(f, encoding="utf-8", errors="ignore").read()
        # 只关心"构造 exe 路径"的脚本：必须有 target\debug 或
        # "target", "debug" 这样的真实路径片段；纯 docstring 提及 .exe 名字
        # （如 shot_window.py）不算。
        has_path = bool(re.search(r"target[\\/]+debug|target.{0,4}debug", text))
        if not has_path:
            continue
        total += 1
        if "IMAGEEDIT_EXE" not in text and "probe_lib" not in text:
            bad.append(name)
    if bad:
        print("C8 PROBE EXE BUDGET: FAIL — 以下脚本未支持 IMAGEEDIT_EXE 覆盖:")
        for n in bad:
            print("  " + n)
        return 1
    print(f"C8 PROBE EXE BUDGET: PASS ({total} 个脚本均支持 exe 路径覆盖)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
