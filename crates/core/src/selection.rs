// crates/core/src/selection.rs
//!
//! 选区真值：alpha 覆盖图（PS 语义）。
//!
//! 矢量形状（矩形 / 椭圆 / 多边形）只是画布上的操作输入，落地即刻光栅化。
//! 原因很直接：反选（带洞）、边界（距离场）、平滑（形态学）、羽化（模糊）
//! 全是像素域算子，用矢量表达会立刻退化 —— Photoshop 内部同样是一张
//! 8-bit mask。
//!
//! 坐标一律是「画布坐标」（= 用户看到的图像像素坐标，和 mark.rect / 图层
//! offset 同一套）。`bounds` 只覆盖有意义的那块，整幅反选才铺满画布，
//! 免得每个矩形选区都吃一张全画布内存。

use super::*;
use std::collections::HashMap;

/// 选区的矢量来源。自由套索与多边形套索在内部完全同构（都是闭合多边形），
/// 只有交互层区分它们。
#[derive(Debug, Clone, PartialEq)]
pub enum SelShape {
    Rect(Rect),
    Ellipse(Rect),
    Polygon(Vec<(f32, f32)>),
}

impl SelShape {
    pub fn bounds(&self) -> Rect {
        match self {
            SelShape::Rect(r) | SelShape::Ellipse(r) => *r,
            SelShape::Polygon(pts) => polygon_bounds(pts),
        }
    }
}

/// 选区覆盖图。`alpha[i]` 是该像素的选中程度（0..=255），逐像素按像素
/// 中心采样，和 `Selection::contains` 的几何语义保持一致。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectionMask {
    pub bounds: Rect,
    pub alpha: Vec<u8>,
}

/// 选区上面叠加的「可回改参数」。PS 里边界 / 平滑是点一次就烘焙的一次性
/// 操作，但右键菜单是内联数字框（可以反复上下点），所以这里存成参数、
/// 每次都从 `base` 重算 —— 否则连点两下"平滑 4"会叠加成两次平滑。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SelOps {
    /// 边界宽度（图像像素，环带总宽）。
    pub border: u32,
    /// 平滑半径（图像像素）。
    pub smooth: u32,
    /// 羽化半径（图像像素）。只影响后续编辑的软边，不改轮廓。
    pub feather: u32,
}

/// 魔术棒参数（PS 的「容差 / 连续」）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WandOptions {
    /// 容差 0..=255：四个通道（含 alpha）的最大差值不超过它就算同色。
    /// 0 = 只选颜色完全一样的像素。
    pub tolerance: u8,
    /// true = 只选与点击处相连的那一片（PS 的「连续」勾选）；false = 全图同色。
    pub contiguous: bool,
}

impl Default for WandOptions {
    fn default() -> Self {
        Self {
            tolerance: 32,
            contiguous: true,
        }
    }
}

/// 快速选择参数（PS 的「快速选择工具」）。
///
/// 与魔术棒的区别：魔术棒以**一个**点击点为种子，快速选择以**整条笔迹**
/// 覆盖的像素为种子，所以刷哪儿长哪儿，而且允许长到笔迹外面一段距离。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuickSelectOptions {
    /// 与笔迹平均色的最大容差（逐通道）。越大吃得越宽。
    pub tolerance: u8,
    /// 边缘保护：相邻两像素的色差超过它就当遇到边界，不再跨过去。
    /// 0 = 关闭（会顺着渐变一路漫出去）。
    pub edge: u8,
    /// 从笔迹向外最多扩散多少像素。0 = 不限（走遍整幅图，大图上很慢）。
    pub grow: u32,
}

impl Default for QuickSelectOptions {
    fn default() -> Self {
        Self {
            tolerance: 40,
            edge: 60,
            grow: 160,
        }
    }
}

