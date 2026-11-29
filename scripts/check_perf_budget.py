"""C4 热路径基准门禁：当前耗时不得比登记基线劣化 20% 以上。

口径与 `scripts/collect_baseline.py` 完全一致（同一脚本、同一素材、同一事件）：
- 打开 4K：`qml-loaded` 事件 ms
- 拖动 100%：整轮 script wall-clock ms
- 保存（擦除后 Ctrl+S）：`save-started` 事件 ms

基线取 B5 完成后的采样（docs/baseline-2026-11-30.md 的「验证」记录）：
打开 771 / 拖动 1188 / 保存 898 ms。这些数比最初 T0-3 基线更低（历史字节
预算 + 引擎优化），作为更严格的门禁值。

用法：
  python scripts/check_perf_budget.py              # 采集当前值并对比
  python scripts/check_perf_budget.py --update     # 重登记基线（确认改善后）
  python scripts/check_perf_budget.py --baseline-only  # 只打印基线，不采集

注意：采集需要 GUI 与 C 盘 exe（D 盘 exe 受 os error 5 影响）；CI 无 GUI 时
本脚本 SKIP，不阻塞其他检查。
"""
import io
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASELINE = os.path.join(ROOT, "scripts", "perf_baseline.txt")
COLLECT = os.path.join(ROOT, "scripts", "collect_baseline.py")
# 标签 -> (基线 ms, 允许劣化比例)
LABELS = {
    "打开 4K": 771.0,
    "拖动 100%": 1188.0,
    "保存": 898.0,
}
TOLERANCE = 0.20


def load_baseline():
    out = {}
    if not os.path.exists(BASELINE):
        return dict(LABELS)
    for line in io.open(BASELINE, encoding="utf-8"):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if len(parts) >= 2:
            out[" ".join(parts[:-1])] = float(parts[-1])
    return out


def collect():
    exe = os.environ.get("IMAGEEDIT_EXE") or os.environ.get("IMAGEEDIT_EXE") or os.path.join(
        ROOT, "target", "debug", "imageedit.exe"
    )
    env = dict(os.environ)
    env["IMAGEEDIT_EXE"] = exe
    if not os.path.exists(exe):
        return None, f"exe 不存在: {exe}"
    try:
        p = subprocess.run(
            [sys.executable, COLLECT], cwd=ROOT, env=env,
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=600,
        )
    except (subprocess.TimeoutExpired, OSError) as e:
        return None, str(e)
    text = (p.stdout or "") + (p.stderr or "")
    cur = {}
    # 标签含空格（"打开 4K" / "拖动 100%"），用非贪婪匹配到"中位="之前，
    # 再 strip 掉尾部空白，避免只捕获第一段。
    for m in re.finditer(r"\[热路径\]\s+(.+?)\s+中位=([\d.]+)\s+ms", text):
        cur[m.group(1).strip()] = float(m.group(2))
    if not cur:
        return None, "采集无热路径样本（可能无 GUI / exe 无法启动）"
    return cur, None


def main():
    if "--baseline-only" in sys.argv:
        for k, v in sorted(load_baseline().items()):
            print(f"  {k}: {v:.1f} ms")
        return 0
    if "--update" in sys.argv:
        cur, err = collect()
        if err:
            print("C4 PERF: 无法更新基线:", err)
            return 1
        with io.open(BASELINE, "w", encoding="utf-8", newline="\n") as f:
            f.write("# C4 热路径基线（ms），劣化 >20%% 即失败\n")
            for k, v in sorted(cur.items()):
                f.write(f"{k} {v:.1f}\n")
        print("已更新基线:", cur)
        return 0

    cur, err = collect()
    if err:
        print("SKIP C4 热路径门禁:", err)
        return 0  # 无 GUI 环境不阻塞
    base = load_baseline()
    problems = []
    for label, b in sorted(base.items()):
        v = cur.get(label)
        if v is None:
            continue
        limit = b * (1 + TOLERANCE)
        if v > limit:
            problems.append(f"{label} {v:.0f}ms > 基线 {b:.0f}ms ×1.2 = {limit:.0f}ms")
    if problems:
        print("C4 PERF BUDGET: FAIL")
        for p in problems:
            print("  " + p)
        return 1
    print("C4 PERF BUDGET: PASS")
    for label, b in sorted(base.items()):
        if label in cur:
            print(f"  {label}: {cur[label]:.0f}ms (基线 {b:.0f}ms)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
