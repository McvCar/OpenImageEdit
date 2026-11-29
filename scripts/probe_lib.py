"""C8 探针公共库：exe 路径解析 + 结构化事件读取。

历史上 49 个探针脚本各自硬编码 `target/debug/imageedit.exe`，D 盘 exe 受
os error 5 影响时无法跑；只有 9 个脚本支持 IMAGEEDIT_EXE 覆盖。本库把这两件
事收口，新探针只需 `from probe_lib import exe_path, read_events`。

- exe_path(): 优先环境变量 IMAGEEDIT_EXE，回退到仓库 target/debug/imageedit.exe。
- read_events(log_path): 逐行解析 {"phase","event",...} JSON 事件。
- run_script(exe, image, ops, timeout): 起一次 --script= 实例并收集事件。
"""
import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
QT_BIN = r"D:\Qt\6.8.3\msvc2022_64\bin"


def exe_path():
    """探针要启动的 exe：IMAGEEDIT_EXE 优先，回退仓库默认路径。"""
    return os.environ.get("IMAGEEDIT_EXE") or os.path.join(
        ROOT, "target", "debug", "imageedit.exe"
    )


def env_with_qt():
    """复制当前环境并把 Qt bin 前置（Git Bash 跑 exe 需要）。"""
    env = dict(os.environ)
    env["PATH"] = QT_BIN + os.pathsep + env.get("PATH", "")
    return env


def read_events(path):
    """读取 JSONL 事件日志；坏行跳过。"""
    out = []
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                out.append(json.loads(line))
            except json.JSONDecodeError:
                continue
    return out


def event_value(events, event, field):
    """取第一个匹配事件的字段值，找不到返回 None。"""
    for e in events:
        if e.get("event") == event and field in e:
            return e[field]
    return None


def run_script(image, ops, timeout=60, extra=()):
    """跑一次 --script= 实例，返回 (stdout, returncode)。"""
    cmd = [exe_path(), image, "--script=" + ops, "--auto-quit", *extra]
    try:
        p = subprocess.run(
            cmd, cwd=ROOT, env=env_with_qt(), capture_output=True, text=True,
            encoding="utf-8", errors="replace", timeout=timeout,
        )
        return p.stdout, p.returncode
    except subprocess.TimeoutExpired:
        return "", -1


def parse_event_lines(text):
    """从 stdout 文本里抽 JSON 事件。"""
    out = []
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            out.append(json.loads(line))
        except json.JSONDecodeError:
            continue
    return out
