//! B2 · 统一帧请求（P0-1）。
//!
//! 背景（评估 P0-1）：CPU 预览、GPU 纹理烘焙、选区覆盖层定位各自算过一遍
//! src/dst/scale/取整，历史上多次不一致（松手跳变、残影、闪屏）。
//!
//! A1 已把视图换算收口到 `core::ViewTransform`，且
//! `bridge::gpu_texture_target` 已直接委托 `preview_target` —— 两条路径的
//! 目标尺寸事实上是同一份实现。本模块把这个共同契约**显式化**为
//! `FrameRequest`：任何帧生产者先构造 request，再由同一个 `target()` 得到
//! 位图尺寸；QML 覆盖层需要屏幕定位时读同一个 `scale_x/scale_y`。
//!
//! ★本步**不改任何采样 / 取整语义**（那是 B1 的活，历史上回退过）：
//! `target()` 直接调用 `ViewTransform::preview_target_for`，与 A1 前后逐字一致。
//! 差分测试断言 request 与旧口径逐像素相等，作为后续统一的闸门。

use editcore::Size;
use editcore::ViewTransform;

/// 一帧的完整几何请求。语义与 A1 的 ViewTransform 一致：
/// * `display` 是 QML Item 的**逻辑**尺寸；
/// * `dpr` 只用来决定物理像素上限，不改变 zoom 语义；
/// * `cap` 是可选的实时预览长边上限（拖动帧用），不影响落定帧。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameRequest {
    pub canvas: Size,
    pub display: Size,
    pub dpr: f64,
    /// Some = 实时预览帧（长边钳制）；None = 落定帧（不钳）。
    pub cap: Option<u32>,
}

impl FrameRequest {
    /// 落定帧 / CPU 全幅预览。
    pub fn settled(canvas: Size, display: Size, dpr: f64) -> Self {
        Self {
            canvas,
            display,
            dpr: dpr.max(f64::MIN_POSITIVE),
            cap: None,
        }
    }

    /// 实时拖动帧（长边钳制）。
    pub fn live(canvas: Size, display: Size, dpr: f64, cap: u32) -> Self {
        Self {
            canvas,
            display,
            dpr: dpr.max(f64::MIN_POSITIVE),
            cap: Some(cap),
        }
    }

    /// 位图渲染目标尺寸。唯一出口：A1 的 ViewTransform。
    pub fn target(self) -> Size {
        let t = ViewTransform::preview_target_for(self.display, self.canvas, self.dpr);
        match self.cap {
            None => t,
            Some(cap) if cap > 0 && t.width.max(t.height) > cap => {
                let s = cap as f64 / t.width.max(t.height) as f64;
                Size::new(
                    ((t.width as f64 * s).round() as u32).max(1),
                    ((t.height as f64 * s).round() as u32).max(1),
                )
            }
            _ => t,
        }
    }

    /// 纹理像素 / 画布像素缩放（QML 覆盖层定位用）。
    pub fn scale(self) -> (f64, f64) {
        let t = self.target();
        (
            t.width as f64 / self.canvas.width.max(1) as f64,
            t.height as f64 / self.canvas.height.max(1) as f64,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settled_target_matches_preview_target() {
        // 与 A1 的 preview_target 逐字一致（B2 不改采样语义）。
        let canvas = Size::new(1600, 1200);
        let display = Size::new(1320, 990);
        for dpr in [1.0, 1.25, 1.5, 2.0] {
            let req = FrameRequest::settled(canvas, display, dpr);
            assert_eq!(
                req.target(),
                ViewTransform::preview_target_for(display, canvas, dpr)
            );
        }
    }

    #[test]
    fn live_cap_clamps_longest_edge_preserving_ratio() {
        let canvas = Size::new(1600, 1200);
        let display = Size::new(1600, 1200);
        let req = FrameRequest::live(canvas, display, 1.0, 400);
        let t = req.target();
        assert_eq!(t.width, 400);
        assert_eq!(t.height, 300);
    }

    #[test]
    fn scale_is_target_over_canvas() {
        let canvas = Size::new(100, 50);
        let req = FrameRequest::settled(canvas, Size::new(50, 25), 1.0);
        let (sx, sy) = req.scale();
        assert!((sx - 0.5).abs() < 1e-9);
        assert!((sy - 0.5).abs() < 1e-9);
    }
}