impl SelectionMask {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.bounds.is_empty() || self.area() == 0
    }

    /// 选中像素数（按 128 阈值算，与轮廓/命中判定一致）。
    pub fn area(&self) -> u64 {
        if self.bounds.is_empty() || self.alpha.len() < self.bounds.pixels() as usize {
            return 0;
        }
        self.alpha.iter().filter(|&&a| a >= 128).count() as u64
    }

    /// 画布坐标处的覆盖度（画布外恒为 0）。
    pub fn coverage_at(&self, x: i32, y: i32) -> u8 {
        let b = self.bounds;
        if x < b.x || y < b.y || x >= b.right() || y >= b.bottom() {
            return 0;
        }
        let ix = (x - b.x) as usize;
        let iy = (y - b.y) as usize;
        let w = b.width as usize;
        match self.alpha.get(iy * w + ix) {
            Some(&a) => a,
            None => 0,
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.coverage_at(x.floor() as i32, y.floor() as i32) >= 128
    }

    /// 在自身包围盒内水平镜像。拖手柄越过对边时用它做「镜像选区」，
    /// bounds 不变，只有覆盖图左右互换。
    pub fn flip_horizontal(&self) -> Self {
        let (w, h) = (self.bounds.width as usize, self.bounds.height as usize);
        if w == 0 || h == 0 || self.alpha.len() < w * h {
            return self.clone();
        }
        let mut alpha = vec![0u8; self.alpha.len()];
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                alpha[row + x] = self.alpha[row + (w - 1 - x)];
            }
        }
        Self {
            bounds: self.bounds,
            alpha,
        }
    }

    /// 垂直镜像（同上）。
    pub fn flip_vertical(&self) -> Self {
        let (w, h) = (self.bounds.width as usize, self.bounds.height as usize);
        if w == 0 || h == 0 || self.alpha.len() < w * h {
            return self.clone();
        }
        let mut alpha = vec![0u8; self.alpha.len()];
        for y in 0..h {
            let src = (h - 1 - y) * w;
            let dst = y * w;
            alpha[dst..dst + w].copy_from_slice(&self.alpha[src..src + w]);
        }
        Self {
            bounds: self.bounds,
            alpha,
        }
    }

    // ---- 光栅化 ----------------------------------------------------------

    pub fn from_shape(shape: &SelShape) -> Self {
        match shape {
            SelShape::Rect(r) => Self::rect(*r),
            SelShape::Ellipse(r) => Self::ellipse(*r),
            SelShape::Polygon(pts) => Self::polygon(pts),
        }
    }

    pub fn rect(r: Rect) -> Self {
        if r.is_empty() {
            return Self::empty();
        }
        Self {
            bounds: r,
            alpha: vec![255u8; r.pixels() as usize],
        }
    }

    pub fn ellipse(r: Rect) -> Self {
        if r.is_empty() {
            return Self::empty();
        }
        let (w, h) = (r.width as usize, r.height as usize);
        let mut alpha = vec![0u8; w * h];
        let cx = r.x as f32 + r.width as f32 / 2.0;
        let cy = r.y as f32 + r.height as f32 / 2.0;
        let rx = (r.width as f32 / 2.0).max(0.5);
        let ry = (r.height as f32 / 2.0).max(0.5);
        for y in 0..h {
            let py = r.y as f32 + y as f32 + 0.5;
            let dy = (py - cy) / ry;
            for x in 0..w {
                let px = r.x as f32 + x as f32 + 0.5;
                let dx = (px - cx) / rx;
                if dx * dx + dy * dy <= 1.0 {
                    alpha[y * w + x] = 255;
                }
            }
        }
        Self { bounds: r, alpha }
    }

    /// 扫描线奇偶填充。取样规则与 `Selection::contains` 的射线法一致
    /// （像素中心、半开区间），所以两条路径的像素判定可以互相对照测试。
    pub fn polygon(points: &[(f32, f32)]) -> Self {
        if points.len() < 3 {
            return Self::empty();
        }
        let b = polygon_bounds(points);
        if b.is_empty() {
            return Self::empty();
        }
        let (w, h) = (b.width as usize, b.height as usize);
        let mut alpha = vec![0u8; w * h];
        let n = points.len();
        let mut xs: Vec<f32> = Vec::with_capacity(8);
        for y in 0..h {
            let py = b.y as f32 + y as f32 + 0.5;
            xs.clear();
            for i in 0..n {
                let (xi, yi) = points[i];
                let (xj, yj) = points[(i + n - 1) % n];
                if (yi > py) != (yj > py) {
                    xs.push(xj + (py - yj) * (xi - xj) / (yi - yj));
                }
            }
            if xs.len() < 2 {
                continue;
            }
            xs.sort_by(|a, c| a.partial_cmp(c).unwrap_or(std::cmp::Ordering::Equal));
            let mut k = 0;
            while k + 1 < xs.len() {
                let x0 = xs[k] - b.x as f32 - 0.5;
                let x1 = xs[k + 1] - b.x as f32 - 0.5;
                let start = (x0.ceil() as i32).max(0);
                let end = (x1.ceil() as i32).min(w as i32);
                for x in start..end {
                    alpha[y * w + x as usize] = 255;
                }
                k += 2;
            }
        }
        Self { bounds: b, alpha }
    }

    // ---- 魔术棒 ----------------------------------------------------------

    /// 魔术棒（PS 的魔棒）：以 `seed` 处像素的颜色为基准，选出「容差内
    /// 同色」的像素。
    ///
    /// `sample` 决定取哪张图（可见合成 / 单个图层 / 背景），坐标是**画布
    /// 坐标**。用回调而不是传整幅位图：泛洪只访问它真正走到的像素，大图上
    /// 省掉一次全画布合成。
    pub fn magic_wand<F>(canvas: Size, seed: (i32, i32), opts: WandOptions, sample: F) -> Self
    where
        F: Fn(i32, i32) -> [u8; 4],
    {
        let (cw, ch) = (canvas.width as i32, canvas.height as i32);
        if cw <= 0 || ch <= 0 {
            return Self::empty();
        }
        let (sx, sy) = seed;
        if sx < 0 || sy < 0 || sx >= cw || sy >= ch {
            return Self::empty();
        }
        let target = sample(sx, sy);
        let tol = opts.tolerance as i32;
        // 两边都全透明时 RGB 没有意义：一律算同色。否则透明区域会按
        // 残留的 RGB（预乘/清零不一致）被切成碎片。
        let same = |p: [u8; 4]| -> bool {
            if target[3] == 0 && p[3] == 0 {
                return true;
            }
            (0..4).all(|i| (p[i] as i32 - target[i] as i32).abs() <= tol)
        };

        // 两个位图（visited / hit），2 bit/像素：8192² 也只要 17MB。
        // 用 u8 数组会是它的 8 倍，大图上来就是几百 MB。
        let stride = cw as usize;
        let total = stride * ch as usize;
        let words = (total + 63) / 64;
        let mut visited = vec![0u64; words];
        let mut hit = vec![0u64; words];

        if opts.contiguous {
            // 4 邻域泛洪。入栈前先判 visited 并按颜色过滤，栈的峰值等于
            // 命中像素数（否则同一像素会被反复压栈，上千万像素会爆内存）。
            let mut stack: Vec<(i32, i32)> = Vec::with_capacity(4096);
            visited[(sy as usize * stride + sx as usize) / 64] |=
                1u64 << ((sy as usize * stride + sx as usize) % 64);
            if same(target) {
                hit[(sy as usize * stride + sx as usize) / 64] |=
                    1u64 << ((sy as usize * stride + sx as usize) % 64);
                stack.push((sx, sy));
            }
            while let Some((x, y)) = stack.pop() {
                let mut push = |nx: i32, ny: i32, stack: &mut Vec<(i32, i32)>| {
                    let i = ny as usize * stride + nx as usize;
                    if visited[i / 64] & (1u64 << (i % 64)) != 0 {
                        return;
                    }
                    visited[i / 64] |= 1u64 << (i % 64);
                    if same(sample(nx, ny)) {
                        hit[i / 64] |= 1u64 << (i % 64);
                        stack.push((nx, ny));
                    }
                };
                if x > 0 {
                    push(x - 1, y, &mut stack);
                }
                if x + 1 < cw {
                    push(x + 1, y, &mut stack);
                }
                if y > 0 {
                    push(x, y - 1, &mut stack);
                }
                if y + 1 < ch {
                    push(x, y + 1, &mut stack);
                }
            }
        } else {
            // 非连续：全图扫一遍（PS 的「不连续」）。
            for y in 0..ch {
                for x in 0..cw {
                    if same(sample(x, y)) {
                        let i = y as usize * stride + x as usize;
                        hit[i / 64] |= 1u64 << (i % 64);
                    }
                }
            }
        }

        // 命中包围盒 → 只保留这一块（选区 mask 从不铺满全画布）。
        let (mut x0, mut y0, mut x1, mut y1) = (cw, ch, -1, -1);
        for y in 0..ch {
            for x in 0..cw {
                let i = y as usize * stride + x as usize;
                if hit[i / 64] & (1u64 << (i % 64)) == 0 {
                    continue;
                }
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
        if x1 < x0 || y1 < y0 {
            return Self::empty();
        }
        let bounds = Rect::new(x0, y0, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32);
        let (bw, bh) = (bounds.width as usize, bounds.height as usize);
        let mut alpha = vec![0u8; bw * bh];
        for y in 0..bh {
            for x in 0..bw {
                let gx = x0 + x as i32;
                let gy = y0 + y as i32;
                let i = gy as usize * stride + gx as usize;
                if hit[i / 64] & (1u64 << (i % 64)) != 0 {
                    alpha[y * bw + x] = 255;
                }
            }
        }
        Self { bounds, alpha }
    }

    /// 快速选择（PS 的「快速选择工具」）：以笔迹覆盖的像素为种子，按
    /// 「颜色接近笔迹平均色」且「不跨越明显边缘」向外扩散。
    ///
    /// `pen` 是画布坐标下的笔迹折线（相邻两点连成一段胶囊体），`radius`
    /// 是笔刷半径（画布像素）。返回的选区只覆盖真正扩散到的像素。
    ///
    /// 和魔术棒一样用 `sample` 回调取色：只有泛洪走到的像素才采样，大图上
    /// 省掉一次全画布合成。
    pub fn quick_select<F>(
        canvas: Size,
        pen: &[(f32, f32)],
        radius: u32,
        opts: QuickSelectOptions,
        sample: F,
    ) -> Self
    where
        F: Fn(i32, i32) -> [u8; 4],
    {
        let (cw, ch) = (canvas.width as i32, canvas.height as i32);
        if cw <= 0 || ch <= 0 || pen.is_empty() {
            return Self::empty();
        }
        let r = radius.max(1) as i32;
        let r2 = (r * r) as f32;

        // ---- 1) 笔迹覆盖（胶囊体并集）及其 bbox ---------------------------
        let (mut px0, mut py0, mut px1, mut py1) = (cw, ch, -1, -1);
        for &(x, y) in pen {
            let (ix, iy) = (x.round() as i32, y.round() as i32);
            px0 = px0.min(ix - r);
            py0 = py0.min(iy - r);
            px1 = px1.max(ix + r);
            py1 = py1.max(iy + r);
        }
        px0 = px0.max(0);
        py0 = py0.max(0);
        px1 = px1.min(cw - 1);
        py1 = py1.min(ch - 1);
        if px1 < px0 || py1 < py0 {
            return Self::empty();
        }
        let (pw, ph) = ((px1 - px0 + 1) as usize, (py1 - py0 + 1) as usize);
        let mut pen_mask = vec![false; pw * ph];
        // 单点笔迹也要落下一个圆盘，所以末点与自身组成退化线段。
        for i in 0..pen.len() {
            let (ax, ay) = pen[i];
            let (bx, by) = if i + 1 < pen.len() {
                pen[i + 1]
            } else {
                pen[i]
            };
            let lx0 = ((ax.min(bx).floor() as i32) - r).max(px0);
            let lx1 = ((ax.max(bx).ceil() as i32) + r).min(px1);
            let ly0 = ((ay.min(by).floor() as i32) - r).max(py0);
            let ly1 = ((ay.max(by).ceil() as i32) + r).min(py1);
            for gy in ly0..=ly1 {
                for gx in lx0..=lx1 {
                    let d2 = dist2_to_segment(gx as f32 + 0.5, gy as f32 + 0.5, ax, ay, bx, by);
                    if d2 <= r2 {
                        pen_mask[(gy - py0) as usize * pw + (gx - px0) as usize] = true;
                    }
                }
            }
        }

        // ---- 2) 笔迹的平均色（不透明的像素才有意义）----------------------
        let mut sum = [0u64; 4];
        let mut count = 0u64;
        for y in 0..ph {
            for x in 0..pw {
                if !pen_mask[y * pw + x] {
                    continue;
                }
                let c = sample(px0 + x as i32, py0 + y as i32);
                if c[3] == 0 {
                    continue;
                }
                for k in 0..4 {
                    sum[k] += c[k] as u64;
                }
                count += 1;
            }
        }
        // 整条笔迹都落在透明区：直接把它当成选区（不往外长）。
        if count == 0 {
            let mut alpha = vec![0u8; pw * ph];
            for i in 0..pw * ph {
                if pen_mask[i] {
                    alpha[i] = 255;
                }
            }
            return Self {
                bounds: Rect::new(px0, py0, pw as u32, ph as u32),
                alpha,
            };
        }
        let mut refc = [0u8; 4];
        for k in 0..4 {
            refc[k] = (sum[k] / count) as u8;
        }

        // ---- 3) 从笔迹向外泛洪 -------------------------------------------
        // 只在「笔迹 bbox 外扩 grow」的窗口里跑：grow 是用户给的最大扩散
        // 距离，窗口外的像素无论如何都不会被选中，没必要为它们分配位图。
        let grow = opts.grow as i32;
        let sxp0 = (px0 - grow).max(0);
        let syp0 = (py0 - grow).max(0);
        let sxp1 = (px1 + grow).min(cw - 1);
        let syp1 = (py1 + grow).min(ch - 1);
        let (sw, sh) = ((sxp1 - sxp0 + 1) as usize, (syp1 - syp0 + 1) as usize);
        let total = sw * sh;
        let words = (total + 63) / 64;
        let mut visited = vec![0u64; words];
        let mut hit = vec![0u64; words];
        let idx = |gx: i32, gy: i32| (gy - syp0) as usize * sw + (gx - sxp0) as usize;

        // 必须是**广度**优先：`grow` 限制的是「离笔迹多远」，只有 BFS 的
        // 层数才等于曼哈顿距离。用栈做深度优先时 depth 是"绕行了多少步"，
        // 在开阔区域蛇形走几十个像素就吃满上限，扩散会莫名其妙地停住。
        let mut queue: std::collections::VecDeque<(i32, i32, [u8; 4], i32)> =
            std::collections::VecDeque::with_capacity(4096);
        for y in 0..ph {
            for x in 0..pw {
                if !pen_mask[y * pw + x] {
                    continue;
                }
                let (gx, gy) = (px0 + x as i32, py0 + y as i32);
                let i = idx(gx, gy);
                if visited[i / 64] & (1u64 << (i % 64)) != 0 {
                    continue;
                }
                visited[i / 64] |= 1u64 << (i % 64);
                hit[i / 64] |= 1u64 << (i % 64);
                queue.push_back((gx, gy, sample(gx, gy), 0));
            }
        }

        let tol = opts.tolerance as i32;
        let edge = opts.edge as i32;
        while let Some((x, y, cur, depth)) = queue.pop_front() {
            if grow > 0 && depth >= grow {
                continue;
            }
            for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                if nx < sxp0 || ny < syp0 || nx > sxp1 || ny > syp1 {
                    continue;
                }
                let i = idx(nx, ny);
                let bit = 1u64 << (i % 64);
                if visited[i / 64] & bit != 0 {
                    continue;
                }
                visited[i / 64] |= bit;
                let c = sample(nx, ny);
                // 两边都全透明 = 同色（残留 RGB 不可信，和魔术棒一致）。
                let near_ref = if cur[3] == 0 && c[3] == 0 {
                    true
                } else {
                    (0..4).all(|k| (c[k] as i32 - refc[k] as i32).abs() <= tol)
                };
                if !near_ref {
                    continue;
                }
                // 边缘保护：与**当前**像素的突变说明跨了边界。没有它，渐变
                // 背景会被一口气吃穿（容差大时尤其明显）。
                if edge > 0 && !(cur[3] == 0 && c[3] == 0) {
                    let jump = (0..4).any(|k| (c[k] as i32 - cur[k] as i32).abs() > edge);
                    if jump {
                        continue;
                    }
                }
                hit[i / 64] |= bit;
                queue.push_back((nx, ny, c, depth + 1));
            }
        }

        // ---- 4) 位图 → 选区（收紧到命中的包围盒）-------------------------
        let (mut x0, mut y0, mut x1, mut y1) = (sxp1 + 1, syp1 + 1, sxp0 - 1, syp0 - 1);
        for y in 0..sh {
            for x in 0..sw {
                let i = y * sw + x;
                if hit[i / 64] & (1u64 << (i % 64)) == 0 {
                    continue;
                }
                let (gx, gy) = (sxp0 + x as i32, syp0 + y as i32);
                x0 = x0.min(gx);
                y0 = y0.min(gy);
                x1 = x1.max(gx);
                y1 = y1.max(gy);
            }
        }
        if x1 < x0 || y1 < y0 {
            return Self::empty();
        }
        let bounds = Rect::new(x0, y0, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32);
        let (bw, bh) = (bounds.width as usize, bounds.height as usize);
        let mut alpha = vec![0u8; bw * bh];
        for y in 0..bh {
            for x in 0..bw {
                let (gx, gy) = (bounds.x + x as i32, bounds.y + y as i32);
                let i = idx(gx, gy);
                if hit[i / 64] & (1u64 << (i % 64)) != 0 {
                    alpha[y * bw + x] = 255;
                }
            }
        }
        Self { bounds, alpha }
    }

    // ---- 集合运算 --------------------------------------------------------

    pub fn invert(&self, canvas: Size) -> Self {
        if canvas.width == 0 || canvas.height == 0 {
            return Self::empty();
        }
        let (w, h) = (canvas.width as usize, canvas.height as usize);
        let mut alpha = vec![255u8; w * h];
        let bw = self.bounds.width as usize;
        for y in 0..self.bounds.height as usize {
            for x in 0..bw {
                let gx = self.bounds.x + x as i32;
                let gy = self.bounds.y + y as i32;
                if gx < 0 || gy < 0 || gx >= w as i32 || gy >= h as i32 {
                    continue;
                }
                let c = self.alpha.get(y * bw + x).copied().unwrap_or(0);
                alpha[gy as usize * w + gx as usize] = 255 - c;
            }
        }
        Self {
            bounds: Rect::new(0, 0, canvas.width, canvas.height),
            alpha,
        }
    }

    fn combine(&self, other: &Self, f: impl Fn(u8, u8) -> u8) -> Self {
        let b = self.bounds.union(other.bounds);
        if b.is_empty() {
            return Self::empty();
        }
        let (w, h) = (b.width as usize, b.height as usize);
        let mut alpha = vec![0u8; w * h];
        for y in 0..h {
            let gy = b.y + y as i32;
            for x in 0..w {
                let gx = b.x + x as i32;
                alpha[y * w + x] = f(self.coverage_at(gx, gy), other.coverage_at(gx, gy));
            }
        }
        // bounds 是「两框并集」，结果却可能远小于它（减选 / 相交尤甚）。
        // 不收紧的话，QML 侧按 bounds 显示的尺寸徽标会是错的（蚂蚁线本身
        // 走 alpha，不受影响，于是更难看懂）。
        Self { bounds: b, alpha }.crop_to_content()
    }

    pub fn union(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a.max(b))
    }

    pub fn intersect(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a.min(b))
    }

    pub fn subtract(&self, other: &Self) -> Self {
        self.combine(other, |a, b| a.saturating_sub(b))
    }

    /// 裁到画布内（`bounds` 里可能因为边界扩展伸到画布外）。
    pub fn clipped(&self, canvas: Size) -> Self {
        let full = Rect::new(0, 0, canvas.width, canvas.height);
        let Some(b) = self.bounds.intersect(full) else {
            return Self::empty();
        };
        if b == self.bounds {
            return self.clone();
        }
        let (w, h) = (b.width as usize, b.height as usize);
        let mut alpha = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                alpha[y * w + x] = self.coverage_at(b.x + x as i32, b.y + y as i32);
            }
        }
        Self { bounds: b, alpha }
    }

    pub fn translated(&self, dx: i32, dy: i32) -> Self {
        Self {
            bounds: self.bounds.translated(dx, dy),
            alpha: self.alpha.clone(),
        }
    }

    /// 缩放到新包围盒（拖手柄改选区大小）。alpha 双线性重采样，所以
    /// 软边（羽化 / 平滑过的）拉大拉小都还是软的，不会退化成锯齿。
    pub fn resampled_to(&self, new_bounds: Rect) -> Self {
        if self.is_empty() || new_bounds.is_empty() {
            return Self::empty();
        }
        let (sw, sh) = (self.bounds.width as usize, self.bounds.height as usize);
        let (w, h) = (new_bounds.width as usize, new_bounds.height as usize);
        if sw == 0 || sh == 0 {
            return Self::empty();
        }
        let mut alpha = vec![0u8; w * h];
        // 二值选区（矩形/椭圆/平滑过的）缩放后必须还是硬边：否则每拉一次
        // 手柄，边界都会多一圈半透明像素，几次之后就糊了。羽化过的不碰。
        let binary = self.alpha.iter().all(|&a| a == 0 || a == 255);
        for y in 0..h {
            // 目标像素中心 → 源像素坐标（-0.5 是像素中心约定）。
            let sy = ((y as f32 + 0.5) / h as f32) * sh as f32 - 0.5;
            for x in 0..w {
                let sx = ((x as f32 + 0.5) / w as f32) * sw as f32 - 0.5;
                let v = self.sample_bilinear(sx, sy);
                alpha[y * w + x] = if binary {
                    if v >= 128 {
                        255
                    } else {
                        0
                    }
                } else {
                    v
                };
            }
        }
        Self {
            bounds: new_bounds,
            alpha,
        }
        .crop_to_content()
    }

    /// 越界按「选区外」(=0) 处理，与 coverage_at 一致。插值中心 clamp 到
    /// 边缘像素 —— 否则放大会把最外圈像素当成半覆盖，硬边选区缩一次就
    /// 多一圈毛边。
    fn sample_bilinear(&self, x: f32, y: f32) -> u8 {
        let (w, h) = (self.bounds.width as i32, self.bounds.height as i32);
        let x0 = (x.floor() as i32).clamp(0, w - 1);
        let y0 = (y.floor() as i32).clamp(0, h - 1);
        let fx = (x - x0 as f32).clamp(0.0, 1.0);
        let fy = (y - y0 as f32).clamp(0.0, 1.0);
        // 越界复制边缘像素（与 blur3 的边界策略一致）：若按 0 处理，
        // 缩放后最外一圈像素会被"选区外"拉低，硬边选区就缺角了。
        let at = |px: i32, py: i32| -> f32 {
            let cx = px.clamp(0, w - 1);
            let cy = py.clamp(0, h - 1);
            self.alpha[(cy * w + cx) as usize] as f32
        };
        let v = at(x0, y0) * (1.0 - fx) * (1.0 - fy)
            + at(x0 + 1, y0) * fx * (1.0 - fy)
            + at(x0, y0 + 1) * (1.0 - fx) * fy
            + at(x0 + 1, y0 + 1) * fx * fy;
        v.round().clamp(0.0, 255.0) as u8
    }

    // ---- 算子 ------------------------------------------------------------

    /// 边界：沿原边缘生成总宽 `k` 的环（内外各 k/2），PS 的「边界」语义。
    /// 精确欧氏距离变换，环宽均匀（不随方向变窄）。
    pub fn border(&self, k: u32) -> Self {
        if k == 0 || self.is_empty() {
            return self.clone();
        }
        let m = (k as f32 / 2.0).ceil() as i32 + 1;
        let b = self.bounds;
        let (w, h) = (
            (b.width as i32 + 2 * m) as usize,
            (b.height as i32 + 2 * m) as usize,
        );
        let bw = b.width as usize;
        let bh = b.height as usize;
        let mut inside = vec![false; w * h];
        for y in 0..bh {
            for x in 0..bw {
                if self.alpha.get(y * bw + x).copied().unwrap_or(0) >= 128 {
                    inside[(y + m as usize) * w + (x + m as usize)] = true;
                }
            }
        }
        // 到最近「未选中」像素的距离（给内部像素用）
        let mut cost = vec![FAR; w * h];
        for (i, c) in cost.iter_mut().enumerate() {
            if !inside[i] {
                *c = 0.0;
            }
        }
        let dist_to_outside = distance_transform(&cost, w, h);
        // 到最近「选中」像素的距离（给外部像素用）
        let mut cost2 = vec![FAR; w * h];
        for (i, c) in cost2.iter_mut().enumerate() {
            if inside[i] {
                *c = 0.0;
            }
        }
        let dist_to_inside = distance_transform(&cost2, w, h);

        let lim = k as f64 / 2.0;
        let lim2 = lim * lim;
        let mut alpha = vec![0u8; w * h];
        for i in 0..w * h {
            let d2 = if inside[i] {
                dist_to_outside[i]
            } else {
                dist_to_inside[i]
            };
            if d2 <= lim2 {
                alpha[i] = 255;
            }
        }
        let bounds = Rect::new(b.x - m, b.y - m, w as u32, h as u32);
        Self { bounds, alpha }.crop_to_content()
    }

    /// 平滑：抹掉边缘锯齿、把尖角磨圆。模糊后按 50% 阈值二值化。
    ///
    /// **模糊必须按"选区外 = 0"填充**（`replicate: false`）。之前用复制边
    /// 缘填充，矩形选区内每一点（连同补出来的一圈）都是 255，模糊后仍
    /// 然是 255，阈值化等于恒等变换 —— 于是"平滑"对矩形/椭圆完全没效果，
    /// 四角永远不圆。
    ///
    /// 直边不会因此缩水：对称核在边缘像素中心的值恒 > 0.5（例如 r=1 时
    /// 是 2/3），阈值 128 正好卡在原位置上；只有凸角的覆盖度掉到 ~0.25，
    /// 被阈值削掉 —— 这就是"圆角"。
    pub fn smooth(&self, k: u32) -> Self {
        if k == 0 || self.is_empty() {
            return self.clone();
        }
        let (w, h) = (self.bounds.width as usize, self.bounds.height as usize);
        if w == 0 || h == 0 {
            return self.clone();
        }
        let r = k.max(1) as usize;
        let v = blur3_padded(&self.alpha, w, h, r, r, false);
        let alpha: Vec<u8> = v
            .iter()
            .map(|&x| if x >= 128.0 { 255u8 } else { 0u8 })
            .collect();
        let out = Self {
            bounds: self.bounds,
            alpha,
        }
        .crop_to_content();
        // 半径比选区本身还粗时（细线 / 小方块）阈值会把整块削空。PS 的平滑
        // 不会让选区消失，这里退回原样 —— 宁可没效果，也别让蚂蚁线凭空没了。
        if out.is_empty() {
            return self.clone();
        }
        out
    }

    /// 羽化：软边。**不阈值化**，只把 alpha 抹成渐变；轮廓（bounds）不变，
    /// 所以蚂蚁线位置不动 —— 与 PS 一致。
    pub fn feathered(&self, r: u32) -> Self {
        if r == 0 || self.is_empty() {
            return self.clone();
        }
        let (w, h) = (self.bounds.width as usize, self.bounds.height as usize);
        if w == 0 || h == 0 {
            return self.clone();
        }
        // 半径取 r/2，让 50% 线大致落在原边缘上，过渡带落在 ±r 内。
        let rb = (r as usize / 2).max(1);
        // 补 3 倍半径的空白：过渡带必须能"淡出到 0"，否则包围盒边缘
        // 会被复制填充顶住，羽化看起来完全没生效。
        let v = blur3_padded(&self.alpha, w, h, rb, rb * 3 + 2, false);
        let alpha = v
            .iter()
            .map(|&x| x.round().clamp(0.0, 255.0) as u8)
            .collect();
        Self {
            bounds: self.bounds,
            alpha,
        }
    }

    /// 收掉四周全空的行/列（边界扩展、集合运算后必然出现）。
    fn crop_to_content(&self) -> Self {
        let bw = self.bounds.width as usize;
        let bh = self.bounds.height as usize;
        if bw == 0 || bh == 0 || self.alpha.len() < bw * bh {
            return Self::empty();
        }
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0usize, 0usize);
        for y in 0..bh {
            let mut any = false;
            for x in 0..bw {
                if self.alpha[y * bw + x] != 0 {
                    any = true;
                    if x < x0 {
                        x0 = x;
                    }
                    if x > x1 {
                        x1 = x;
                    }
                }
            }
            if any {
                if y < y0 {
                    y0 = y;
                }
                y1 = y;
            }
        }
        if x0 == usize::MAX {
            return Self::empty();
        }
        let nw = x1 - x0 + 1;
        let nh = y1 - y0 + 1;
        if nw == bw && nh == bh && x0 == 0 && y0 == 0 {
            return self.clone();
        }
        let mut alpha = vec![0u8; nw * nh];
        for y in 0..nh {
            for x in 0..nw {
                alpha[y * nw + x] = self.alpha[(y + y0) * bw + (x + x0)];
            }
        }
        Self {
            bounds: Rect::new(
                self.bounds.x + x0 as i32,
                self.bounds.y + y0 as i32,
                nw as u32,
                nh as u32,
            ),
            alpha,
        }
    }

    // ---- 轮廓（蚂蚁线） --------------------------------------------------

    /// 提闭合轮廓，画布坐标。`step` > 1 时按格子降采样（大图省时间），
    /// 轮廓点会吸附到格子边界上。
    ///
    /// 做法：把 mask 二值化成格子，收集「选中格 ↔ 未选中格」之间的单位边，
    /// 再把边首尾相接串成闭合环（外环 + 洞都能拿到）。比 Marching Squares
    /// 好写，且天然支持多连通区域。
    pub fn outline(&self, step: u32) -> Vec<Vec<(f32, f32)>> {
        if self.is_empty() {
            return Vec::new();
        }
        let step = step.max(1) as usize;
        let b = self.bounds;
        let bw = b.width as usize;
        let bh = b.height as usize;
        let gw = (bw + step - 1) / step;
        let gh = (bh + step - 1) / step;
        if gw == 0 || gh == 0 {
            return Vec::new();
        }
        let inside = |cx: i32, cy: i32| -> bool {
            if cx < 0 || cy < 0 || cx >= gw as i32 || cy >= gh as i32 {
                return false;
            }
            let px = (cx as usize * step + step / 2).min(bw - 1);
            let py = (cy as usize * step + step / 2).min(bh - 1);
            self.alpha.get(py * bw + px).copied().unwrap_or(0) >= 128
        };

        let mut edges: Vec<((i32, i32), (i32, i32))> = Vec::new();
        for cy in 0..gh as i32 {
            for cx in 0..gw as i32 {
                if !inside(cx, cy) {
                    continue;
                }
                // 顺时针一圈：上 → 右 → 下 → 左
                if !inside(cx, cy - 1) {
                    edges.push(((cx, cy), (cx + 1, cy)));
                }
                if !inside(cx + 1, cy) {
                    edges.push(((cx + 1, cy), (cx + 1, cy + 1)));
                }
                if !inside(cx, cy + 1) {
                    edges.push(((cx + 1, cy + 1), (cx, cy + 1)));
                }
                if !inside(cx - 1, cy) {
                    edges.push(((cx, cy + 1), (cx, cy)));
                }
            }
        }
        if edges.is_empty() {
            return Vec::new();
        }

        let mut outgoing: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, (a, _)) in edges.iter().enumerate() {
            outgoing.entry(*a).or_default().push(i);
        }
        let mut used = vec![false; edges.len()];
        let mut paths: Vec<Vec<(f32, f32)>> = Vec::new();
        for start_idx in 0..edges.len() {
            if used[start_idx] {
                continue;
            }
            let start = edges[start_idx].0;
            let mut ring: Vec<(i32, i32)> = Vec::new();
            let mut cur = start;
            loop {
                let Some(list) = outgoing.get_mut(&cur) else {
                    break;
                };
                let Some(&next_idx) = list.iter().find(|&&i| !used[i]) else {
                    break;
                };
                used[next_idx] = true;
                ring.push(cur);
                cur = edges[next_idx].1;
                if cur == start {
                    break;
                }
            }
            if ring.len() < 3 {
                continue;
            }
            let simplified = simplify_ring(&ring);
            // ★粗网格边界必须 clamp 到 mask 真实宽高。step>1 且选区宽高不是
            // step 整数倍时，最右网格点 cx=gw=ceil(w/step) 映射成 gw*step 会
            // 超出真实边界 w（例：w=11,step=2 → gw*step=12，比真值 11 多 1px）。
            // 蚂蚁线因此比选区/蓝点外扩一圈，高倍缩放下尤其明显（526% 时 1
            // 图像像素=5.26 显示像素）。内部点 (cx<gw) 恒有 cx*step<w，clamp
            // 只影响越界的那条边，对椭圆/不规则选区同样是收紧到真实 bounds。
            let (bw_i, bh_i) = (bw as i32, bh as i32);
            let pts: Vec<(f32, f32)> = simplified
                .iter()
                .map(|(cx, cy)| {
                    (
                        (b.x + (cx * step as i32).min(bw_i)) as f32,
                        (b.y + (cy * step as i32).min(bh_i)) as f32,
                    )
                })
                .collect();
            paths.push(pts);
        }
        paths
    }
}

