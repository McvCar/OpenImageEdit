//! 图层烘焙：蒙版 / 剪贴乘进 alpha，整组烘焙图，PNG 编码与原子写。

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use decode::{encode, Format};
use editcore::Document;
use image::RgbaImage;

use super::collect::{image_total, ExportModel, ExportNode, NodeKind};
use super::ExportError;
use crate::bridge::atomic_write;

/// 写完全部图层 PNG 与（可选）整组烘焙图；每张图都是一个原子写。
pub fn write_images(
    doc: &Document,
    model: &mut ExportModel,
    quality: u8,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u32, u32),
) -> Result<(), ExportError> {
    let out = model.options.output_dir.clone();
    let total = image_total(model);
    let mut done = 0u32;
    let mut warnings = Vec::new();
    let included: HashSet<usize> = collect_indices(&model.nodes);
    write_nodes(
        doc,
        &mut model.nodes,
        &included,
        &out,
        quality,
        cancel,
        &mut done,
        total,
        progress,
        &mut warnings,
    )?;
    model.warnings.extend(warnings);
    Ok(())
}

fn collect_indices(nodes: &[ExportNode]) -> HashSet<usize> {
    let mut out = HashSet::new();
    fn walk(nodes: &[ExportNode], out: &mut HashSet<usize>) {
        for node in nodes {
            if let Some(index) = node.layer_index {
                out.insert(index);
            }
            walk(&node.children, out);
        }
    }
    walk(nodes, &mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn write_nodes(
    doc: &Document,
    nodes: &mut [ExportNode],
    included: &HashSet<usize>,
    out: &Path,
    quality: u8,
    cancel: &AtomicBool,
    done: &mut u32,
    total: u32,
    progress: &mut dyn FnMut(u32, u32),
    warnings: &mut Vec<String>,
) -> Result<(), ExportError> {
    for node in nodes.iter_mut() {
        match node.kind {
            NodeKind::Layer => {
                let Some(index) = node.layer_index else {
                    continue;
                };
                let Some(rel) = node.file_rel.clone() else {
                    continue;
                };
                let image = bake_layer(doc, index, node, included);
                node.png_size = Some(image.dimensions());
                write_png(&out.join(rel.replace('\\', "/")), &image, quality)?;
                tick(cancel, done, total, progress)?;
            }
            NodeKind::Group => {
                if let Some(rel) = node.baked_rel.clone() {
                    let (image, empty) = bake_group(doc, node);
                    if empty {
                        warnings.push(format!("组「{}」的烘焙图为空", node.name));
                    }
                    node.baked_size = Some(image.dimensions());
                    write_png(&out.join(rel.replace('\\', "/")), &image, quality)?;
                    tick(cancel, done, total, progress)?;
                }
                write_nodes(
                    doc,
                    &mut node.children,
                    included,
                    out,
                    quality,
                    cancel,
                    done,
                    total,
                    progress,
                    warnings,
                )?;
            }
        }
    }
    Ok(())
}

fn tick(
    cancel: &AtomicBool,
    done: &mut u32,
    total: u32,
    progress: &mut dyn FnMut(u32, u32),
) -> Result<(), ExportError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ExportError::Cancelled);
    }
    *done += 1;
    progress(*done, total);
    Ok(())
}

/// 单个图层的最终像素：位图/标记平面 + 蒙版 +（基底在集合内时）剪贴 + **自身不透明度**。
/// 不透明度烘进 alpha，prefab / 清单里该节点的透明度因此写成 100%，
/// 避免引擎再乘一次导致双重变淡。可见性仍留在 prefab（导出的素材本身
/// 不应被藏层影响）。
fn bake_layer(
    doc: &Document,
    index: usize,
    node: &ExportNode,
    included: &HashSet<usize>,
) -> RgbaImage {
    let layer = &doc.layers[index];
    let (mut image, offset) = layer.plane();
    let mask = layer.mask.as_ref();
    let clip = layer.clipping && node.clip_baked && included.contains(&index);
    let opacity = layer.opacity.clamp(0.0, 1.0);
    if mask.is_none() && !clip && opacity >= 0.999 {
        return image;
    }
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let cx = offset.0 + x as i32;
        let cy = offset.1 + y as i32;
        let mut alpha = pixel.0[3] as f32;
        if let Some(mask) = mask {
            alpha *= mask.coverage(cx, cy);
        }
        if clip {
            alpha *= doc.clip_coverage_at(index, cx, cy);
        }
        alpha *= opacity;
        pixel.0[3] = alpha.round().clamp(0.0, 255.0) as u8;
    }
    image
}

/// 整组烘焙：组内成员按 z 序合成到透明底，裁到组 bbox（bbox 外透明）。
///
/// 可见性语义（用户定稿）：
/// * **组自身的隐藏不参与烘焙** —— 否则 PSD 里临时收起的组会导出整张透明图，
///   作为引擎素材直接失效；
/// * **组内自身被隐藏的子节点仍然跳过**，不烘进这张组图。
///
/// `layer_display_visible` 正好区分这两种情况：它把「因祖先组隐藏而被折叠成
/// false」的成员还原成各自的可见意愿，自己关掉眼睛的保持 false。合成时再
/// `force_visible=true`，让被还原的成员真正画出来。
fn bake_group(doc: &Document, node: &ExportNode) -> (RgbaImage, bool) {
    let members: Vec<usize> = node
        .member_indices
        .iter()
        .copied()
        .filter(|&i| doc.layers.get(i).is_some() && doc.layer_display_visible(i))
        .collect();
    let width = node.bbox.width;
    let height = node.bbox.height;
    let mut out = RgbaImage::new(width, height);
    if members.is_empty() || width == 0 || height == 0 {
        return (out, members.is_empty());
    }
    let flat = doc.flatten_subset(&members, node.group_id, true);
    let canvas_h = doc.canvas.height as i32;
    let left = node.bbox.x;
    let top = canvas_h - (node.bbox.y + height as i32);
    copy_region(&mut out, &flat, left, top);
    (out, false)
}

/// 从 `src`（整张画布，左上原点）的 `(left, top)` 处裁出 `dst` 大小的一块，
/// 对齐到 `dst` 的 `(0,0)`；`left/top` 可能为负（bbox 越过画布左上），
/// 此时源起点钳到 0，目标起点相应顺延。范围外保持透明。
fn copy_region(dst: &mut RgbaImage, src: &RgbaImage, left: i32, top: i32) {
    let dst_w = dst.width() as i32;
    let dst_h = dst.height() as i32;
    let src_w = src.width() as i32;
    let src_h = src.height() as i32;
    let src_x = left.max(0);
    let src_y = top.max(0);
    let dst_x = (-left).max(0);
    let dst_y = (-top).max(0);
    let w = (dst_w - dst_x).min(src_w - src_x).max(0);
    let h = (dst_h - dst_y).min(src_h - src_y).max(0);
    for y in 0..h {
        for x in 0..w {
            let pixel = *src.get_pixel((src_x + x) as u32, (src_y + y) as u32);
            dst.put_pixel((dst_x + x) as u32, (dst_y + y) as u32, pixel);
        }
    }
}

fn write_png(path: &Path, image: &RgbaImage, quality: u8) -> Result<(), ExportError> {
    let bytes = encode(image, Format::Png, quality)
        .map_err(|e| format!("PNG 编码失败（{}）：{e}", path.display()))?;
    atomic_write(path, &bytes)
        .map_err(|e| format!("写入 PNG 失败（{}）：{e}", path.display()))?;
    Ok(())
}
