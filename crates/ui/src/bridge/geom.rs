// geom 相关项。所有项标 pub(in crate::bridge)，mod.rs 再导出。
use super::*;

/// Zoom-to-fit: the largest zoom that fits the (logical) viewport.
///
/// `zoom` is defined as *physical* pixels per image pixel (the convention
/// used by Photos and Photoshop for "actual size"): at zoom 1.0 one image
/// pixel occupies one physical pixel on screen, whatever the OS scaling. The
/// on-screen item is sized in logical pixels, so the physical viewport is
/// `viewport × dpr` and the fitting zoom is `viewport × dpr / canvas`, capped
/// at 1.0 (fit never zooms past 100%). At dpr = 1 this is exactly the old
/// `viewport / canvas`, so 100%-scaling displays are unchanged.
pub(in crate::bridge) fn fit_zoom(canvas: Size, viewport: Size, dpr: f64) -> f64 {
    let dpr = if dpr.is_finite() && dpr > 0.0 {
        dpr
    } else {
        1.0
    };
    if canvas.pixels() == 0 || viewport.pixels() == 0 {
        return 1.0;
    }
    let sx = (viewport.width as f64 * dpr) / canvas.width as f64;
    let sy = (viewport.height as f64 * dpr) / canvas.height as f64;
    sx.min(sy).min(1.0)
}

/// On-screen (logical) size of the image at a given zoom.
///
/// `zoom` is physical pixels per image pixel, and the QML `Image` item is
/// sized in logical pixels, so the logical size is `canvas × zoom / dpr`. At
/// zoom 1.0 (100%) the image is 1 image px = 1 physical px independent of OS
/// scaling — matching Photos/PS "actual size". Dividing by dpr (rather than
/// the old bare `canvas × zoom`) is what keeps 100% from being 25% larger than
/// Photos on a 125%-scaled display. At dpr = 1 this is unchanged.
pub(in crate::bridge) fn display_size(canvas: Size, zoom: f64, dpr: f64) -> Size {
    let dpr = if dpr.is_finite() && dpr > 0.0 {
        dpr
    } else {
        1.0
    };
    Size::new(
        ((canvas.width as f64 * zoom / dpr).round() as u64).clamp(1, MAX_DISPLAY_EDGE as u64)
            as u32,
        ((canvas.height as f64 * zoom / dpr).round() as u64).clamp(1, MAX_DISPLAY_EDGE as u64)
            as u32,
    )
}

/// Two display sizes that differ by at most 2px on each axis are treated as
/// "the preview already on screen": re-rendering for them costs a full preview
/// composite (hundreds of ms in debug) and changes nothing visible.
pub(in crate::bridge) fn size_close(a: Size, b: Size) -> bool {
    const TOL: u32 = 2;
    let dw = a.width.abs_diff(b.width);
    let dh = a.height.abs_diff(b.height);
    dw <= TOL && dh <= TOL
}

/// Preview bitmap size for a display size.
///
/// The bitmap is rendered in PHYSICAL pixels: the QML `Image` item is sized in
/// logical pixels (`display`) but the GPU draws it at `logical × devicePixelRatio`
/// physical pixels, so the source texture must match that to stay crisp. Since
/// `display` is already `canvas × zoom / dpr`, the physical size is `canvas ×
/// zoom` — independent of OS scaling. At dpr = 1 this is exactly the display
/// size (no behaviour change); at dpr > 1 the preview is upscaled accordingly
/// so a fit-mode image is no longer blurred by the GPU.
///
/// Two caps still apply, in order:
///  1. The document's own resolution — zooming past 100% cannot create detail,
///     so the composite never exceeds the canvas pixel count (every tick above
///     100% shares one target, letting the zoom-only render skip reuse a frame).
///  2. [`MAX_PREVIEW_EDGE`] (physical) bounds memory/composite cost for giant
///     canvases and high-DPI displays.
pub(in crate::bridge) fn preview_target(display: Size, canvas: Size, dpr: f64) -> Size {
    let dpr = if dpr.is_finite() && dpr > 0.0 {
        dpr
    } else {
        1.0
    };
    // Physical pixels the Image will be drawn at.
    let physical = Size::new(
        ((display.width as f64 * dpr).round() as u64).max(1) as u32,
        ((display.height as f64 * dpr).round() as u64).max(1) as u32,
    );
    // Cap at the document's native resolution (the real detail limit).
    let mut w = physical.width.min(canvas.width).max(1);
    let mut h = physical.height.min(canvas.height).max(1);
    // Cap at the physical memory limit for giant canvases / high DPI.
    let longest = w.max(h);
    if longest > MAX_PREVIEW_EDGE {
        let scale = MAX_PREVIEW_EDGE as f64 / longest as f64;
        w = ((w as f64 * scale).round() as u32).max(1);
        h = ((h as f64 * scale).round() as u32).max(1);
    }
    Size::new(w, h)
}

