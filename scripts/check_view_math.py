#!/usr/bin/env python3
"""A1 guard: canvas/physical/view coordinate math has exactly one QML home.

Rust's `core::ViewTransform` is the single source of truth. QML needs a local
mirror only during the 120ms throttled window-drag / wheel-zoom prediction,
where Rust's viewport has not updated yet. That mirror lives in
`crates/ui/qml/js/geometry.js` (functions fitZoom / displaySize / snapRound /
coverBox). Every other QML file must call `Geometry.*` instead of inlining
the same canvas<->screen formulas.

What is forbidden outside geometry.js (the formulas that were centralised):
  * fit zoom:        Math.min(width * dpr / canvasW, ...)
  * display size:    Math.round(<canvas>*<zoom|scale> / dpr)
  * snap to device:  Math.round(v * dpr) / dpr
  * coverage box:    Math.floor(<x> * s) / Math.ceil(<w> * s) layer box

What is allowed elsewhere (different semantics, NOT view conversion):
  * `smooth: implicitWidth >= width * dpr`  (texture crispness test)
  * `lineWidth = 1 / dpr`                   (stroke width)
  * physical mouse offset -> logical (`offX / dpr`) in EditorContent
  * comments

Usage: python scripts/check_view_math.py   (exit 0 = clean, 1 = violations)
"""
import io
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
QML = os.path.join(ROOT, "crates", "ui", "qml")
GEOMETRY_JS = os.path.join(QML, "js", "geometry.js")

# Patterns that mean "someone reimplemented a view-conversion formula".
# Kept deliberately specific so legitimate dpr math (stroke width, crispness
# checks, mouse-coordinate conversion) is not flagged.
FORBIDDEN = [
    # fit zoom: min(viewport * dpr / canvas, ...)
    ("fit-zoom", re.compile(r"Math\.min\([^)]*\bdpr\b[^)]*/\s*[\w.]*(?:image_width|canvasW|imgW)", re.I)),
    # display size: round(canvas * zoom|scale / dpr)
    ("display-size", re.compile(r"Math\.(?:round|floor|ceil)\([^)]*(?:image_width|image_height|canvasW|canvasH|imgW|imgH)\b[^)]*/\s*dpr", re.I)),
    # device-pixel snap: round(v * dpr) / dpr
    ("snap-round", re.compile(r"Math\.round\([^)]*\*\s*dpr\s*\)\s*/\s*dpr", re.I)),
    # coverage box floor/ceil with a scale factor on layer coords
    ("cover-box", re.compile(r"Math\.(?:floor|ceil)\(\s*b\.(?:x|y|w|h)\s*\*\s*s\b", re.I)),
]


def strip_comments(line):
    # Remove // comments (QML/JS). Good enough: no multi-line view math here.
    i = line.find("//")
    return line if i < 0 else line[:i]


def main():
    if not os.path.exists(GEOMETRY_JS):
        print(f"FAIL geometry.js missing: {GEOMETRY_JS}")
        return 1
    geom = io.open(GEOMETRY_JS, encoding="utf-8").read()
    for name, _ in FORBIDDEN:
        # The canonical functions must exist in geometry.js.
        marker = {
            "fit-zoom": "function fitZoom",
            "display-size": "function displaySize",
            "snap-round": "function snapRound",
            "cover-box": "function coverBox",
        }[name]
        if marker not in geom:
            print(f"FAIL geometry.js missing canonical function: {marker}")
            return 1

    violations = []
    for base, _dirs, files in os.walk(QML):
        for fn in files:
            if not (fn.endswith(".qml") or fn.endswith(".js")):
                continue
            path = os.path.join(base, fn)
            if os.path.abspath(path) == os.path.abspath(GEOMETRY_JS):
                continue
            for lineno, raw in enumerate(io.open(path, encoding="utf-8", errors="replace"), 1):
                line = strip_comments(raw)
                for name, pat in FORBIDDEN:
                    if pat.search(line):
                        rel = os.path.relpath(path, ROOT).replace(os.sep, "/")
                        violations.append(f"{rel}:{lineno} [{name}] {line.strip()}")

    if violations:
        print("FAIL: QML view math must go through Geometry.* (js/geometry.js):")
        for v in violations:
            print("  " + v)
        return 1
    print("PASS: QML view math centralised in js/geometry.js (Rust: core::ViewTransform)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
