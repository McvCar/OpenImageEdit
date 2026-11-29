"""真实 PSD 分组拖动回归：用户反馈的「倒计时/错误次数」组（id=72）。

用户 2026-11-23 反馈：拖这个 4 层分组时「倒计时666」文字变小、间隔变大；
100% 档也一样。之前的合成 fixture 圆测不出问题，所以直接从真实 PSD 起手：

  * 起新实例打开 0302-界面UI-1.psd
  * --script-after-paint=group-select:72;zoom:100
  * PrintWindow 连拍，用**绿色 666 数字**的 bbox 量宽度（缩放会改宽度）
  * 真鼠标 PostMessage 按下/移动/松手，量静止/拖动中/松手后

断言：拖动中的 666 宽高与静止一致（≤1px），且与松手后一致。
"""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TMP = os.path.join(os.environ.get("TEMP", "."), "probe_real_group_drag")
PSD = r"D:\_APP_CODE\_XhCompany\FontGame\Res\0302-界面UI-1.psd"
GROUP_ID = 72

sys.path.insert(0, os.path.join(ROOT, "scripts"))
import probe_drag_mouse as P  # noqa: E402

ok = True


def check(name: str, cond: bool, extra: str = "") -> None:
    global ok
    ok = ok and bool(cond)
    print(("PASS " if cond else "FAIL ") + name + (("  " + extra) if extra else ""))


def green_blobs(img: Image.Image) -> list[tuple[int, int, int, int]]:
    """画布上的绿色文字块（倒计时 666 / 错误次数 66），按 x 升序。"""
    a = np.asarray(img.convert("RGB")).astype(np.int16)
    r, g, b = a[:, :, 0], a[:, :, 1], a[:, :, 2]
    m = (g > 110) & (g - r > 35) & (g - b > 35)
    # 图层面板在右侧 264px，切掉；对勾/圆圈靠尺寸过滤（它们宽上百像素）。
    m[:, img.width - 290:] = False
    cols = m.sum(axis=0)
    nz = np.nonzero(cols)[0]
    if len(nz) == 0:
        return []
    d = np.diff(nz)
    cuts = np.nonzero(d > 1)[0]
    segs, s = [], nz[0]
    for c in cuts:
        segs.append((int(s), int(nz[c])))
        s = nz[c + 1]
    segs.append((int(s), int(nz[-1])))
    out = []
    for x0, x1 in segs:
        if not (10 <= x1 - x0 <= 160):
            continue
        rows = m[:, x0:x1 + 1].sum(axis=1)
        ys = np.nonzero(rows)[0]
        if not (8 <= len(ys) <= 90):
            continue
        out.append((x0, int(ys[0]), x1 - x0 + 1, int(ys[-1]) - int(ys[0]) + 1))
    return out


