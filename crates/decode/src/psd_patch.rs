//! 字节级补丁保存：把**没改动过**的层按原文件的字节搬回去。
//!
//! 为什么需要它
//! ------------
//! 我们的画布是「烘焙式」的：读取时把图层样式、调整层、矢量路径都算进了像素，
//! 文字/智能对象被栅格化。整份重编码只能写出烘焙后的结果，于是保存会丢掉
//! 图层样式（lfx2）、调整层、文字可编辑性、画布外像素 —— 真实稿里是
//! 340 个样式 / 74 个调整层 / 93 个文字层。
//!
//! 但用户实际做的往往只是「挪一个层 / 改个显隐」。这类改动只动少数几条记录，
//! 其余记录（含它们的样式块、调整参数、文字描述符、智能对象引用）完全可以
//! 原样复制。所以这里只解析**记录在文件里的位置**，写回时：
//!
//!   - 没动过的记录 → 记录字节 + 通道数据逐字节复制；
//!   - 只改了矩形/不透明度/显隐/混合/剪贴 → 复制通道数据，就地改 4 个定长字段；
//!   - 像素/尺寸/名字/蒙版变了 → 该条记录用正常编码器重建（只损失这一层的样式）；
//!   - 结构变了（增删层、改组）→ 由调用方回退到整份重编码。
//!
//! 偏移不缓存：保存时用**当前磁盘文件**重新解析一遍，因此文件被外部改过也
//! 不会写出错位数据（记录数/结构对不上就回退）。

use std::ops::Range;

/// 一条图层记录在文件里的位置与头部字段。
#[derive(Debug, Clone)]
pub struct RecordInfo {
    /// 记录本身（rect 起、附加信息尾）的字节范围。
    pub span: Range<usize>,
    /// 图层矩形，文件原值（bottom/right 是**边界**，与我们的编码器一致）。
    pub rect: (i32, i32, i32, i32),
    pub opacity: u8,
    pub clipping: bool,
    pub flags: u8,
    /// 混合模式 4 字节键。
    pub blend: [u8; 4],
    /// 记录里存的名字（优先 `luni`，否则 Pascal）。
    pub name: String,
    /// 分组分隔记录（`lsct`）。
    pub divider: bool,
    /// 带图层蒙版（蒙版块长度 >= 20）。
    pub has_mask: bool,
    /// 通道数据在文件里的范围，按声明顺序。
    pub channels: Vec<(i16, Range<usize>)>,
}

/// 记录头部的定长字段偏移（相对记录起点），供「就地改字段」用。
#[derive(Debug, Clone, Copy)]
pub struct HeadOffsets {
    pub blend: usize,
    pub opacity: usize,
    pub clipping: usize,
    pub flags: usize,
}

impl RecordInfo {
    pub fn head_offsets(&self, bytes: &[u8]) -> Option<HeadOffsets> {
        let s = self.span.start;
        if s + 18 > bytes.len() {
            return None;
        }
        let nch = u16::from_be_bytes([bytes[s + 16], bytes[s + 17]]) as usize;
        let blend = s + 22 + 6 * nch; // 18 + 6n 是 '8BIM'，键在其后 4 字节
        if blend + 6 > self.span.end {
            return None;
        }
        Some(HeadOffsets {
            blend,
            opacity: blend + 4,
            clipping: blend + 5,
            flags: blend + 6,
        })
    }

    /// 图层宽高（矩形是边界约定，宽 = right - left）。
    pub fn size(&self) -> (i32, i32) {
        (
            self.rect.3 - self.rect.1,
            self.rect.2 - self.rect.0,
        )
    }
}

