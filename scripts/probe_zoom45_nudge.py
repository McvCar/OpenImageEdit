"""45% 缩放: 右/左方向键往返, 量图层内容 alpha bbox 的左右边缘.

用户视频精确现象: 45% 缩放下选中图层按右/左键循环, 「右边多一个像素,
左边完全不动」. 根因是覆盖框宽度 ceil(f+size*s) 随 f=frac(offset*s) 跳变,
而起点 floor(offset*s) 在相邻 offset 下恰好不变 -> 只有右边缘伸缩.

触发条件: size*s 必须是非整数 (否则 floor/ceil 同步跨边界, 测不出 bug).
本探针用 size=561: 561*0.45=252.45. offset=101 (f=0.45) -> 102 (f=0.90):
  floor(offset*s) = 45 -> 45  (左不动)
  旧右边缘 ceil((offset+561)*s): 298 -> 299 (右跳 1)  <-- 用户现象
  新公式 x0=45, w=ceil(561*s)=253 恒定 -> 右边缘 297 -> 297 (同步不动)

两次独立加载 A(offset=101) / B(offset=102), 量内容 bbox 左右边, 断言:
  左边位移 == 右边位移 (刚性平移, 不单边伸缩).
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
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_zoom45_nudge")

# 关键: size=561 -> 561*0.45=252.45 非整数, 才能暴露 floor 不动/ceil 跳.
SIZE = 561
OFF = 101


def make_fixture(path: str):
    import make_psd_fixture as mk
    mk.write_psd(path, 1200, 800,
                 [dict(name="rect", top=93, left=OFF, w=SIZE, h=400,
                       color=(220, 40, 40), blend=b"norm")])


def run(tag: str, script: str):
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
         "--script=" + script, "--no-restore-tool"],
        stdout=log, stderr=subprocess.STDOUT, env=env)
    try:
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 20:
            if glob.glob(os.path.join(d, "imageedit-preview-*.bmp")):
                break
            time.sleep(0.05)
        time.sleep(2.0)
    finally:
        proc.kill()
        try:
            proc.wait(timeout=10)
        except Exception:
            pass
        log.close()
    text = open(os.path.join(d, "run.log"), encoding="utf-8", errors="replace").read()
    frames = sorted(
        glob.glob(os.path.join(d, "imageedit-preview-*.bmp")),
        key=lambda p: int(os.path.basename(p).rsplit("-", 1)[1].split(".")[0]))
    return d, text, frames


def content_bbox(path):
    a = np.asarray(Image.open(path).convert("RGBA")).astype(int)
    al = a[:, :, 3]
    m = al > 128
    ys, xs = np.where(m)
    if len(xs) < 50:
        return None
    return (int(xs.min()), int(ys.min()), int(xs.max()), int(ys.max()))


def final_bbox(frames, text):
    # zoom:45 生效后的最后一帧 (45% 下内容宽约 ceil(561*0.45)=253,
    # 100% 首帧宽 561 -> 按宽度过滤掉首帧).
    for fp in reversed(frames):
        bb = content_bbox(fp)
        if bb and 240 <= (bb[2] - bb[0]) <= 270:
            return bb, fp
    # 兜底: 最后一帧
    if frames:
        return content_bbox(frames[-1]), frames[-1]
    return None, None


def main():
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    cases = [
        ("A", "select-layer:1;zoom:45"),                       # offset = 101
        ("B", "select-layer:1;zoom:45;nudge-gesture:1,0,1"),   # offset = 102
    ]
    results = {}
    for tag, script in cases:
        d, text, frames = run(tag, script)
        bb, fp = final_bbox(frames, text)
        done = [ln for ln in text.splitlines() if "script-done" in ln][-1:]
        print("---- %s ----" % tag)
        print("  script-done:", done or "NONE")
        print("  frames:", len(frames), "final:", os.path.basename(fp) if fp else "NONE")
        print("  content bbox:", bb)
        results[tag] = bb

    ba, bb_ = results.get("A"), results.get("B")
    print()
    print("A (offset=%d): bbox=%s" % (OFF, ba))
    print("B (offset=%d): bbox=%s" % (OFF + 1, bb_))
    if not ba or not bb_:
        print("RESULT: FAIL - 缺少内容帧")
        return
    d_left = bb_[0] - ba[0]      # 左边缘位移
    d_right = bb_[2] - ba[2]     # 右边缘位移
    w_a = ba[2] - ba[0] + 1
    w_b = bb_[2] - bb_[0] + 1
    print("左边缘位移=%d  右边缘位移=%d  宽度 %d->%d" % (d_left, d_right, w_a, w_b))
    if d_left == d_right and w_a == w_b:
        print("RESULT: PASS - 左右边缘同步平移, 宽度恒定 (无单边伸缩)")
    else:
        print("RESULT: FAIL - 单边伸缩仍存在 (左移%d/右移%d)" % (d_left, d_right))
    print("artifacts ->", TMP)


if __name__ == "__main__":
    main()
