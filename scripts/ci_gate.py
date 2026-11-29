"""本地与 CI 共用的静态检查入口（阶段 A4）。

跑法：
    python scripts/ci_gate.py                 # 全部检查
    python scripts/ci_gate.py --only fmt,bridge
    python scripts/ci_gate.py --skip clippy   # clippy 需要 Qt 环境

设计原则：每一项都能单独跑、单独失败；输出统一 PASS/FAIL，任何 FAIL 都
以非零码退出（CI 红 = 不能合并）。

clippy 需要先加载 Qt 环境（本机 `. .\\scripts\\env.ps1`），CI 里由
msvc-dev-cmd + install-qt-action 提供。
"""
import argparse
from collections import Counter
import glob
import io
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPTS = os.path.join(ROOT, "scripts")
BUDGET_FILE = os.path.join(SCRIPTS, "file_budget_baseline.txt")
CLIPPY_BASELINE = os.path.join(SCRIPTS, "clippy_baseline.json")
MAX_LINES = 800
BUILD_RS = os.path.join(ROOT, "crates", "ui", "build.rs")
QML_DIR = os.path.join(ROOT, "crates", "ui", "qml")

ALL = ("fmt", "clippy", "bridge", "view_math", "json", "qml_registry", "file_budget", "c3_glob", "perf", "env", "theme", "shortcuts", "probe_exe", "root_hygiene")


class Gate:
    def __init__(self):
        self.failed = []

    def report(self, name, ok, detail=""):
        tag = "PASS" if ok else "FAIL"
        print(f"[{tag}] {name}" + (f" - {detail}" if detail else ""))
        if not ok:
            self.failed.append(name)

    def skip(self, name, detail=""):
        print(f"[SKIP] {name}" + (f" - {detail}" if detail else ""))

    def run_cmd(self, name, cmd):
        try:
            p = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True,
                               encoding="utf-8", errors="replace")
        except FileNotFoundError as exc:
            self.report(name, False, f"command not found: {exc}")
            return
        out = (p.stdout or "") + (p.stderr or "")
        self.report(name, p.returncode == 0, "" if p.returncode == 0 else
                    out.strip()[-2000:])


def check_fmt(gate):
    gate.run_cmd("fmt", ["cargo", "fmt", "--all", "--", "--check"])


def _clippy_counts():
    """跑 clippy 并按 (文件, lint) 统计告警数量。

    不直接 -D warnings：仓库有 vendor/psd 外部 fork 与大量存量告警，一次性清零
    不现实也不该改 vendor。改用基线比对——新增告警即 FAIL，存量随重构消化。
    """
    try:
        p = subprocess.run(
            ["cargo", "clippy", "--workspace", "--all-targets", "--message-format=json"],
            cwd=ROOT, capture_output=True, text=True,
            encoding="utf-8", errors="replace")
    except FileNotFoundError:
        return None, "cargo not found"
    counts = Counter()
    for line in (p.stdout or "").splitlines():
        try:
            obj = json.loads(line)
        except (ValueError, TypeError):
            continue
        if obj.get("reason") != "compiler-message":
            continue
        msg = obj.get("message", {})
        if msg.get("level") not in ("warning", "error"):
            continue
        code = (msg.get("code") or {}).get("code") or msg.get("message", "")[:80]
        primary = next((s for s in msg.get("spans", []) if s.get("is_primary")), None)
        if primary is None:
            continue
        counts[f"{primary['file_name']}::{code}"] += 1
    return counts, None


def check_clippy(gate, update=False):
    counts, err = _clippy_counts()
    if err:
        gate.report("clippy", False, err)
        return
    if update:
        with io.open(CLIPPY_BASELINE, "w", encoding="utf-8") as fp:
            json.dump(dict(sorted(counts.items())), fp, ensure_ascii=False, indent=2)
        gate.report("clippy_baseline", True,
                    f"记录 {len(counts)} 项 / {sum(counts.values())} 条告警")
        return
    if not os.path.exists(CLIPPY_BASELINE):
        gate.skip("clippy", "基线缺失，跑 --update-clippy-baseline 后启用")
        return
    baseline = json.load(io.open(CLIPPY_BASELINE, encoding="utf-8"))
    if not baseline:
        gate.skip("clippy", "基线为空（上次采集时编译未完成），重新采集后启用")
        return
    added = {k: v - baseline.get(k, 0) for k, v in counts.items()
             if v > baseline.get(k, 0)}
    removed = {k: baseline[k] - counts.get(k, 0) for k in baseline
               if counts.get(k, 0) < baseline[k]}
    detail = ""
    if added:
        detail += "新增 " + ", ".join(f"{k}(+{v})" for k, v in sorted(added.items())[:10])
    if removed:
        detail += " | 已清零 " + ", ".join(f"{k}(-{v})" for k, v in sorted(removed.items())[:10])
        detail += "（可跑 --update-clippy-baseline 更新）"
    gate.report("clippy", not added, detail)


def check_bridge(gate):
    gate.run_cmd("bridge", [sys.executable,
                            os.path.join(SCRIPTS, "check_bridge_api.py")])


def check_view_math(gate):
    gate.run_cmd("view_math", [sys.executable,
                               os.path.join(SCRIPTS, "check_view_math.py")])


def check_json(gate):
    gate.run_cmd("json", [sys.executable,
                          os.path.join(SCRIPTS, "check_json.py")])


def check_c3_glob(gate):
    gate.run_cmd("c3_glob", [sys.executable,
                             os.path.join(SCRIPTS, "check_c3_budget.py")])