/// 点 (px,py) 到线段 (ax,ay)-(bx,by) 的最短距离平方。
///
/// 快速选择用它把一条笔迹段光栅化成胶囊体：距离 <= 半径的像素都属于笔迹。
/// 退化线段（两端重合，即单击）返回点到点的距离。
fn dist2_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (vx, vy) = (bx - ax, by - ay);
    let len2 = vx * vx + vy * vy;
    let t = if len2 <= f32::EPSILON {
        0.0
    } else {
        (((px - ax) * vx + (py - ay) * vy) / len2).clamp(0.0, 1.0)
    };
    let (dx, dy) = (px - (ax + vx * t), py - (ay + vy * t));
    dx * dx + dy * dy
}

/// 选区状态 = 矢量光栅化出来的基准 mask + 可回改的参数。
///
/// 关键点：`mask` 永远从 `base` 重新算，所以内联数字框反复改同一个参数
/// 不会叠加；换一个参数（比如先改边界再改平滑）也是从同一个基准重算。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SelectionState {
    pub base: SelectionMask,
    pub ops: SelOps,
    /// `base` 应用 border/smooth 后的结果（不含羽化）。
    mask: SelectionMask,
}

impl SelectionState {
    pub fn new(base: SelectionMask) -> Self {
        let mut s = Self::default();
        s.set_base(base);
        s
    }

