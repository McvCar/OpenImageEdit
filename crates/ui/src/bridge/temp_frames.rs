//! B0 降级路径 · 临时帧存储的统一出口。
//!
//! 评估文档 P1-2：预览帧 / GPU 纹理 / 缩略图都写 `%TEMP%`，清理逻辑散落在
//! session.rs 多处（clean_gpu_temp / clean_stale_preview_temp / 环形删除内联）。
//! 历史 bug：「删除早于 Qt 解码完成」导致 decode-failed 冻屏。
//!
//! 本模块把「文件名生成 / 环形保留计算 / 删除」收进一个类型，并固化守卫：
//! 1. 只删**自己命名空间**（sid 前缀）的文件，不碰其它进程/会话。
//! 2. 删除永远在**新帧发布之后**（调用方先写新文件、再调 retire_*）。
//! 3. 环形保留按字节预算（总占用 ≤96MB），至少留 3 帧给双缓冲 + 在途解码。
//!
//! ★360/管家类主动防御会拦截「开发目录里未签名 exe 写系统 %TEMP% 下的
//! imageedit-*.bmp」（os error 5），但允许同一进程写自己目录下的文件。
//! `write_frame()` 先写 `temp_dir()`（尊重 TEMP 环境变量，探针隔离照常工作），
//! 失败则自动降级到 exe 同目录的 `.imageedit-frames/` 并返回**实际写入路径**，
//! 调用方拿它生成 QML URL。探测文件名不可靠（360 按具体目标路径拦截），所以
//! 用「真写一次、失败才降级」而不是预探测。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// 降级目录（exe 同目录，进程级只算一次）。
static FALLBACK_DIR: OnceLock<PathBuf> = OnceLock::new();

/// 运行时临时目录：直接取系统 TEMP（尊重 TEMP/TMP 环境变量，探针靠它隔离帧）。
pub(in crate::bridge) fn temp_dir() -> PathBuf {
    std::env::temp_dir()
}

fn fallback_dir() -> &'static Path {
    FALLBACK_DIR.get_or_init(|| {
        let sys = std::env::temp_dir();
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(".imageedit-frames")))
            .filter(|d| std::fs::create_dir_all(d).is_ok())
            .unwrap_or(sys)
    })
}

/// 写一个临时帧文件，返回**实际写入的路径**。
///
/// 先写 `path`（正常是 `%TEMP%/imageedit-*`）；被主动防御拦截（os error 5）
/// 时自动改写到 exe 同目录的 `.imageedit-frames/` 同名文件。这样探针用自设
/// TEMP 隔离帧的场景不受影响，360 环境也能正常预览。
pub(in crate::bridge) fn write_frame(path: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    write_via(path, |p| std::fs::write(p, bytes))
}

/// `write_frame` 的泛化版：`save` 是具体的写盘动作（如 `img.save(p)`），
/// 被主动防御拦截时自动在降级目录重试一次，返回实际写入路径。
pub(in crate::bridge) fn write_via<F>(path: &Path, save: F) -> std::io::Result<PathBuf>
where
    F: Fn(&Path) -> std::io::Result<()>,
{
    match save(path) {
        Ok(()) => Ok(path.to_path_buf()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let fallback = fallback_dir().join(path.file_name().unwrap_or_default());
            save(&fallback)?;
            Ok(fallback)
        }
        Err(e) => Err(e),
    }
}

/// `image` crate 写盘（`img.save`）的降级版本。
///
/// ★缩略图历史 bug：`thumb.save(p).map_err(std::io::Error::other)` 把
/// `ImageError::IoError(io::Error)` 里的 `PermissionDenied` 吞成 `Other`，
/// `write_via` 的降级分支永远进不去 —— 360 拦截系统 TEMP 时缩略图全部写失败，
/// 图层面板每行缩略图空白。这里原样保留内层 io::Error（含 kind），让
/// `write_via` 能识别 PermissionDenied 并降级到 exe 目录。
pub(in crate::bridge) fn write_image_via<F>(
    path: &Path,
    save: F,
) -> std::io::Result<PathBuf>
where
    F: Fn(&Path) -> Result<(), image::ImageError>,
{
    write_via(path, |p| {
        save(p).map_err(|e| match e {
            image::ImageError::IoError(io) => io,
            other => std::io::Error::other(other),
        })
    })
}

