"""20% 缩放：量「图层内容 alpha bbox」是否贴合「选中虚线框」(selLayerBox)。

用户报告：图层超出选区四边虚线 = 缩放来源。根因在 render 的 preview_dst
覆盖框(floor/ceil) vs 内容 round 落点不一致。本探针用确定性 --script= 导出
CPU preview bmp（内含渲染好的图层内容），量它的 alpha bbox；同时用 --probe-geom
读虚线框显示矩形 boxpx。两者若贴合到 <=1px，说明修复生效。

图层用纯红矩形，offset 带小数（20% 下 101*0.2=20.2 / 93*0.2=18.6）。
"""
from __future__ import annotations

import glob
import os
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_zoom20_box")


def make_fixture(path: str):
    import make_psd_fixture as mk
    # 1200x800 画布，纯红矩形 560x400 @ (left=101, top=93)。
    # 20% 下真实占位 x[20.2,132.2) y[18.6,98.6)。
    mk.write_psd(path, 1200, 800,
                 [dict(name="rect", top=93, left=101, w=560, h=400,
                       color=(220, 40, 40), blend=b"norm")])


def run(tag: str, script: str, keep: bool):
    d = os.path.join(TMP, tag)
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d, exist_ok=True)
    psd = os.path.join(d, "rect.psd")
    make_fixture(psd)
    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = d
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log = open(os.path.join(d, "run.log"), "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), psd,
         "--script=" + script, "--probe-geom", "--no-restore-tool"],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    try:
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 12:
            if glob.glob(os.path.join(d, "imageedit-preview-*.bmp")):
                break
            time.sleep(0.05)
        time.sleep(1.5)
    finally:
        proc.kill()
        try:
            proc.wait(timeout=10)
        except Exception:
            pass
        log.close()
    text = open(os.path.join(d, "run.log"), encoding="utf-8", errors="replace").read()
    return d, text


def newest_preview(d):
    fs = glob.glob(os.path.join(d, "imageedit-preview-*.bmp"))
    if not fs:
        return None
    return max(fs, key=lambda p: int(os.path.basename(p).rsplit("-", 1)[1].split(".")[0]))


def content_bbox(path):
    a = np.asarray(Image.open(path).convert("RGBA")).astype(int)
    r, g, b, al = a[:, :, 0], a[:, :, 1], a[:, :, 2], a[:, :, 3]
    # 用 alpha 通道量**内容覆盖框**（pad 克隆边缘像素也在内、alpha=255）：
    # 这正是虚线框应贴合的边界。全透明背景 alpha=0。
    m = al > 128
    ys, xs = np.where(m)
    if len(xs) < 50:
        return None
    return (int(xs.min()), int(ys.min()), int(xs.max()), int(ys.max()), len(xs))


def geom_box(geom):
    """GEOM 的 boxpx=x,y,w,h（覆盖框口径）→ (x0,y0,x1,y1)。"""
    if not geom or "boxpx=" not in geom:
        return None
    tok = geom.split("boxpx=")[1].split()[0]
    x, y, w, h = [int(v) for v in tok.split(",")]
    return (x, y, x + w - 1, y + h - 1)


def last_geom(text):
    lines = [ln for ln in text.splitlines() if "GEOM " in ln]
    return lines[-1].split("GEOM ", 1)[1].strip() if lines else None


def main():
    keep = "--keep" in sys.argv
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)

    cases = [
        ("still", "zoom:20;select-layer:1"),
        ("nudge", "zoom:20;select-layer:1;nudge-gesture:3,2,1"),
    ]
    for tag, script in cases:
        d, text = run(tag, script, keep)
        fp = newest_preview(d)
        bb = content_bbox(fp) if fp else None
        geom = last_geom(text)
        print("---- %s ----" % tag)
        print("  script-done:", [ln for ln in text.splitlines() if "script-done" in ln][-1:] or "NONE")
        print("  GEOM:", geom)
        print("  preview:", os.path.basename(fp) if fp else "NONE", Image.open(fp).size if fp else "")
        print("  内容 bbox:", bb)
        gb = geom_box(geom)
        print("  GEOM 框 bbox:", gb)
        if bb and gb:
            ok = (bb[0] == gb[0] and bb[1] == gb[1]
                  and bb[2] == gb[2] and bb[3] == gb[3])
            print("  框贴合内容:", "PASS" if ok else "FAIL",
                  " 差异(左,上,右,下)=(%d,%d,%d,%d)" %
                  (bb[0]-gb[0], bb[1]-gb[1], bb[2]-gb[2], bb[3]-gb[3]))
        if bb:
            print("  内容尺寸: %dx%d" % (bb[2]-bb[0]+1, bb[3]-bb[1]+1))
    print("artifacts ->", TMP)


if __name__ == "__main__":
    main()