    /// 换一个选区：参数一并归零（PS 里新选区不继承上一次的一次性操作）。
    pub fn set_base(&mut self, base: SelectionMask) {
        self.base = base;
        self.ops = SelOps::default();
        self.recompute();
    }

    /// 用给定的边界/平滑/羽化参数建一个新选区（「记住上次的参数」）。
    /// 和 `new` + `set_ops` 的区别是只 recompute 一次 —— 距离变换是
    /// O(像素数)，大选区连算两遍会明显卡一下。
    pub fn new_with_ops(base: SelectionMask, ops: SelOps) -> Self {
        let mut s = Self::default();
        s.base = base;
        s.ops = ops;
        s.recompute();
        s
    }

    pub fn set_border(&mut self, k: u32) {
        self.ops.border = k;
        self.recompute();
    }

    pub fn set_smooth(&mut self, k: u32) {
        self.ops.smooth = k;
        self.recompute();
    }

    pub fn set_feather(&mut self, r: u32) {
        self.ops.feather = r;
    }

    /// 一次性换掉全部参数（撤销 / 重做用：`SelOps` 是整体快照）。
    pub fn set_ops(&mut self, ops: SelOps) {
        self.ops = ops;
        self.recompute();
    }

    /// 平移整块选区（拖动选区内部）。平移 base 再重算，边界/平滑/羽化
    /// 参数保持不变 —— 这几个算子都是平移无关的。
    pub fn translate(&mut self, dx: i32, dy: i32, canvas: Size) {
        self.base = self.base.translated(dx, dy).clipped(canvas);
        self.recompute();
    }