/// 单层 GPU 拖动/方向键帧里，活动层纹理相对起手位置的 QML 逻辑位移。
///
/// ★必须与 CPU 落定帧 `render::PreviewComposer::preview_dst` 的落点口径
///   **逐像素一致**，否则按键/拖动时图层动一下、260ms 后落定帧又弹回原位。
///
/// CPU 落定把活动层放在纹理像素 `floor(offset × sx)`（sx = target/canvas），
/// 纹理在起手 offset 烘好（那时活动层已在 `floor(start × sx)`）。两者之差是
/// 纹理像素位移；QML 把 target 纹理铺到 previewImage 逻辑宽，换算因子
/// `display/target = disp_scale/sx`。
///
/// 旧的 `round(dx × disp_scale × dpr) / dpr`（相对位移取整）与这里的
/// 「绝对位置 floor 差分」在分数缩放下不等价：69% 下 offset 96→97 时
/// floor(96×.69)=floor(97×.69)=66（落定位移 0），round(1×.69)=1（动 1px）。
pub(in crate::bridge) fn gpu_landing_shift(cur: i32, start: i32, sx: f64, disp_scale: f64) -> f64 {
    const EPS: f64 = 1e-6;
    let tex_shift = (cur as f64 * sx + EPS).floor() - (start as f64 * sx + EPS).floor();
    if sx > 0.0 {
        tex_shift * (disp_scale / sx)
    } else {
        0.0
    }
}

/// GPU 拖动三明治纹理的目标尺寸：按**画布分辨率**烘（与落定帧同一 target）。
///
/// ★退回 canvas cap 的理由：按 `display × dpr` 烘（c44f41e）在高倍缩放下
/// 内存爆炸 —— 400% 时三张纹理各 7704×4436 ≈ 131MB，合计 392MB，再加
/// Qt 解码副本上 GB；150% 起手上采样 static 底层要 277ms（用户看到的
/// 0.5s 延迟）。放大本来就不创造新细节，用 canvas 分辨率烘足够。
///
/// 白线由 `aa96240` 的 `upsample_alpha_hard` 在 CPU 端保证 alpha 硬切，
/// 不再依赖「物理像素烘 + QML 1:1」。QML 放大显示 canvas 纹理时用 nearest
/// 采样，硬切边不会被插成半透明（见 CanvasView.qml 的 gpu 三纹理 smooth）。
/// 落定帧本来就用 `preview_target`（canvas cap），两者 target 一致。
pub(in crate::bridge) fn gpu_texture_target(canvas: Size, display: Size, dpr: f64) -> Size {
    preview_target(display, canvas, dpr)
}

/// 把预览目标按长边钳到一个上限（拖动中的实时预览用），保持宽高比。
pub(in crate::bridge) fn capped(target: Size, cap: u32) -> Size {
    let longest = target.width.max(target.height);
    if cap == 0 || longest <= cap {
        return target;
    }
    let scale = cap as f64 / longest as f64;
    Size::new(
        ((target.width as f64 * scale).round() as u32).max(1),
        ((target.height as f64 * scale).round() as u32).max(1),
    )
}

