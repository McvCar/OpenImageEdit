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

/// 单个图层的最终像素：位图/标记平面 + 蒙版 +（基底在集合内时）剪贴。
/// 不透明度与可见性留在 prefab，不进 PNG。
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
    if mask.is_none() && !clip {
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
        pixel.0[3] = alpha.round().clamp(0.0, 255.0) as u8;
    }
    image
}

/// 整组烘焙：组内可见层按 z 序合成到透明底，裁到组 bbox（bbox 外透明）。
/// 返回 (图像, 是否没有可见层)。
fn bake_group(doc: &Document, node: &ExportNode) -> (RgbaImage, bool) {
    let visible: Vec<usize> = node
        .member_indices
        .iter()
        .copied()
        .filter(|&i| doc.layers.get(i).map(|l| l.visible).unwrap_or(false))
        .collect();
    let width = node.bbox.width;
    let height = node.bbox.height;
    let mut out = RgbaImage::new(width, height);
    if visible.is_empty() || width == 0 || height == 0 {
        return (out, visible.is_empty());
    }
    let flat = doc.flatten_subset(&visible, node.group_id);
    let canvas_h = doc.canvas.height as i32;
    let left = node.bbox.x;
    let top = canvas_h - (node.bbox.y + height as i32);
    copy_region(&mut out, &flat, left, top);
    (out, false)
}

/// 把 `src` 的 `(left, top)` 处（画布左上原点）对齐到 `dst` 的 `(0,0)`，
/// 只拷贝落在目标范围内的部分；目标外保持透明。
fn copy_region(dst: &mut RgbaImage, src: &RgbaImage, left: i32, top: i32) {
    let dst_w = dst.width() as i32;
    let dst_h = dst.height() as i32;
    let src_w = src.width() as i32;
    let src_h = src.height() as i32;
    let dst_x = left.max(0);
    let dst_y = top.max(0);
    let src_x = (-left).max(0);
    let src_y = (-top).max(0);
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