def check_perf(gate):
    gate.run_cmd("perf", [sys.executable,
                          os.path.join(SCRIPTS, "check_perf_budget.py")])

def check_env(gate):
    gate.run_cmd("env", [sys.executable,
                         os.path.join(SCRIPTS, "check_env_budget.py")])

def check_theme(gate):
    gate.run_cmd("theme", [sys.executable,
                           os.path.join(SCRIPTS, "check_theme_budget.py")])


def check_shortcuts(gate):
    gate.run_cmd("shortcuts", [sys.executable,
                               os.path.join(SCRIPTS, "check_shortcuts.py")])

def check_probe_exe(gate):
    gate.run_cmd("probe_exe", [sys.executable,
                               os.path.join(SCRIPTS, "check_probe_exe.py")])


def check_qml_registry(gate):
    """build.rs 的 .qml_file/.qml_files 必须覆盖磁盘上全部 QML。"""
    build = io.open(BUILD_RS, encoding="utf-8").read()
    registered = set(re.findall(r'"(qml/[^"]+\.qml)"', build))
    on_disk = set()
    for path in glob.glob(os.path.join(QML_DIR, "**", "*.qml"), recursive=True):
        rel = os.path.relpath(path, os.path.join(ROOT, "crates", "ui")).replace(os.sep, "/")
        on_disk.add(rel)
    missing = sorted(on_disk - registered)
    stale = sorted(registered - on_disk)
    ok = not missing and not stale
    detail = ""
    if missing:
        detail += "未注册: " + ", ".join(missing) + " "
    if stale:
        detail += "清单多余: " + ", ".join(stale)
    gate.report("qml_registry", ok, detail)


def _load_budget():
    budget = {}
    if os.path.exists(BUDGET_FILE):
        for line in io.open(BUDGET_FILE, encoding="utf-8"):
            parts = line.strip().rsplit(" ", 1)
            if len(parts) == 2 and parts[1].isdigit():
                budget[parts[0]] = int(parts[1])
    return budget


def check_file_budget(gate):
    """超过 800 行的文件必须在冻结清单里，且行数不得增加。"""
    budget = _load_budget()
    current = {}
    for base in ("crates", "vendor"):
        for dp, dn, fs in os.walk(os.path.join(ROOT, base)):
            if "target" in dp.split(os.sep):
                continue
            for f in fs:
                if not f.endswith((".rs", ".qml")):
                    continue
                path = os.path.join(dp, f)
                rel = os.path.relpath(path, ROOT).replace(os.sep, "/")
                n = sum(1 for _ in io.open(path, encoding="utf-8", errors="ignore"))
                if n > MAX_LINES:
                    current[rel] = n
    problems = []
    for rel, n in sorted(current.items()):
        if rel not in budget:
            problems.append(f"新增超标 {rel}({n})")
        elif n > budget[rel]:
            problems.append(f"行数增长 {rel}({budget[rel]}->{n})")
    gate.report("file_budget", not problems, "; ".join(problems[:20]))


def check_root_hygiene(gate):
    """仓库根目录不许出现未跟踪的探针/构建产物。"""
    try:
        p = subprocess.run(["git", "ls-files", "--others", "--exclude-standard"],
                           cwd=ROOT, capture_output=True, text=True,
                           encoding="utf-8", errors="replace")
    except FileNotFoundError:
        gate.report("root_hygiene", False, "git not found")
        return
    bad = []
    for line in (p.stdout or "").splitlines():
        if os.sep in line or "/" in line:
            continue
        if re.match(r"(probe_|build_).*\.(png|log|txt|json)$", line):
            bad.append(line)
    gate.report("root_hygiene", not bad, ", ".join(bad[:20]))


CHECKS = {
    "fmt": check_fmt,
    "clippy": check_clippy,
    "bridge": check_bridge,
    "view_math": check_view_math,
    "json": check_json,
    "c3_glob": check_c3_glob,
    "perf": check_perf,
    "env": check_env,
    "theme": check_theme,
    "shortcuts": check_shortcuts,
    "probe_exe": check_probe_exe,
    "qml_registry": check_qml_registry,
    "file_budget": check_file_budget,
    "root_hygiene": check_root_hygiene,
}


def main():
    ap = argparse.ArgumentParser(description="本地/CI 共用的静态检查入口")
    ap.add_argument("--only", help="逗号分隔，只跑指定检查")
    ap.add_argument("--skip", help="逗号分隔，跳过指定检查")
    ap.add_argument("--update-clippy-baseline", action="store_true",
                    help="把当前 clippy 告警写为新基线（确认无新增后使用）")
    args = ap.parse_args()
    if args.update_clippy_baseline:
        gate = Gate()
        check_clippy(gate, update=True)
        return 1 if gate.failed else 0
    selected = list(ALL)
    if args.only:
        selected = [x.strip() for x in args.only.split(",") if x.strip()]
    if args.skip:
        skip = {x.strip() for x in args.skip.split(",")}
        selected = [x for x in selected if x not in skip]
    unknown = set(selected) - set(CHECKS)
    if unknown:
        print("未知检查项: " + ", ".join(sorted(unknown)))
        return 2
    gate = Gate()
    for name in selected:
        CHECKS[name](gate)
    print(f"\n{len(selected)} checks, {len(gate.failed)} failed"
          + (": " + ", ".join(gate.failed) if gate.failed else ""))
    return 1 if gate.failed else 0


if __name__ == "__main__":
    sys.exit(main())