    /// 从**已有选区**派生出来的新形状（布尔运算 / 全选 / 反选的产物）：
    /// 边界和平滑已经烘焙进 `base` 的像素里，这里只继承羽化（它是软边
    /// 属性，不动轮廓）。再套一遍边界就会在该形状的边缘长出一圈环带。
    pub fn derived(base: SelectionMask, from: &SelOps) -> Self {
        Self::new_with_ops(
            base,
            SelOps {
                border: 0,
                smooth: 0,
                feather: from.feather,
            },
        )
    }

    /// 反选：以当前**可见**选区（已经把边界/平滑烘焙进去的 `mask`）的补集
    /// 作为新基准。
    ///
    /// ★边界/平滑必须在这里归零：它们已经体现在补集的轮廓里（PS 里这两项
    /// 本来就是一次性烘焙的操作），再让 `recompute` 套一遍，就会在反选结果
    /// 的边界上又长出一圈环带 —— 用户看到的"反选后删除删错了范围"。
    /// 羽化是软边属性、不动轮廓，原样保留。
    pub fn inverted(&self, canvas: Size) -> Self {
        Self::derived(self.mask.invert(canvas), &self.ops)
    }

    fn recompute(&mut self) {
        let mut m = self.base.clone();
        if self.ops.border > 0 {
            m = m.border(self.ops.border);
        }
        if self.ops.smooth > 0 {
            m = m.smooth(self.ops.smooth);
        }
        self.mask = m;
    }

    /// 拖手柄改选区大小：把 base 重采样到新包围盒，边界/平滑/羽化
    /// 参数保持不变后重算（算子本来就按新尺寸跑）。
    /// 镜像当前选区（边框/平滑/羽化参数保留，从 base 重算）。
    /// 拖手柄越过对边时由 `sel_resize` 调用 —— 这是「负宽高」的语义。
    pub fn flip_horizontal(&mut self) {
        self.base = self.base.flip_horizontal();
        self.recompute();
    }

    pub fn flip_vertical(&mut self) {
        self.base = self.base.flip_vertical();
        self.recompute();
    }

    pub fn resize_to(&mut self, new_bounds: Rect, canvas: Size) {
        let full = Rect::new(0, 0, canvas.width, canvas.height);
        let Some(r) = new_bounds.intersect(full) else {
            self.base = SelectionMask::empty();
            self.recompute();
            return;
        };
        self.base = self.base.resampled_to(r);
        self.recompute();
    }

    /// 轮廓 / 手柄 / 命中判定用的 mask（不含羽化 —— 羽化后蚂蚁线不动）。
    pub fn mask(&self) -> &SelectionMask {
        &self.mask
    }

    pub fn mask_mut(&mut self) -> &mut SelectionMask {
        &mut self.mask
    }

    /// 真正做像素操作用的 mask：羽化后的软边。
    pub fn effective(&self) -> SelectionMask {
        if self.ops.feather > 0 {
            self.mask.feathered(self.ops.feather)
        } else {
            self.mask.clone()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.mask.is_empty()
    }

    /// 把 `mask` 的当前结果定为新基准（集合运算 / 平移之后调用）。
    pub fn commit_current(&mut self) {
        self.base = self.mask.clone();
        self.ops = SelOps::default();
        self.recompute();
    }
}

impl From<&Selection> for SelectionMask {
    fn from(sel: &Selection) -> Self {
        match sel {
            Selection::Rect(r) => SelectionMask::rect(*r),
            Selection::Ellipse(r) => SelectionMask::ellipse(*r),
            Selection::Lasso(pts) => SelectionMask::polygon(pts),
        }
    }
}

impl From<Selection> for SelectionMask {
    fn from(sel: Selection) -> Self {
        SelectionMask::from(&sel)
    }
}

fn polygon_bounds(points: &[(f32, f32)]) -> Rect {
    if points.is_empty() {
        return Rect::default();
    }
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (x, y) in points {
        min_x = min_x.min(*x);
        min_y = min_y.min(*y);
        max_x = max_x.max(*x);
        max_y = max_y.max(*y);
    }
    let x0 = min_x.floor() as i32;
    let y0 = min_y.floor() as i32;
    let x1 = max_x.ceil() as i32;
    let y1 = max_y.ceil() as i32;
    Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}

/// 去掉共线点，矩形选区就只剩 4 个角。
fn simplify_ring(ring: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let n = ring.len();
    if n < 3 {
        return ring.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let prev = ring[(i + n - 1) % n];
        let cur = ring[i];
        let next = ring[(i + 1) % n];
        let cross = (cur.0 - prev.0) * (next.1 - cur.1) - (cur.1 - prev.1) * (next.0 - cur.0);
        if cross != 0 {
            out.push(cur);
        }
    }
    if out.len() < 3 {
        ring.to_vec()
    } else {
        out
    }
}

// ---- 图像算法 ------------------------------------------------------------

/// 精确欧氏距离变换（Felzenszwalb & Huttenlocher, 两遍一维下包络）。
/// 输入 `cost`：源点为 0、其余 INF；输出平方距离。
fn distance_transform(cost: &[f64], w: usize, h: usize) -> Vec<f64> {
    let mut out = cost.to_vec();
    if w == 0 || h == 0 {
        return out;
    }
    let n = w.max(h);
    let mut f = vec![0.0f64; n];
    let mut d = vec![0.0f64; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];

    for x in 0..w {
        for y in 0..h {
            f[y] = out[y * w + x];
        }
        edt_1d(&f[..h], &mut d[..h], &mut v[..h], &mut z[..=h]);
        for y in 0..h {
            out[y * w + x] = d[y];
        }
    }
    for y in 0..h {
        f[..w].copy_from_slice(&out[y * w..y * w + w]);
        edt_1d(&f[..w], &mut d[..w], &mut v[..w], &mut z[..=w]);
        out[y * w..y * w + w].copy_from_slice(&d[..w]);
    }
    out
}

fn edt_1d(f: &[f64], d: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        loop {
            let p = v[k];
            let num = (f[q] + (q * q) as f64) - (f[p] + (p * p) as f64);
            let den = 2.0 * q as f64 - 2.0 * p as f64;
            let s = num / den;
            if s <= z[k] {
                // z[0] 是 -inf，s 有限时不会走到 k==0 的死循环。
                k -= 1;
            } else {
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f64::INFINITY;
                break;
            }
        }
    }
    let mut k = 0;
    for q in 0..n {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let dq = q as f64 - v[k] as f64;
        d[q] = dq * dq + f[v[k]];
    }
}

/// 距离变换里代表"无穷远"的成本。**不能**用 f64::INFINITY：两个无穷相减
/// 得到 NaN，会顺着下包络把整张图算成垃圾。
const FAR: f64 = 1.0e18;

/// 三遍盒式模糊 ≈ 高斯，带一圈 padding 后裁回原尺寸。
///
/// `replicate` 决定 padding 怎么填：
/// - `true`（平滑）：复制边缘 —— 包围盒贴边的那一面不该被啃掉；
/// - `false`（羽化）：留空 —— 过渡带必须能淡出到 0，否则羽化看着没生效。
fn blur3_padded(src: &[u8], w: usize, h: usize, r: usize, pad: usize, replicate: bool) -> Vec<f32> {
    let pw = w + 2 * pad;
    let ph = h + 2 * pad;
    if w == 0 || h == 0 || r == 0 {
        return src.iter().map(|&a| a as f32).collect();
    }
    let mut a = vec![0f32; pw * ph];
    for y in 0..ph {
        let sy = (y as i32 - pad as i32).clamp(0, h as i32 - 1) as usize;
        for x in 0..pw {
            let sx = (x as i32 - pad as i32).clamp(0, w as i32 - 1) as usize;
            let inside_src = x >= pad && x < pad + w && y >= pad && y < pad + h;
            if inside_src || replicate {
                a[y * pw + x] = src[sy * w + sx] as f32;
            }
        }
    }
    let mut tmp = vec![0f32; pw * ph];
    for _ in 0..3 {
        box_h(&a, &mut tmp, pw, ph, r);
        box_v(&tmp, &mut a, pw, ph, r);
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            out[y * w + x] = a[(y + pad) * pw + (x + pad)];
        }
    }
    out
}

fn box_h(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize) {
    let norm = 1.0 / (2 * r + 1) as f32;
    let last = w as i32 - 1;
    for y in 0..h {
        let row = y * w;
        let mut sum = 0.0f32;
        for k in 0..(2 * r + 1) as i32 {
            let i = (k - r as i32).clamp(0, last) as usize;
            sum += src[row + i];
        }
        for x in 0..w as i32 {
            dst[row + x as usize] = sum * norm;
            let add = (x + r as i32 + 1).clamp(0, last) as usize;
            let rem = (x - r as i32).clamp(0, last) as usize;
            sum += src[row + add] - src[row + rem];
        }
    }
}