def run_case(pct: int, dx: int, dy: int) -> None:
    tag = "z%d_%d_%d" % (pct, dx, dy)
    tmp = os.path.join(TMP, tag)
    shutil.rmtree(tmp, ignore_errors=True)
    os.makedirs(tmp, exist_ok=True)

    env = dict(os.environ)
    env["TEMP"] = env["TMP"] = tmp
    env["PATH"] = r"D:\Qt\6.8.3\msvc2022_64\bin;" + env.get("PATH", "")
    log_path = os.path.join(tmp, "run.log")
    log = open(log_path, "w", encoding="utf-8")
    proc = subprocess.Popen(
        [os.environ.get("IMAGEEDIT_EXE") or os.path.join(ROOT, "target", "debug", "imageedit.exe"), PSD,
         "--script-after-paint=group-select:%d;zoom:%d" % (GROUP_ID, pct),
         "--script-delay=900"],
        stdout=log, stderr=subprocess.STDOUT, env=env, text=True, bufsize=1)

    still, during, after = [], [], []
    try:
        t0 = time.perf_counter()
        hwnd = None
        while time.perf_counter() - t0 < 20:
            hwnd = P.find_main_window(proc.pid)
            if hwnd:
                break
            time.sleep(0.02)
        if hwnd is None:
            check("[%d%%] 窗口出现" % pct, False)
            return
        # ★必须等 --script-after-paint 真的跑完（636 层要 4s）。之前只等 3s
        # 就在 fit=41% 档按下鼠标，然后 zoom:100 在拖动中被执行 —— 那测的是
        # 「拖动中改缩放」，不是用户场景。
        t0 = time.perf_counter()
        while time.perf_counter() - t0 < 20:
            try:
                if '"event":"script-done"' in open(log_path, encoding="utf-8",
                                                   errors="replace").read():
                    break
            except OSError:
                pass
            time.sleep(0.1)
        time.sleep(1.2)
        for j in range(8):
            img = P.grab(hwnd)
            bl = green_blobs(img) if img else []
            if bl:
                still.append(bl[0])
                if j == 4:
                    img.save(os.path.join(tmp, "still.png"))
            time.sleep(0.03)
        if not still:
            check("[%d%%] 静止段找到绿色 666" % pct, False)
            return
        ref = still[len(still) // 2]
        off = P.client_offset(hwnd)
        cx = ref[0] + ref[2] // 2 - off[0]
        cy = ref[1] + ref[3] // 2 - off[1]
        print("      ref bbox", ref, "press", (cx, cy), "drag", (dx, dy))

        P.post(hwnd, P.WM_MOUSEMOVE, cx, cy)
        time.sleep(0.06)
        P.post(hwnd, P.WM_LBUTTONDOWN, cx, cy, P.MK_LBUTTON)
        time.sleep(0.08)
        for i in range(1, 17):
            P.post(hwnd, P.WM_MOUSEMOVE, cx + dx * i / 16, cy + dy * i / 16,
                   P.MK_LBUTTON)
            time.sleep(0.035)
            img = P.grab(hwnd)
            bl = green_blobs(img) if img else []
            if bl:
                during.append(bl[0])
                if i == 12:
                    img.save(os.path.join(tmp, "during.png"))
        P.post(hwnd, P.WM_MOUSEMOVE, cx + dx, cy + dy, P.MK_LBUTTON)
        time.sleep(0.10)
        img = P.grab(hwnd)
        bl = green_blobs(img) if img else []
        if bl:
            during.append(bl[0])
        P.post(hwnd, P.WM_LBUTTONUP, cx + dx, cy + dy, 0)
        time.sleep(0.5)
        for j in range(6):
            img = P.grab(hwnd)
            bl = green_blobs(img) if img else []
            if bl:
                after.append(bl[0])
                if j == 3:
                    img.save(os.path.join(tmp, "after.png"))
            time.sleep(0.03)
    finally:
        proc.kill()
        proc.wait(timeout=10)
        log.close()

    text = open(log_path, encoding="utf-8", errors="replace").read()
    print("      log ->", log_path)
    for key in ('"event":"gpu-begin"', '"event":"gpu-begin-set"'):
        print("      %s : %d" % (key, text.count(key)))
    if not during:
        check("[%d%%] 拖动段找到绿色 666" % pct, False)
        return

    def med(rows, idx):
        return float(np.median([r[idx] for r in rows]))

    sw, sh = med(still, 2), med(still, 3)
    dw, dh = med(during, 2), med(during, 3)
    aw, ah = med(after, 2), med(after, 3)
    print("      666 静止 %.0fx%.0f  拖动 %.0fx%.0f  松手 %.0fx%.0f"
          % (sw, sh, dw, dh, aw, ah))
    print("      逐帧宽 %s" % ",".join(str(r[2]) for r in during))
    print("      逐帧高 %s" % ",".join(str(r[3]) for r in during))
    check("[%d%%] 拖动中 666 宽度不变" % pct, abs(dw - sw) <= 1.0,
          "%+.0fpx" % (dw - sw))
    check("[%d%%] 拖动中 666 高度不变" % pct, abs(dh - sh) <= 1.0,
          "%+.0fpx" % (dh - sh))
    check("[%d%%] 松手后回到静止尺寸" % pct,
          abs(aw - sw) <= 1.0 and abs(ah - sh) <= 1.0)


def main() -> int:
    shutil.rmtree(TMP, ignore_errors=True)
    os.makedirs(TMP, exist_ok=True)
    try:
        P.user32.SetThreadDpiAwarenessContext(ctypes_void_p())
    except Exception:
        pass
    for pct in (100, 25):
        for dx, dy in ((48, 0), (0, 40)):
            run_case(pct, dx, dy)
    print("RESULT", "PASS" if ok else "FAIL")
    return 0 if ok else 1


def ctypes_void_p():
    import ctypes
    return ctypes.c_void_p(-4)


if __name__ == "__main__":
    sys.exit(main())