/// Selection that replaces a just-deleted layer: prefer the neighbour above
/// (`ix-1`), clamped to the remaining list. Deleting layer 0 selects the new
/// layer 0 (usize underflow guard — this crashed debug builds via the cxx FFI
/// abort); no layers left = -1.
pub(in crate::bridge) fn selection_after_removal(ix: usize, new_count: usize) -> i32 {
    if new_count == 0 {
        return -1;
    }
    ix.saturating_sub(1).min(new_count - 1) as i32
}

#[cfg(test)]
mod preview_target_tests {
    use crate::bridge::*;

    #[test]
    fn below_100pct_uses_display_as_is() {
        let canvas = Size::new(1926, 1109);
        let display = Size::new(880, 507);
        assert_eq!(preview_target(display, canvas, 1.0), display);
    }

    #[test]
    fn above_100pct_caps_at_native_canvas() {
        // Zooming in cannot create detail: the composite never grows past the
        // document resolution, and every tick above 100% shares one target so
        // the zoom-only render skip can reuse the frame.
        let canvas = Size::new(1926, 1109);
        let display = Size::new(4196, 2416); // zoom 218%
        assert_eq!(preview_target(display, canvas, 1.0), canvas);
    }

    #[test]
    fn giant_canvas_still_respects_max_preview_edge() {
        // Longest physical edge 12000 > 8192 cap → scaled down to 8192.
        let canvas = Size::new(12000, 8000);
        let display = Size::new(15000, 10000); // zoom 125%
        let target = preview_target(display, canvas, 1.0);
        assert_eq!(target, Size::new(8192, 5461));
    }

    #[test]
    fn never_returns_zero() {
        let canvas = Size::new(1, 1);
        let display = Size::new(4000, 4000); // zoom 4000x
        assert_eq!(preview_target(display, canvas, 1.0), canvas);
    }

    #[test]
    fn high_dpi_renders_at_physical_pixels() {
        // At 150% scaling a 880-logical-px display occupies 1320 physical px;
        // the bitmap must match that or the GPU upscales (blurs) it.
        let canvas = Size::new(1926, 1109);
        let display = Size::new(880, 507);
        assert_eq!(preview_target(display, canvas, 1.5), Size::new(1320, 761));
    }

    #[test]
    fn high_dpi_still_capped_by_canvas() {
        // Zoomed past the document resolution at high DPI: still capped at the
        // native canvas, never grows past the real detail.
        let canvas = Size::new(1926, 1109);
        let display = Size::new(2000, 1158); // zoom 104%
        assert_eq!(preview_target(display, canvas, 2.0), canvas);
    }
}

#[cfg(test)]
mod gpu_texture_target_tests {
    use crate::bridge::*;

    #[test]
    fn upscale_caps_at_canvas() {
        // 放大档：纹理钉在画布分辨率，不按显示物理像素 —— 后者在高倍缩放
        // 下内存爆炸（400% 时三张纹理 392MB）且起手上采样 static 要 277ms。
        // 白线由 aa96240 的 alpha 硬切 + QML nearest 保证，不依赖大纹理。
        let canvas = Size::new(300, 240);
        let display = Size::new(1200, 960); // 400%
        assert_eq!(gpu_texture_target(canvas, display, 1.0), canvas);
    }

    #[test]
    fn downscale_matches_preview_target() {
        // 缩小时 display < canvas，两者一致，无额外上采样。
        let canvas = Size::new(300, 240);
        let display = Size::new(150, 120);
        assert_eq!(gpu_texture_target(canvas, display, 1.0), display);
    }

    #[test]
    fn high_dpi_still_capped_by_canvas() {
        // 高 DPI 但放大档仍不超画布分辨率。
        let canvas = Size::new(880, 507);
        let display = Size::new(1320, 761);
        assert_eq!(gpu_texture_target(canvas, display, 1.5), canvas);
    }

    #[test]
    fn giant_canvas_respects_max_edge() {
        let canvas = Size::new(12000, 8000);
        let display = Size::new(15000, 10000);
        let t = gpu_texture_target(canvas, display, 1.0);
        assert_eq!(t, Size::new(8192, 5461));
    }
}

#[cfg(test)]
mod gpu_landing_shift_tests {
    use crate::bridge::*;

