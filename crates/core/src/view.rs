// crates/core/src/view.rs
//
// The single source of truth for canvas <-> physical <-> logical coordinate
// math. Extracted in the A1 refactor from the copies that used to live in
// `bridge/geom.rs` and in several QML files. Every formula here is copied
// verbatim from the originals — rounding behaviour is load-bearing (there is
// a long history of 1px / half-pixel regressions), so this module only
// centralises the math, it does not change it.
//
// Coordinate systems (see bridge/geom.rs docs for the full reasoning):
//   * canvas pixel  — a pixel in the document.
//   * physical pixel— a pixel on screen (zoom is PHYSICAL px per canvas px,
//     so 100% = 1 canvas px = 1 physical px regardless of OS scaling).
//   * logical pixel — a QML item unit; logical = physical / dpr.
//
// The QML side cannot drop all coordinate math: while a window edge is being
// dragged, Rust's viewport update is throttled (120ms), so QML must predict
// the fitted display size locally. Those predictions live in one place only
// (`js/geometry.js`) and mirror the formulas here; `check_view_math.py`
// guards that no other QML file reimplements them.

use crate::{Rect, Size};

/// Sanitise a device-pixel-ratio: anything non-finite or <= 0 means 1.0.
pub fn valid_dpr(dpr: f64) -> f64 {
    if dpr.is_finite() && dpr > 0.0 {
        dpr
    } else {
        1.0
    }
}

/// A snapshot of the view needed for coordinate conversion. All math that
/// turns a canvas rectangle into a screen rectangle (and back) is a method
/// on this type so there is one implementation and one rounding convention.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewTransform {
    pub canvas: Size,
    /// Zoom in PHYSICAL pixels per canvas pixel (100% = 1.0).
    pub zoom: f64,
    /// Screen devicePixelRatio (125% scaling = 1.25).
    pub dpr: f64,
    /// Pan offset in canvas pixels (unused by the pure conversions below;
    /// carried so callers have one record of the full view state).
    pub pan_x: f64,
    pub pan_y: f64,
}

/// Soft caps kept here so both the Rust math and the guard script agree on
/// the numbers. These used to be private constants in `bridge/mod.rs`.
pub const MAX_DISPLAY_EDGE: u32 = 32767;
pub const MAX_PREVIEW_EDGE: u32 = 8192;