fn box_v(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize) {
    let norm = 1.0 / (2 * r + 1) as f32;
    let last = h as i32 - 1;
    for x in 0..w {
        let mut sum = 0.0f32;
        for k in 0..(2 * r + 1) as i32 {
            let i = (k - r as i32).clamp(0, last) as usize;
            sum += src[i * w + x];
        }
        for y in 0..h as i32 {
            dst[y as usize * w + x] = sum * norm;
            let add = (y + r as i32 + 1).clamp(0, last) as usize;
            let rem = (y - r as i32).clamp(0, last) as usize;
            sum += src[add * w + x] - src[rem * w + x];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rect, Selection, Size};

    fn canvas(w: u32, h: u32) -> Size {
        Size::new(w, h)
    }

    #[test]
    fn rect_mask_matches_selection_contains() {
        let r = Rect::new(3, 4, 10, 7);
        let mask = SelectionMask::rect(r);
        let sel = Selection::Rect(r);
        for y in 0..20 {
            for x in 0..20 {
                let a = mask.contains(x as f32 + 0.5, y as f32 + 0.5);
                let b = sel.contains(x as f32 + 0.5, y as f32 + 0.5);
                assert_eq!(a, b, "mismatch at ({x},{y})");
            }
        }
        assert_eq!(mask.area(), 70);
        assert_eq!(mask.bounds, r);
    }

    #[test]
    fn ellipse_mask_excludes_corners() {
        let mask = SelectionMask::ellipse(Rect::new(0, 0, 64, 64));
        assert_eq!(mask.coverage_at(0, 0), 0);
        assert_eq!(mask.coverage_at(63, 63), 0);
        assert_eq!(mask.coverage_at(32, 32), 255);
        // 面积约为 π/4 的方框，上下各留 2% 余量。
        let a = mask.area() as f64;
        let full = 64.0 * 64.0;
        assert!(a / full > 0.74 && a / full < 0.80, "ratio {}", a / full);
    }

    #[test]
    fn polygon_scanline_matches_ray_cast() {
        // 凹多边形：能筛出"只按包围盒填充"的错误实现。
        let pts = vec![
            (2.0, 2.0),
            (18.0, 2.0),
            (18.0, 8.0),
            (8.0, 8.0),
            (8.0, 18.0),
            (2.0, 18.0),
        ];
        let mask = SelectionMask::polygon(&pts);
        let sel = Selection::Lasso(pts.clone());
        for y in 0..20 {
            for x in 0..20 {
                let a = mask.contains(x as f32 + 0.5, y as f32 + 0.5);
                let b = sel.contains(x as f32 + 0.5, y as f32 + 0.5);
                assert_eq!(a, b, "mismatch at ({x},{y})");
            }
        }
        // 凹口（12,12）不该被选中。
        assert!(!mask.contains(12.5, 12.5));
    }

    #[test]
    fn invert_twice_is_identity() {
        let mask = SelectionMask::ellipse(Rect::new(5, 5, 20, 12));
        let back = mask.invert(canvas(40, 40)).invert(canvas(40, 40));
        // 反选后 bounds 必然铺满画布，所以按覆盖度逐像素比。
        for y in 0..40 {
            for x in 0..40 {
                assert_eq!(
                    back.coverage_at(x, y),
                    mask.coverage_at(x, y),
                    "mismatch at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn invert_bounds_is_canvas_and_punches_hole() {
        let mask = SelectionMask::rect(Rect::new(4, 4, 8, 8));
        let inv = mask.invert(canvas(20, 16));
        assert_eq!(inv.bounds, Rect::new(0, 0, 20, 16));
        assert_eq!(inv.coverage_at(5, 5), 0);
        assert_eq!(inv.coverage_at(0, 0), 255);
        assert_eq!(inv.area(), 20 * 16 - 64);
    }

    #[test]
    fn border_ring_has_expected_width() {
        let mask = SelectionMask::rect(Rect::new(20, 20, 40, 40));
        let ring = mask.border(10);
        // 圆环以原边缘为中心：向内 5px、向外 5px。
        assert_eq!(ring.coverage_at(22, 30), 255); // 内侧 2px
        assert_eq!(ring.coverage_at(16, 30), 255); // 外侧 4px
        assert_eq!(ring.coverage_at(30, 30), 0); // 环内空心
        assert_eq!(ring.coverage_at(10, 30), 0); // 环外
        assert!(ring.bounds.width >= 48 && ring.bounds.width <= 52);
    }

    #[test]
    fn smooth_rounds_stair_steps() {
        // 阶梯边：只有左下半选中。
        let mut pts = Vec::new();
        for i in 0..10 {
            let s = i as f32 * 3.0;
            pts.push((s, s));
            pts.push((s + 3.0, s));
        }
        pts.push((30.0, 30.0));
        pts.push((0.0, 30.0));
        let mask = SelectionMask::polygon(&pts);
        let before = mask.area();
        let smooth = mask.smooth(6);
        let after = smooth.area();
        // 半径 6（≈ 一圈 12px 的圆角）对 3px 宽的锯齿是"重手"：锯齿尖被
        // 削掉，面积必然缩小，但不该整块消失或碎成几片。
        let ratio = after as f64 / before as f64;
        assert!(ratio > 0.45 && ratio < 1.0, "ratio {ratio}");
        // 仍然是一个整块（没有被阈值化啃出洞）。
        assert!(smooth.contains(10.5, 20.5));
        assert_eq!(smooth.outline(1).len(), 1, "平滑后不该碎成多块");
    }

    #[test]
    fn feather_edges_are_soft_and_center_is_solid() {
        let mask = SelectionMask::rect(Rect::new(10, 10, 40, 40));
        let f = mask.feathered(8);
        // 中心仍然完全不透明（40px 的选区比 8px 羽化大得多）。
        assert_eq!(f.coverage_at(30, 30), 255);
        let edge = f.coverage_at(10, 30);
        assert!(edge > 0 && edge < 255, "edge {edge}");
        // 羽化 0 = 原样。
        assert_eq!(mask.feathered(0).alpha, mask.alpha);
    }

    #[test]
    fn feather_larger_than_selection_does_not_panic() {
        let mask = SelectionMask::rect(Rect::new(4, 4, 3, 2));
        let f = mask.feathered(60);
        // 羽化半径远大于选区时，内容被抹平成极低覆盖度，但不该 panic、
        // 也不该改动轮廓（bounds 决定蚂蚁线位置）。
        assert_eq!(f.bounds, mask.bounds);
        assert!(f.alpha.iter().all(|&a| a < 128));
    }

    #[test]
    fn resample_scales_rect_and_stays_solid() {
        let m = SelectionMask::rect(Rect::new(0, 0, 10, 10));
        let big = m.resampled_to(Rect::new(20, 20, 40, 40));
        assert_eq!(big.bounds, Rect::new(20, 20, 40, 40));
        assert_eq!(big.coverage_at(40, 40), 255);
        // 四角像素的插值中心被 clamp 到边缘像素，所以放大后仍然是完整
        // 的 40×40，不会缺角。
        assert_eq!(big.area(), 40 * 40, "area {}", big.area());
        // 缩回去也不该出现空洞。
        let small = big.resampled_to(Rect::new(0, 0, 5, 5));
        assert_eq!(small.area(), 25, "area {}", small.area());
    }

    #[test]
    fn resample_keeps_feathered_edge_soft() {
        let m = SelectionMask::rect(Rect::new(0, 0, 40, 40)).feathered(10);
        let small = m.resampled_to(Rect::new(0, 0, 20, 20));
        let mids = (0..20)
            .flat_map(|y| (0..20).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let c = small.coverage_at(x, y);
                c > 10 && c < 245
            })
            .count();
        assert!(mids > 0, "羽化软边在重采样后变成了硬边");
    }

    #[test]
    fn resize_to_clips_to_canvas() {
        let mut st = SelectionState::new(SelectionMask::rect(Rect::new(10, 10, 20, 20)));
        st.resize_to(Rect::new(-10, -10, 40, 40), canvas(30, 30));
        let b = st.mask().bounds;
        assert!(b.x >= 0 && b.y >= 0, "{b:?}");
        assert!(b.right() <= 30 && b.bottom() <= 30, "{b:?}");
    }

    #[test]
    fn outline_of_rect_has_four_corners() {
        let mask = SelectionMask::rect(Rect::new(4, 6, 10, 8));
        let paths = mask.outline(1);
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].len(), 4);
        // 轮廓落在像素边界上：左上角 = (4,6)，右下角 = (14,14)。
        assert!(paths[0].contains(&(4.0, 6.0)));
        assert!(paths[0].contains(&(14.0, 14.0)));
    }

    #[test]
    fn outline_clamps_staggered_boundary_to_mask_bounds() {
        // step=2、宽 11 不是 2 的倍数：旧实现最右网格点 cx=gw=ceil(11/2)=6
        // 映射成 6*2=12，比真实右边界 11 多 1px。526% 高倍缩放下蚂蚁线
        // 比选区/蓝点外扩约 5px（用户报「奇数宽度选区虚线偏一圈」）。
        let mask = SelectionMask::rect(Rect::new(0, 0, 11, 24));
        let paths = mask.outline(2);
        assert_eq!(paths.len(), 1);
        let max_x = paths[0]
            .iter()
            .map(|p| p.0)
            .fold(f32::NEG_INFINITY, f32::max);
        let max_y = paths[0]
            .iter()
            .map(|p| p.1)
            .fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(max_x, 11.0, "右边界必须 clamp 到真实宽 11，不能是 12");
        assert_eq!(max_y, 24.0);
        // 偶数宽高（step 整数倍）不受影响。
        let even = SelectionMask::rect(Rect::new(0, 0, 10, 24));
        let ep = even.outline(2);
        assert!(ep[0].iter().all(|p| p.0 <= 10.0));
    }

    #[test]
    fn outline_of_inverted_selection_has_two_rings() {
        let mask = SelectionMask::rect(Rect::new(4, 4, 8, 8));
        let inv = mask.invert(canvas(20, 20));
        let paths = inv.outline(1);
        assert_eq!(paths.len(), 2, "outer canvas edge + hole");
    }

    #[test]
    fn outline_respects_step_and_stays_closed() {
        let mask = SelectionMask::ellipse(Rect::new(0, 0, 200, 120));
        let paths = mask.outline(4);
        assert_eq!(paths.len(), 1);
        assert!(paths[0].len() > 8);
        // 每一步都紧贴格子边界（坐标是 step 的整数倍）。
        for p in &paths[0] {
            assert_eq!(p.0 % 4.0, 0.0);
            assert_eq!(p.1 % 4.0, 0.0);
        }
    }

    #[test]
    fn union_intersect_subtract_behave() {
        let a = SelectionMask::rect(Rect::new(0, 0, 10, 10));
        let b = SelectionMask::rect(Rect::new(5, 5, 10, 10));
        assert_eq!(a.union(&b).area(), 175);
        assert_eq!(a.intersect(&b).area(), 25);
        assert_eq!(a.subtract(&b).area(), 75);
    }

    /// 布尔运算后 bounds 必须收紧到真实内容：QML 的尺寸徽标只读 bounds
    ///（蚂蚁线走 alpha），不收紧就会报出「两框并集」的错误尺寸。
    #[test]
    fn boolean_ops_tighten_bounds() {
        let a = SelectionMask::rect(Rect::new(0, 0, 10, 10));
        // 完全不重叠的框：减选后 a 原样，bounds 不能膨胀成两框并集。
        let far = SelectionMask::rect(Rect::new(20, 20, 10, 10));
        assert_eq!(a.subtract(&far).bounds, Rect::new(0, 0, 10, 10));
        assert_eq!(a.union(&far).bounds, Rect::new(0, 0, 30, 30));
        // 交集为空 → 整个选区消失。
        assert!(a.intersect(&far).is_empty());
        // 减选削掉右下角一步：bounds 跟着缩。
        let corner = SelectionMask::rect(Rect::new(5, 5, 10, 10));
        let cut = a.subtract(&corner);
        assert_eq!(cut.area(), 75);
        assert_eq!(cut.bounds, Rect::new(0, 0, 10, 10));
    }

    #[test]
    fn clipping_to_canvas_trims_outside_parts() {
        let mask = SelectionMask::rect(Rect::new(-5, -5, 20, 20));
        let clipped = mask.clipped(canvas(10, 10));
        assert_eq!(clipped.bounds, Rect::new(0, 0, 10, 10));
        assert_eq!(clipped.area(), 100);
    }

    #[test]
    fn smooth_rounds_rect_corners_but_keeps_edges() {
        let mask = SelectionMask::rect(Rect::new(20, 20, 200, 200));
        let s = mask.smooth(20);
        // 四角磨圆：角上的像素不再是选中态（复制边缘填充时这里恒为 255，
        // 也就是"平滑完全没效果"的老 bug）。
        assert_eq!(s.coverage_at(20, 20), 0, "左上角没变圆");
        assert_eq!(s.coverage_at(219, 219), 0, "右下角没变圆");
        // 直边不缩：边中点的像素中心仍在 50% 线内侧。
        assert_eq!(s.coverage_at(20, 120), 255, "左边被啃掉了");
        assert_eq!(s.coverage_at(120, 20), 255, "上边被啃掉了");
        assert_eq!(s.coverage_at(120, 120), 255, "内部不该有洞");
        // 面积略减（四角），但不该塌掉。
        let ratio = s.area() as f64 / mask.area() as f64;
        assert!(ratio > 0.90 && ratio < 1.0, "ratio {ratio}");
    }

    #[test]
    fn smooth_turns_four_corner_outline_into_a_rounded_ring() {
        let mask = SelectionMask::rect(Rect::new(0, 0, 60, 60));
        assert_eq!(mask.outline(1)[0].len(), 4, "矩形本该只有 4 个角");
        let after = mask.smooth(10).outline(1);
        assert_eq!(after.len(), 1);
        // 圆角后每一级台阶都是一个点，肯定远多于 4 个。
        assert!(after[0].len() > 8, "平滑后轮廓点数 {}", after[0].len());
    }

    #[test]
    fn smooth_never_erases_a_thin_selection() {
        // 1px 高的长条：半径 30 的模糊后整条都会低于阈值，但对用户来说
        // "平滑把选区弄没了"是不可接受的，必须退回原样。
        let mask = SelectionMask::rect(Rect::new(0, 10, 40, 1));
        let s = mask.smooth(30);
        assert!(!s.is_empty());
        assert_eq!(s.area(), mask.area());
    }

    #[test]
    fn state_applies_ops_from_base_without_stacking() {
        let mut st = SelectionState::new(SelectionMask::rect(Rect::new(10, 10, 40, 40)));
        let plain = st.mask().area();
        st.set_border(10);
        let once = st.mask().area();
        st.set_border(10); // 同一个值再来一次：不能叠加
        assert_eq!(st.mask().area(), once);
        // 40×40 的框 + 宽 10 的环 = 50² - 30² = 1600。
        assert!(once > 1400 && once < 1800, "ring area {once}");
        st.set_border(0);
        assert_eq!(st.mask().area(), plain);
    }

    #[test]
    fn mask_flip_mirrors_coverage_without_moving_bounds() {
        // 左两列选中、右两列空 —— 镜像后应当正好反过来。
        let mut m = SelectionMask::rect(Rect::new(3, 5, 4, 2));
        for y in 0..2 {
            for x in 2..4 {
                m.alpha[y * 4 + x] = 0;
            }
        }
        let f = m.flip_horizontal();
        assert_eq!(f.bounds, m.bounds);
        assert_eq!(f.coverage_at(3, 5), 0);
        assert_eq!(f.coverage_at(5, 5), 255);
        assert_eq!(f.coverage_at(6, 6), 255);
        // 翻两次回到原样。
        assert_eq!(f.flip_horizontal().alpha, m.alpha);

        let v = m.flip_vertical();
        // 上下相同的数据翻完还是同一张（每行内容一致），只验证形状没变。
        assert_eq!(v.bounds, m.bounds);
        assert_eq!(v.alpha.len(), m.alpha.len());
    }

    #[test]
    fn state_flip_keeps_ops_and_swaps_geometry() {
        let mut mask = SelectionMask::rect(Rect::new(0, 0, 4, 2));
        for y in 0..2 {
            for x in 2..4 {
                mask.alpha[y * 4 + x] = 0;
            }
        }
        let mut st = SelectionState::new(mask);
        st.set_feather(7);
        st.flip_horizontal();
        // 参数不因镜像丢失（羽化仍在）。
        assert_eq!(st.ops.feather, 7);
        assert_eq!(st.mask().coverage_at(0, 0), 0);
        assert_eq!(st.mask().coverage_at(3, 0), 255);
        assert_eq!(st.mask().bounds, Rect::new(0, 0, 4, 2));
    }

    #[test]
    fn state_feather_does_not_change_outline_mask() {
        let mut st = SelectionState::new(SelectionMask::rect(Rect::new(0, 0, 20, 20)));
        let outline_area = st.mask().area();
        st.set_feather(8);
        assert_eq!(st.mask().area(), outline_area);
        // 但真正消费的 effective 变了。
        assert!(st.effective().alpha.iter().any(|&a| a > 0 && a < 255));
    }

    #[test]
    fn new_selection_resets_ops() {
        let mut st = SelectionState::new(SelectionMask::rect(Rect::new(0, 0, 20, 20)));
        st.set_feather(12);
        st.set_base(SelectionMask::rect(Rect::new(5, 5, 10, 10)));
        assert_eq!(st.ops.feather, 0);
    }

    #[test]
    fn new_with_ops_keeps_the_remembered_parameters() {
        // 「记住上次的边界/平滑/羽化」：新选区直接带着参数出生，不需要
        // 先 new 再 set_ops（那样会 recompute 两遍，大选区会卡一下）。
        let ops = SelOps {
            border: 0,
            smooth: 6,
            feather: 4,
        };
        let st = SelectionState::new_with_ops(SelectionMask::rect(Rect::new(10, 10, 80, 60)), ops);
        assert_eq!(st.ops, ops);
        // 平滑真的生效了：四角被磨掉，面积比裸矩形小。
        let plain = SelectionState::new(SelectionMask::rect(Rect::new(10, 10, 80, 60)));
        assert!(st.mask().area() < plain.mask().area());
        // 羽化只影响软边，轮廓不动。
        assert_eq!(st.mask().bounds, plain.mask().bounds);
    }

    #[test]
    fn invert_uses_visible_ring_and_does_not_add_a_second_border() {
        // 40×40 的框 + 宽 10 的边界 → 一圈 10px 环带。
        let canvas = Size::new(100, 100);
        let mut st = SelectionState::new(SelectionMask::rect(Rect::new(20, 20, 40, 40)));
        st.set_border(10);
        let ring_area = st.mask().area();

        let inv = st.inverted(canvas);
        // 反选结果的轮廓就是环带的补集：参数不该再套一遍。
        assert_eq!(inv.ops.border, 0);
        assert_eq!(inv.ops.smooth, 0);
        // 补集面积 = 画布 - 环带（这里就是 PS 的"环带外全选中"）。
        assert_eq!(inv.mask().area(), 100 * 100 - ring_area, "ring {ring_area}");
        // 环带本身没被选中，环带外侧和框内部都选中。
        // 边界 10 = 总宽 10 的环（内外各 5）：x=16 在环内，x=10 已在环外。
        assert_eq!(inv.mask().coverage_at(16, 50), 0, "ring stays unselected");
        assert_eq!(inv.mask().coverage_at(10, 50), 255, "outside of ring");
        assert_eq!(inv.mask().coverage_at(50, 50), 255, "inside of frame");
        // 没被二次环带蚕食：环带外一像素处就是全选。
        assert_eq!(inv.mask().coverage_at(9, 20), 255);

        // 再反选一次回到原环带（边界参数已归零，不会继续膨胀）。
        let back = inv.inverted(canvas);
        assert_eq!(back.mask().area(), ring_area);
    }

    #[test]
    fn derived_from_selection_drops_baked_border_but_keeps_feather() {
        // 布尔运算 / 全选的产物：边界、平滑已烘焙进 base，只剩羽化继承。
        let ops = SelOps {
            border: 8,
            smooth: 4,
            feather: 6,
        };
        let base = SelectionMask::rect(Rect::new(10, 10, 40, 40));
        let st = SelectionState::derived(base.clone(), &ops);
        assert_eq!(st.ops.border, 0);
        assert_eq!(st.ops.smooth, 0);
        assert_eq!(st.ops.feather, 6);
        // 轮廓就是传进来的 base，没有被再次环带化。
        assert_eq!(st.mask().area(), base.area());
        assert_eq!(st.mask().bounds, base.bounds);
    }

    #[test]
    fn invert_keeps_feather_only() {
        let canvas = Size::new(60, 60);
        let mut st = SelectionState::new(SelectionMask::rect(Rect::new(10, 10, 40, 40)));
        st.set_border(4);
        st.set_feather(6);
        let inv = st.inverted(canvas);
        assert_eq!(inv.ops.feather, 6);
        assert!(inv.effective().alpha.iter().any(|&a| a > 0 && a < 255));
    }

    // ---- 魔术棒 ----------------------------------------------------------

    /// 20×20 画布：左半红、右半蓝，另外在蓝区中间放一块 4×4 的红色孤岛。
    fn wand_fixture() -> (Size, Vec<[u8; 4]>) {
        let size = Size::new(20, 20);
        let mut px = vec![[0u8, 0, 255, 255]; 400];
        for y in 0..20 {
            for x in 0..10 {
                px[y * 20 + x] = [255, 0, 0, 255];
            }
        }
        for y in 12..16 {
            for x in 14..18 {
                px[y * 20 + x] = [255, 0, 0, 255];
            }
        }
        (size, px)
    }

    fn wand_of(
        size: Size,
        px: &[[u8; 4]],
        seed: (i32, i32),
        tol: u8,
        contiguous: bool,
    ) -> SelectionMask {
        SelectionMask::magic_wand(
            size,
            seed,
            WandOptions {
                tolerance: tol,
                contiguous,
            },
            |x, y| px[y as usize * size.width as usize + x as usize],
        )
    }

    #[test]
    fn wand_contiguous_stops_at_color_edge() {
        let (size, px) = wand_fixture();
        let mask = wand_of(size, &px, (2, 2), 0, true);
        // 左半 10×20 全中，孤岛不连过来。
        assert_eq!(mask.area(), 200);
        assert_eq!(mask.bounds, Rect::new(0, 0, 10, 20));
        assert_eq!(mask.coverage_at(15, 13), 0);
    }

    #[test]
    fn wand_non_contiguous_collects_every_match() {
        let (size, px) = wand_fixture();
        let mask = wand_of(size, &px, (2, 2), 0, false);
        // 左半 200 + 孤岛 16。
        assert_eq!(mask.area(), 216);
        assert_eq!(mask.coverage_at(15, 13), 255);
        // 包围盒盖住两者。
        assert_eq!(mask.bounds, Rect::new(0, 0, 18, 20));
    }

    #[test]
    fn wand_tolerance_is_per_channel_max_diff() {
        let size = Size::new(8, 4);
        // 8 级灰度阶梯，从 0 起选：容差 40 应该只吃到 40。
        let px: Vec<[u8; 4]> = (0..32)
            .map(|i| {
                let v = ((i % 8) * 40) as u8;
                [v, v, v, 255]
            })
            .collect();
        let m0 = wand_of(size, &px, (0, 0), 0, true);
        assert_eq!(m0.bounds.width, 1);
        let m1 = wand_of(size, &px, (0, 0), 40, true);
        assert_eq!(m1.bounds.width, 2, "容差含边界（<=）");
        let m2 = wand_of(size, &px, (0, 0), 255, true);
        assert_eq!(m2.area(), 32);
    }

    #[test]
    fn wand_transparent_seed_matches_all_transparent_pixels() {
        let size = Size::new(6, 6);
        // 一半全透明（RGB 残留不同），另一半不透明白。
        let px: Vec<[u8; 4]> = (0..36)
            .map(|i| {
                if i % 6 < 3 {
                    [i as u8, 7, 9, 0]
                } else {
                    [255, 255, 255, 255]
                }
            })
            .collect();
        let mask = wand_of(size, &px, (0, 0), 0, false);
        assert_eq!(mask.area(), 18);
    }

    #[test]
    fn wand_seed_outside_canvas_is_empty() {
        let (size, px) = wand_fixture();
        assert!(wand_of(size, &px, (-1, 3), 32, true).is_empty());
        assert!(wand_of(size, &px, (20, 3), 32, true).is_empty());
    }

    // ---- 快速选择 --------------------------------------------------------

    /// 40×40：左半纯红、右半纯蓝，中间一条竖直硬边界。
    fn qs_fixture() -> (Size, Vec<[u8; 4]>) {
        let size = Size::new(40, 40);
        let mut px = vec![[0u8, 0, 255, 255]; 1600];
        for y in 0..40 {
            for x in 0..20 {
                px[y * 40 + x] = [255, 0, 0, 255];
            }
        }
        (size, px)
    }

    fn qs_of(
        size: Size,
        px: &[[u8; 4]],
        pen: &[(f32, f32)],
        radius: u32,
        opts: QuickSelectOptions,
    ) -> SelectionMask {
        SelectionMask::quick_select(size, pen, radius, opts, |x, y| {
            px[y as usize * size.width as usize + x as usize]
        })
    }

    #[test]
    fn quick_select_spreads_over_uniform_area_but_not_across_edge() {
        let (size, px) = qs_fixture();
        let opts = QuickSelectOptions {
            tolerance: 10,
            edge: 40,
            grow: 200,
        };
        // 笔迹是左红区中间的一个点，半径 3。
        let mask = qs_of(size, &px, &[(10.0, 20.0)], 3, opts);
        // 整个左半都被吃下来，蓝色那边一个像素都没碰。
        assert_eq!(mask.area(), 800);
        assert_eq!(mask.bounds, Rect::new(0, 0, 20, 40));
        assert_eq!(mask.coverage_at(25, 20), 0);
        assert_eq!(mask.coverage_at(19, 20), 255);
    }

    #[test]
    fn quick_select_grow_limits_how_far_it_spreads() {
        let (size, px) = qs_fixture();
        let short = qs_of(
            size,
            &px,
            &[(10.0, 20.0)],
            2,
            QuickSelectOptions {
                tolerance: 10,
                edge: 40,
                grow: 2,
            },
        );
        let far = qs_of(
            size,
            &px,
            &[(10.0, 20.0)],
            2,
            QuickSelectOptions {
                tolerance: 10,
                edge: 40,
                grow: 200,
            },
        );
        assert_eq!(far.area(), 800);
        // grow=2 只能长出笔迹外两圈，远小于整块红区。
        assert!(
            short.area() > 0 && short.area() < 200,
            "area={}",
            short.area()
        );
        assert!(short.bounds.width < 20);
    }

    #[test]
    fn quick_select_tolerance_decides_gradient_breadth() {
        // 横向灰度渐变，每列 +6。边缘保护挡不住渐变（每步只差 6），
        // 所以能扩多宽完全由容差决定。
        let size = Size::new(40, 40);
        let mut px = vec![[0u8, 0, 0, 255]; 1600];
        for y in 0..40 {
            for x in 0..40 {
                let v = (x * 6) as u8;
                px[y * 40 + x] = [v, v, v, 255];
            }
        }
        let narrow = qs_of(
            size,
            &px,
            &[(20.0, 20.0)],
            2,
            QuickSelectOptions {
                tolerance: 8,
                edge: 0,
                grow: 200,
            },
        );
        let wide = qs_of(
            size,
            &px,
            &[(20.0, 20.0)],
            2,
            QuickSelectOptions {
                tolerance: 48,
                edge: 0,
                grow: 200,
            },
        );
        assert!(
            narrow.bounds.width < wide.bounds.width,
            "narrow={} wide={}",
            narrow.bounds.width,
            wide.bounds.width
        );
        assert!(wide.bounds.width >= 10, "wide={}", wide.bounds.width);
    }

    #[test]
    fn quick_select_grow_reaches_whole_uniform_canvas() {
        // 纯色画布 + grow 足够大 → 整张图都被选中。
        // 这条踩过坑：泛洪用栈（DFS）时，depth 记的是「绕行了多少步」而不是
        // 离笔迹的距离，蛇形走几十个像素就把 grow 吃满，扩散会停在中途；
        // 换成 BFS（队列）后 depth 才等于曼哈顿距离。
        let size = Size::new(200, 100);
        let px = vec![[255u8, 0, 0, 255]; 20000];
        let mask = qs_of(
            size,
            &px,
            &[(100.0, 50.0)],
            8,
            QuickSelectOptions {
                tolerance: 10,
                edge: 20,
                grow: 200,
            },
        );
        assert_eq!(mask.area(), 20000);
        assert_eq!(mask.bounds, Rect::new(0, 0, 200, 100));
    }

    #[test]
    fn quick_select_empty_pen_is_empty() {
        let (size, px) = qs_fixture();
        let mask = qs_of(size, &px, &[], 3, QuickSelectOptions::default());
        assert!(mask.is_empty());
    }

    #[test]
    fn quick_select_pen_on_transparent_area_returns_pen_itself() {
        let size = Size::new(20, 20);
        let px = vec![[0u8, 0, 0, 0]; 400];
        let mask = qs_of(size, &px, &[(10.0, 10.0)], 2, QuickSelectOptions::default());
        // 没有颜色可扩散 → 就是笔迹那块圆盘，不会长成整张画布。
        assert!(mask.area() > 0 && mask.area() < 100, "area={}", mask.area());
    }
}