/// 整份 PSD 里我们需要的定位信息。
#[derive(Debug, Clone)]
pub struct PatchInfo {
    pub header: [u8; 26],
    pub depth: u16,
    pub mode: u16,
    pub width: u32,
    pub height: u32,
    /// Color Mode Data 段（含自身 4 字节长度）。
    pub color_mode: Range<usize>,
    /// Image Resources 段（含自身 4 字节长度）。
    pub resources: Range<usize>,
    pub records: Vec<RecordInfo>,
    /// 通道数据之后到 Layer & Mask 段末尾（Global Layer Mask Info + 附加信息）。
    pub tail: Range<usize>,
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    b.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn i16_at(b: &[u8], o: usize) -> Option<i16> {
    u16_at(b, o).map(|v| v as i16)
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    b.get(o..o + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn i32_at(b: &[u8], o: usize) -> Option<i32> {
    u32_at(b, o).map(|v| v as i32)
}

/// 解析一份 PSD 的记录/通道定位信息。任何不一致都返回 `None`（调用方回退）。
pub fn parse(bytes: &[u8]) -> Option<PatchInfo> {
    if bytes.len() < 26 || &bytes[0..4] != b"8BPS" {
        return None;
    }
    let mut header = [0u8; 26];
    header.copy_from_slice(&bytes[0..26]);
    let depth = u16_at(bytes, 22)?;
    let mode = u16_at(bytes, 24)?;
    let height = u32_at(bytes, 14)?;
    let width = u32_at(bytes, 18)?;

    let mut o = 26usize;
    let cm_len = u32_at(bytes, o)? as usize;
    let color_mode = o..o + 4 + cm_len;
    o = color_mode.end;
    let res_len = u32_at(bytes, o)? as usize;
    let resources = o..o + 4 + res_len;
    o = resources.end;

    let mask_len = u32_at(bytes, o)? as usize;
    o += 4;
    let section_end = o.checked_add(mask_len)?;
    if section_end > bytes.len() {
        return None;
    }
    let info_len = u32_at(bytes, o)? as usize;
    o += 4;
    let info_end = o.checked_add(info_len)?;
    if info_end > section_end {
        return None;
    }
    let count = i16_at(bytes, o)?;
    o += 2;
    let count = count.unsigned_abs() as usize;
    if count == 0 || count > 32767 {
        return None;
    }

    let mut records: Vec<RecordInfo> = Vec::with_capacity(count);
    for _ in 0..count {
        let start = o;
        let rect = (
            i32_at(bytes, o)?,
            i32_at(bytes, o + 4)?,
            i32_at(bytes, o + 8)?,
            i32_at(bytes, o + 12)?,
        );
        let nch = u16_at(bytes, o + 16)? as usize;
        o += 18;
        let mut decl: Vec<i16> = Vec::with_capacity(nch);
        for _ in 0..nch {
            decl.push(i16_at(bytes, o)?);
            o += 6;
        }
        // 签名 4 + 键 4
        if bytes.get(o..o + 4)? != b"8BIM" {
            return None;
        }
        let blend = [
            *bytes.get(o + 4)?,
            *bytes.get(o + 5)?,
            *bytes.get(o + 6)?,
            *bytes.get(o + 7)?,
        ];
        o += 8;
        let opacity = *bytes.get(o)?;
        let clipping = *bytes.get(o + 1)? == 1;
        let flags = *bytes.get(o + 2)?;
        o += 4; // opacity, clipping, flags, filler
        let extra_len = u32_at(bytes, o)? as usize;
        o += 4;
        let extra_start = o;
        let extra_end = extra_start.checked_add(extra_len)?;
        if extra_end > section_end {
            return None;
        }

        // ---- 附加信息：只取「蒙版块是否存在 / 名字 / 是否分组分隔记录」----
        let mask_block = u32_at(bytes, extra_start)? as usize;
        let has_mask = mask_block >= 20;
        let mut p = extra_start + 4 + mask_block;
        let ranges_len = u32_at(bytes, p)? as usize;
        p += 4 + ranges_len;
        let name_len = *bytes.get(p)? as usize;
        let mut name = String::from_utf8_lossy(bytes.get(p + 1..p + 1 + name_len)?).into_owned();
        p += 1 + name_len;
        p += (4 - (1 + name_len) % 4) % 4; // Pascal 名补齐到 4 字节
        let mut divider = false;
        while p + 12 <= extra_end {
            let sig = bytes.get(p..p + 4)?;
            if sig != b"8BIM" && sig != b"8B64" {
                break;
            }
            let key = bytes.get(p + 4..p + 8)?;
            let len = u32_at(bytes, p + 8)? as usize;
            let data_start = p + 12;
            let data_end = data_start.checked_add(len)?;
            if data_end > extra_end {
                break;
            }
            match key {
                b"luni" => {
                    if len >= 4 {
                        let n = u32_at(bytes, data_start)? as usize;
                        if let Some(raw) = bytes.get(data_start + 4..data_start + 4 + 2 * n) {
                            let units: Vec<u16> = raw
                                .chunks_exact(2)
                                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                                .collect();
                            name = String::from_utf16_lossy(&units);
                        }
                    }
                }
                b"lsct" => divider = true,
                _ => {}
            }
            p = data_end;
        }
        o = extra_end;
        records.push(RecordInfo {
            span: start..extra_end,
            rect,
            opacity,
            clipping,
            flags,
            blend,
            name,
            divider,
            has_mask,
            channels: Vec::new(),
        });
    }

    // ---- 通道数据段：紧跟记录之后，按「记录顺序 × 声明顺序」连续排布 ----
    let mut data = o;
    for rec in &mut records {
        let nch = u16_at(bytes, rec.span.start + 16)? as usize;
        let mut p = rec.span.start + 18;
        let mut chans = Vec::with_capacity(nch);
        for _ in 0..nch {
            let id = i16_at(bytes, p)?;
            let len = u32_at(bytes, p + 2)? as usize;
            p += 6;
            let end = data.checked_add(len)?;
            if end > section_end {
                return None;
            }
            chans.push((id, data..end));
            data = end;
        }
        rec.channels = chans;
    }

    Some(PatchInfo {
        header,
        depth,
        mode,
        width,
        height,
        color_mode,
        resources,
        records,
        tail: data..section_end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 拿真实写出的文件验证定位：记录数、通道范围能首尾相接，且名字/剪贴/
    /// 矩形与解码器读到的一致。
    #[test]
    fn parses_our_own_output() {
        use crate::psd_write::encode_psd;
        use editcore::{Document, Layer};
        use image::RgbaImage;

        let img = RgbaImage::from_fn(9, 7, |x, y| {
            image::Rgba([(x * 9) as u8, (y * 12) as u8, 40, 255])
        });
        let mut doc = Document::from_image(img.clone());
        let mut l = Layer::new("补丁层", img);
        l.set_offset((3, 2));
        doc.layers.push(l);
        let bytes = encode_psd(&doc, 90).expect("encode");
        let info = parse(&bytes).expect("patch info");
        assert_eq!(info.width, 9);
        assert_eq!(info.height, 7);
        // `from_image` 造的是不透明背景 + 我们推的一层，两条记录都落盘
        //（透明占位背景才会被跳过）。
        assert_eq!(info.records.len(), 2);
        let info_record_names: Vec<&str> = info.records.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(info_record_names, vec!["背景", "补丁层"]);
        let rec = &info.records[1];
        assert_eq!(rec.name, "补丁层");
        // 偏移 (3,2) 的 9×7 层被裁进 9×7 画布 → 可见部分 6×5
        assert_eq!(rec.size(), (6, 5));
        assert_eq!((rec.rect.1, rec.rect.0), (3, 2));
        assert_eq!((rec.rect.3, rec.rect.2), (9, 7));
        assert!(!rec.divider);
        assert_eq!(rec.channels.len(), 4);
        // 通道首尾相接，且正好接到 tail 起点
        let mut expect = rec.channels[0].1.start;
        for (_, r) in &rec.channels {
            assert_eq!(r.start, expect);
            expect = r.end;
        }
        assert_eq!(info.tail.start, expect);
    }

    /// 分组：分隔记录必须被识别成 divider，且不参与图层映射。
    #[test]
    fn marks_group_dividers() {
        use crate::psd_write::encode_psd;
        use editcore::{BlendMode, Document, PsdGroupSeed, PsdLayerSeed};
        use image::RgbaImage;

        let make = |name: &str, group: u32| PsdLayerSeed {
            name: name.into(),
            offset: (0, 0),
            image: RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255])),
            visible: true,
            own_visible: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
            group: Some(group),
            mask: None,
            clipping: false,
            clip_shape: None,
            style: None,
            blend_if: None,
            knockout: editcore::Knockout::None,
            transparency_shapes: true,
            synthetic: false,
        };
        let doc = Document::from_psd_layers_with_groups(
            (4, 4),
            vec![make("甲", 1), make("乙", 1)],
            vec![PsdGroupSeed {
                psd_id: 1,
                parent: None,
                name: "组A".into(),
                collapsed: false,
                visible: true,
                blend: BlendMode::Normal,
                opacity: 1.0,
                pass_through: false,
                raw_style: None,
            }],
        );
        let bytes = encode_psd(&doc, 90).expect("encode");
        let info = parse(&bytes).expect("patch info");
        let dividers: Vec<&RecordInfo> = info.records.iter().filter(|r| r.divider).collect();
        assert_eq!(dividers.len(), 2, "组底边界 + 文件夹行");
        assert!(info.records.iter().any(|r| !r.divider && r.name == "甲"));
    }
}