/// 预览帧环形预算。
const PREVIEW_BUDGET: u64 = 96 * 1024 * 1024;
const PREVIEW_MIN_KEEP: u32 = 3;
const PREVIEW_MAX_KEEP: u32 = 32;

/// 临时帧仓库，命名空间由会话 id 区分（避免多窗口互相删帧）。
#[derive(Clone, Copy)]
pub(in crate::bridge) struct TempFrameStore {
    id: u32,
}

impl TempFrameStore {
    pub(in crate::bridge) fn new(id: u32) -> Self {
        Self { id }
    }

    /// 预览帧文件名：`imageedit-preview-{sid}-{seq}.bmp`。
    pub(in crate::bridge) fn preview_path(self, seq: u32) -> PathBuf {
        temp_dir().join(format!("imageedit-preview-{}-{}.bmp", self.id, seq))
    }

    /// 按单帧字节数算保留帧数：总占用压在预算内，3~32 帧。
    pub(in crate::bridge) fn preview_keep(self, frame_bytes: usize) -> u32 {
        if frame_bytes == 0 {
            PREVIEW_MIN_KEEP
        } else {
            (PREVIEW_BUDGET / frame_bytes as u64)
                .clamp(PREVIEW_MIN_KEEP as u64, PREVIEW_MAX_KEEP as u64) as u32
        }
    }

    /// 删掉 seq 之前的旧预览帧（调用方已写入 seq 对应的新帧之后才调）。
    /// 只删本 sid 的命名空间，且严格小于 seq - keep。
    pub(in crate::bridge) fn retire_preview(self, seq: u32, keep: u32) {
        let Some(old_seq) = seq.checked_sub(keep) else {
            return;
        };
        let path = self.preview_path(old_seq);
        let _ = std::fs::remove_file(path);
    }

    /// GPU 三纹理文件名：`imageedit-gpu-{sid}-{slot}-{tag}.bmp`。
    pub(in crate::bridge) fn gpu_path(self, slot: char, tag: u32) -> PathBuf {
        temp_dir().join(format!("imageedit-gpu-{}-{}-{}.bmp", self.id, slot, tag))
    }

    /// 删除本会话所有 GPU 临时帧，保留 `keep` 列出的当前批次。
    /// ★只删本 sid 前缀（多窗口隔离），且保留当前批次（新 URL 已发布）。
    pub(in crate::bridge) fn retire_gpu(self, keep: &[PathBuf]) {
        let Ok(entries) = std::fs::read_dir(temp_dir()) else {
            return;
        };
        let prefix = format!("imageedit-gpu-{}-", self.id);
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(&prefix)
                && name.ends_with(".bmp")
                && !keep.iter().any(|k| {
                    k.file_name()
                        .map(|n| n.to_string_lossy() == name)
                        .unwrap_or(false)
                })
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// 会话启动时清掉上一次进程同 sid 的残留预览帧。
    pub(in crate::bridge) fn clear_stale_preview(self) {
        let Ok(entries) = std::fs::read_dir(temp_dir()) else {
            return;
        };
        let prefix = format!("imageedit-preview-{}-", self.id);
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(&prefix) && name.ends_with(".bmp") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_keep_is_clamped() {
        let s = TempFrameStore::new(0);
        assert_eq!(s.preview_keep(0), PREVIEW_MIN_KEEP);
        // 一张 33MB 的 4K 帧：96/33 ≈ 2 → 钳到 3。
        assert_eq!(s.preview_keep(33 * 1024 * 1024), PREVIEW_MIN_KEEP);
        // 一张 450KB 的小帧：96MB/450KB ≈ 213 → 钳到 32。
        assert_eq!(s.preview_keep(450 * 1024), PREVIEW_MAX_KEEP);
    }

    #[test]
    fn preview_path_is_namespaced() {
        let a = TempFrameStore::new(1).preview_path(7);
        let b = TempFrameStore::new(2).preview_path(7);
        assert_ne!(a, b);
        assert!(a.to_string_lossy().contains("imageedit-preview-1-7.bmp"));
    }
}