    // 与 render::preview_dst 同样的落点口径：floor(offset × sx)。
    fn cpu_landing(offset: i32, sx: f64) -> f64 {
        ((offset as f64 * sx) + 1e-6).floor()
    }

    #[test]
    fn matches_cpu_landing_at_fractional_zoom() {
        // ★核心回归：69% 下每一对相邻 offset，GPU 帧位移必须等于 CPU
        //   落定帧的落点差。旧公式 round(dx×s)/dpr 在 offset=96→97 处给
        //   +1 而落定给 0，方向键按一下 GPU 动、松手弹回 —— 用户视频现象。
        let sx = 0.69f64;
        let disp = 0.69f64; // dpr=1，无 cap：sx = disp×dpr
        for start in 90..140 {
            for dx in [1i32, -1, 2, -2] {
                let cur = start + dx;
                // GPU 逻辑位移 = (纹理像素 floor 差) × disp/sx；此处 disp==sx，
                // 即等于纹理像素差 = CPU 落点差（逻辑==纹理像素，因 disp/sx=1）。
                let gpu = gpu_landing_shift(cur, start, sx, disp);
                let cpu = cpu_landing(cur, sx) - cpu_landing(start, sx);
                assert!(
                    (gpu - cpu).abs() < 1e-9,
                    "start={start} dx={dx}: gpu={gpu} cpu={cpu} 不一致 → 放手弹回"
                );
            }
        }
    }

    #[test]
    fn no_single_side_snap_at_45pct() {
        // 45% 复现视频：旧公式在 offset 横跳时「左边不动、右边多一像素」。
        // 新公式左右边缘同步：位移就是 CPU 落点差，不存在单边伸缩。
        let s = 0.45f64;
        for start in 100..160 {
            let right = gpu_landing_shift(start + 1, start, s, s);
            let left = gpu_landing_shift(start - 1, start, s, s);
            let cpu_r = cpu_landing(start + 1, s) - cpu_landing(start, s);
            let cpu_l = cpu_landing(start - 1, s) - cpu_landing(start, s);
            assert!((right - cpu_r).abs() < 1e-9 && (left - cpu_l).abs() < 1e-9);
        }
    }

    #[test]
    fn integer_scale_is_exact_identity() {
        // 1:1 与整数倍：floor 差分 = offset 差，disp/sx=1/dpr，行为不变。
        let sx = 1.0f64;
        for start in 0..50 {
            let shift = gpu_landing_shift(start + 3, start, sx, 1.0);
            assert!((shift - 3.0).abs() < 1e-9);
        }
    }

    #[test]
    fn high_dpi_scales_landing_to_logical() {
        // 150% 屏、69% 逻辑缩放：sx = 0.69×1.5，逻辑位移按 disp/sx 缩回。
        let dpr = 1.5f64;
        let disp = 0.69f64;
        let sx = disp * dpr;
        for start in 90..140 {
            let cur = start + 1;
            let gpu = gpu_landing_shift(cur, start, sx, disp);
            let tex_shift = cpu_landing(cur, sx) - cpu_landing(start, sx);
            assert!((gpu - tex_shift * (disp / sx)).abs() < 1e-9);
            // 落点整数纹理像素 × disp/sx —— 与 QML 铺贴换算一致。
        }
    }
}

#[cfg(test)]
mod fit_zoom_tests {
    use crate::bridge::*;

    #[test]
    fn dpr_one_matches_legacy_fit() {
        // Regression: at 100% OS scaling the fit zoom is exactly the old
        // viewport/canvas value — nothing about 100%-scaling displays changes.
        let canvas = Size::new(1926, 1109);
        let viewport = Size::new(880, 507);
        let z = fit_zoom(canvas, viewport, 1.0);
        assert!((z - (880f64 / 1926.0)).abs() < 1e-9);
    }

    #[test]
    fn fit_never_exceeds_100pct() {
        // A viewport larger than the canvas still caps at 1.0 (fit is
        // never a zoom-in), at any dpr.
        let canvas = Size::new(100, 100);
        let viewport = Size::new(4000, 4000);
        assert_eq!(fit_zoom(canvas, viewport, 1.25), 1.0);
    }

