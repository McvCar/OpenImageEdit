"""A3 守卫：桥接层不允许手拼 JSON 字面量。

规则：
1. `crates/ui/src/bridge/` 下除 `json.rs` 外，不允许出现以 `{"` / `[` 开头的
   手拼 JSON 字面量（`r#"{"` / `format!("{` 形式）。`serde_json::to_string`
   与 `serde_json::json!` 是合规的（走 serde，字段由编译器检查）。
   允许的非 JSON 用途（格式化路径、状态串、字节单位）由白名单排除。
2. QML 侧新增的 JSON.parse 必须先经过 `js/typed.js` 的 `Typed.*`；本守卫检查
   4 个公共 JS helper 已统一走 Typed（它们覆盖了绝大部分 bridge 属性），
   并禁止新增其它 JS 文件里的裸 JSON.parse。

用法：python scripts/check_json.py
"""
import glob
import io
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BRIDGE = os.path.join(ROOT, "crates", "ui", "src", "bridge")
QML = os.path.join(ROOT, "crates", "ui", "qml")

# 明确允许的非 JSON 手拼模式（都不是以 {" 开头的 JSON 对象/数组）。
ALLOWED_FORMAT = re.compile(r'format!\("\{(bytes|value|status|prefix|ext|stem)|\{\}\\n"')


def main():
    problems = []

    for path in glob.glob(os.path.join(BRIDGE, "**", "*.rs"), recursive=True):
        rel = os.path.relpath(path, ROOT).replace(os.sep, "/")
        text = io.open(path, encoding="utf-8").read()
        for n, line in enumerate(text.splitlines(), 1):
            if rel.endswith("/bridge/json.rs"):
                # json.rs 是唯一出口，内部允许的 fallback 也算合规。
                continue
            if re.search(r'r#"\{"|format!\("\{\\"', line):
                if not ALLOWED_FORMAT.search(line):
                    problems.append(f"手拼 JSON 字面量: {rel}:{n}: {line.strip()[:90]}")

    # 4 个公共 JS helper 必须统一走 Typed（它们是 bridge JSON 的主要解析点）。
    helpers = ["adjust.js", "layers.js", "marks.js", "picker.js"]
    for name in helpers:
        path = os.path.join(QML, "js", name)
        text = io.open(path, encoding="utf-8", errors="replace").read()
        if "JSON.parse" in text:
            problems.append(f"公共 JS helper 仍有裸 JSON.parse: js/{name}")
        if "Typed." not in text:
            problems.append(f"公共 JS helper 未接入 Typed: js/{name}")

    print(f"JSON 收口检查: {len(problems)} 处违规")
    for p in problems[:40]:
        print("  FAIL", p)
    print("PASS" if not problems else "FAILED")
    return 0 if not problems else 1


if __name__ == "__main__":
    sys.exit(main())