impl ViewTransform {
    pub fn new(canvas: Size, zoom: f64, dpr: f64) -> Self {
        Self {
            canvas,
            zoom,
            dpr: valid_dpr(dpr),
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }

    pub fn with_pan(canvas: Size, zoom: f64, dpr: f64, pan_x: f64, pan_y: f64) -> Self {
        Self {
            canvas,
            zoom,
            dpr: valid_dpr(dpr),
            pan_x,
            pan_y,
        }
    }

    /// Physical pixels occupied by one canvas pixel. `zoom` is already in
    /// physical px per canvas px, so this is just the zoom with a sanity cap.
    pub fn scale_physical(self) -> f64 {
        if self.zoom.is_finite() && self.zoom > 0.0 {
            self.zoom
        } else {
            1.0
        }
    }

    /// QML logical pixels per canvas pixel: physical/dpr.
    pub fn scale_logical(self) -> f64 {
        self.scale_physical() / self.dpr
    }

    /// Canvas pixel coordinate -> physical pixel coordinate.
    pub fn canvas_to_physical(self, v: f64) -> f64 {
        v * self.scale_physical()
    }

    /// Physical pixel coordinate -> canvas pixel coordinate.
    pub fn physical_to_canvas(self, v: f64) -> f64 {
        let s = self.scale_physical();
        if s > 0.0 {
            v / s
        } else {
            v
        }
    }

    /// Canvas pixel coordinate -> QML logical item unit.
    pub fn canvas_to_logical(self, v: f64) -> f64 {
        v * self.scale_logical()
    }

    /// QML logical item unit -> canvas pixel coordinate.
    pub fn logical_to_canvas(self, v: f64) -> f64 {
        let s = self.scale_logical();
        if s > 0.0 {
            v / s
        } else {
            v
        }
    }

    /// Largest zoom that fits the viewport (given in LOGICAL pixels), capped
    /// at 1.0. Verbatim from `bridge/geom.rs::fit_zoom`.
    pub fn fit_zoom(canvas: Size, viewport: Size, dpr: f64) -> f64 {
        let dpr = valid_dpr(dpr);
        if canvas.pixels() == 0 || viewport.pixels() == 0 {
            return 1.0;
        }
        let sx = (viewport.width as f64 * dpr) / canvas.width as f64;
        let sy = (viewport.height as f64 * dpr) / canvas.height as f64;
        sx.min(sy).min(1.0)
    }

    /// On-screen (logical) size of the image. Verbatim from
    /// `bridge/geom.rs::display_size`.
    pub fn display_size(self) -> Size {
        let w = self.scale_physical() / self.dpr;
        Size::new(
            ((self.canvas.width as f64 * w).round() as u64).clamp(1, MAX_DISPLAY_EDGE as u64)
                as u32,
            ((self.canvas.height as f64 * w).round() as u64).clamp(1, MAX_DISPLAY_EDGE as u64)
                as u32,
        )
    }

    /// Preview bitmap size in PHYSICAL pixels. Verbatim from
    /// `bridge/geom.rs::preview_target` (which took a logical `display`);
    /// here the display is derived from this transform, so callers that
    /// already have an explicit display size can use `preview_target_for`.
    pub fn preview_target(self) -> Size {
        Self::preview_target_for(self.display_size(), self.canvas, self.dpr)
    }

    /// `preview_target` with an explicit logical display size (used while a
    /// gesture is live and the caller already computed a prediction).
    pub fn preview_target_for(display: Size, canvas: Size, dpr: f64) -> Size {
        let dpr = valid_dpr(dpr);
        let physical = Size::new(
            ((display.width as f64 * dpr).round() as u64).max(1) as u32,
            ((display.height as f64 * dpr).round() as u64).max(1) as u32,
        );
        let mut w = physical.width.min(canvas.width).max(1);
        let mut h = physical.height.min(canvas.height).max(1);
        let longest = w.max(h);
        if longest > MAX_PREVIEW_EDGE {
            let scale = MAX_PREVIEW_EDGE as f64 / longest as f64;
            w = ((w as f64 * scale).round() as u32).max(1);
            h = ((h as f64 * scale).round() as u32).max(1);
        }
        Size::new(w, h)
    }

    /// Coverage rectangle of a layer in preview space: start floor, end
    /// ceil, with a CONSTANT width that depends only on size x scale (never
    /// on the fractional part of offset). Verbatim from
    /// `render::layers::preview_dst` — the constant width is a load-bearing
    /// fix ("right edge grows 1px, left edge never moves"), do not change.
    pub fn coverage_rect(offset: (i32, i32), size: (u32, u32), sx: f64, sy: f64) -> Rect {
        const EPS: f64 = 1e-6;
        let x0 = (offset.0 as f64 * sx + EPS).floor() as i32;
        let y0 = (offset.1 as f64 * sy + EPS).floor() as i32;
        let w = ((size.0 as f64 * sx).ceil() as i32).max(1) as u32;
        let h = ((size.1 as f64 * sy).ceil() as i32).max(1) as u32;
        Rect::new(x0, y0, w, h)
    }

    /// Round a logical value to the nearest device-pixel boundary:
    /// `round(v * dpr) / dpr`. Verbatim from `SelectionViz.qml::snapDev`.
    pub fn snap_round(self, v: f64) -> f64 {
        (v * self.dpr).round() / self.dpr
    }

    /// Static form of `snap_round` for callers that only have a dpr.
    pub fn snap_round_with_dpr(v: f64, dpr: f64) -> f64 {
        (v * valid_dpr(dpr)).round() / valid_dpr(dpr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_zoom_matches_legacy_at_dpr_one() {
        let canvas = Size::new(1926, 1109);
        let viewport = Size::new(880, 507);
        let z = ViewTransform::fit_zoom(canvas, viewport, 1.0);
        assert!((z - (880f64 / 1926.0)).abs() < 1e-12);
    }

    #[test]
    fn display_size_100pct_is_one_physical_px() {
        let v = ViewTransform::new(Size::new(1000, 800), 1.0, 1.25);
        assert_eq!(v.display_size(), Size::new(800, 640));
    }

    #[test]
    fn round_trip_canvas_physical_canvas() {
        // Property test: 1000 pseudo-random parameter sets. No external RNG
        // dependency — a tiny LCG keeps core's test deps unchanged.
        let mut seed: u64 = 0x1234_5678_9abc_def0;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        for _ in 0..1000 {
            let zoom = 0.05 + next() * 3.95; // 5% .. 400%
            let dpr = 0.75 + next() * 2.25; // 75% .. 300%
            let v = ViewTransform::new(Size::new(1926, 1109), zoom, dpr);
            let x = next() * 4000.0 - 2000.0;
            let back = v.physical_to_canvas(v.canvas_to_physical(x));
            assert!(
                (back - x).abs() < 1e-9,
                "zoom={zoom} dpr={dpr} x={x} back={back}"
            );
        }
    }

    #[test]
    fn round_trip_canvas_logical_canvas() {
        let mut seed: u64 = 0xfeed_face_dead_beef;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        for _ in 0..1000 {
            let zoom = 0.05 + next() * 3.95;
            let dpr = 0.75 + next() * 2.25;
            let v = ViewTransform::new(Size::new(1926, 1109), zoom, dpr);
            let x = next() * 4000.0 - 2000.0;
            let back = v.logical_to_canvas(v.canvas_to_logical(x));
            assert!(
                (back - x).abs() < 1e-9,
                "zoom={zoom} dpr={dpr} x={x} back={back}"
            );
        }
    }

    #[test]
    fn coverage_rect_width_constant_regardless_of_offset_fraction() {
        // The exact historical bug: width must not breathe when offset*s has
        // a fractional part that changes with each arrow-key press.
        let a = ViewTransform::coverage_rect((100, 50), (200, 150), 0.69, 0.69);
        let b = ViewTransform::coverage_rect((101, 50), (200, 150), 0.69, 0.69);
        assert_eq!(a.width, b.width);
        assert_eq!(a.height, b.height);
        assert_eq!(b.x - a.x, 0); // floor(101*.69)=floor(100*.69)=69
    }

    #[test]
    fn snap_round_lands_on_device_pixel_boundary() {
        let v = ViewTransform::new(Size::new(100, 100), 1.0, 1.25);
        for x in [10.0, 10.3, 10.4, 10.5, 10.8] {
            let snapped = v.snap_round(x);
            assert!((snapped * 1.25 - (snapped * 1.25).round()).abs() < 1e-9);
        }
    }
}