    #[test]
    fn fit_scales_with_dpr() {
        // At 125% the same window holds 1.25× more physical pixels, so the
        // fitting (physical-px-per-image-px) zoom is 1.25× the dpr-1 value.
        let canvas = Size::new(1926, 1109);
        let viewport = Size::new(880, 507);
        let z1 = fit_zoom(canvas, viewport, 1.0);
        let z125 = fit_zoom(canvas, viewport, 1.25);
        assert!((z125 - z1 * 1.25).abs() < 1e-9);
    }

    #[test]
    fn degenerate_canvas_falls_back_to_100pct() {
        assert_eq!(fit_zoom(Size::new(0, 100), Size::new(500, 500), 1.25), 1.0);
    }
}

#[cfg(test)]
mod display_size_tests {
    use crate::bridge::*;

    #[test]
    fn hundred_pct_is_one_physical_px_at_any_dpr() {
        // The core fix: at zoom 1.0 the image is 1 image px = 1 physical px,
        // so the *logical* size is canvas/dpr. On a 125%-scaled display a
        // 1000-px image shows at 800 logical px (×1.25 = 1000 physical) —
        // the same physical size as Photos, not 25% larger.
        let canvas = Size::new(1000, 800);
        assert_eq!(display_size(canvas, 1.0, 1.0), Size::new(1000, 800));
        assert_eq!(display_size(canvas, 1.0, 1.25), Size::new(800, 640));
        assert_eq!(display_size(canvas, 1.0, 1.5), Size::new(667, 533));
    }

    #[test]
    fn dpr_one_is_unchanged() {
        // Regression: 100%-scaling displays see the identical logical size as
        // before the fix (canvas × zoom).
        let canvas = Size::new(1926, 1109);
        assert_eq!(display_size(canvas, 0.5, 1.0), Size::new(963, 555));
    }

    #[test]
    fn clamps_to_one_min_pixel() {
        // A sub-pixel display size never rounds to zero.
        assert_eq!(display_size(Size::new(1, 1), 0.01, 16.0), Size::new(1, 1));
    }
}

#[cfg(test)]
mod selection_after_removal_tests {
    use crate::bridge::selection_after_removal;

    #[test]
    fn deleting_layer_zero_selects_new_first_layer() {
        // Regression: `ix - 1` underflowed usize for ix == 0 and aborted the
        // process through the cxx FFI boundary (0xc0000409).
        assert_eq!(selection_after_removal(0, 2), 0);
        assert_eq!(selection_after_removal(0, 1), 0);
    }

    #[test]
    fn mid_and_last_layer_removal() {
        assert_eq!(selection_after_removal(3, 4), 2);
        assert_eq!(selection_after_removal(2, 2), 1); // deleted the last of 3
    }

    #[test]
    fn no_layers_left() {
        assert_eq!(selection_after_removal(0, 0), -1);
        assert_eq!(selection_after_removal(5, 0), -1);
    }

    #[test]
    fn file_url_round_trips_fragment_and_special_chars() {
        use crate::bridge::file_url;
        use std::path::Path;
        // The regression: a `#` in a directory/file name must not terminate
        // the URL path (QML url treats `#` as the fragment separator).
        assert_eq!(
            file_url(Path::new(r"D:\Users\Downloads\按键#236652\a#b.png")),
            "file:///D:/Users/Downloads/%E6%8C%89%E9%94%AE%23236652/a%23b.png"
        );
        // Percent signs in names must not look like pre-existing escapes.
        assert_eq!(
            file_url(Path::new("D:/art/100%.png")),
            "file:///D:/art/100%25.png"
        );
        // Spaces come back through QUrl::toLocalFile as literal spaces.
        assert_eq!(
            file_url(Path::new("D:/my art/ui 1.png")),
            "file:///D:/my%20art/ui%201.png"
        );
        // Plain ASCII stays readable.
        assert_eq!(
            file_url(Path::new("D:/art/ui.png")),
            "file:///D:/art/ui.png"
        );
    }
}
