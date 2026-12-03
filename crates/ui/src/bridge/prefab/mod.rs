//! 通用菜单「导出游戏引擎 Prefab」的写出层。
//!
//! 设计见 `docs/游戏引擎Prefab导出-设计方案.md`。入口是 [`run_export`]：
//! 收集（collect）→ 命名（naming）→ 烘焙 PNG（bake）→ 清单（manifest）→
//! 引擎专属 meta/prefab（engine / cocos2）。整条链路只读文档快照，不碰当前
//! 画布与撤销历史。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use editcore::{Document, GroupId};

pub mod bake;
pub mod cocos2;
pub mod collect;
pub mod engine;
pub mod manifest;
pub mod naming;
pub mod uuid;

pub use collect::{BBox, ExportModel, ExportNode, NodeKind};
pub use engine::EngineTarget;

/// 导出范围（与窗口里的三个单选项一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportScope {
    All,
    Visible,
    Selected,
}

impl ExportScope {
    pub fn parse(value: &str) -> Self {
        match value {
            "visible" => Self::Visible,
            "selected" => Self::Selected,
            _ => Self::All,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Visible => "visible",
            Self::Selected => "selected",
        }
    }
}

/// 落盘结构：tree = 按分组建子目录；flat = 全部 PNG 平铺在 `images/`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileLayout {
    Tree,
    Flat,
}

impl FileLayout {
    pub fn parse(value: &str) -> Self {
        match value {
            "flat" => Self::Flat,
            _ => Self::Tree,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Flat => "flat",
        }
    }
}

/// 命名选项（4.7.2 的流水线参数）。
#[derive(Debug, Clone)]
pub struct NamingOptions {
    pub pinyin: bool,
    pub replace_spaces: bool,
    pub space_replacement: String,
}

/// 一次导出的全部选项。
#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub engine: String,
    pub version: String,
    pub scope: ExportScope,
    pub output_dir: PathBuf,
    pub file_layout: FileLayout,
    pub naming: NamingOptions,
    pub bake_groups: bool,
    /// 仅导出 JSON 配置与资源：写 `psd-layers.json` 和图层 PNG，不写
    /// `psd-tree.txt` / 引擎 prefab / 任何 `.meta`。供外部程序消费清单后
    /// 自行处理引擎资产时使用。
    pub json_only: bool,
}

/// UI 线程解析好范围后交给工作线程的请求。
#[derive(Debug, Clone)]
pub struct ExportRequest {
    pub doc: Document,
    pub options: ExportOptions,
    /// `scope = selected` 时的图层下标（UI 线程从稳定 id 解析）。
    pub selected_indices: Vec<usize>,
    /// 当前整组选中的分组；`selected` 时各自的子树并入。
    pub selected_groups: Vec<GroupId>,
    /// PNG 编码质量（沿用会话的保存质量）。
    pub quality: u8,
}

/// 成功结果（窗口完成态 / 探针报告共用）。
#[derive(Debug, Clone, Default)]
pub struct ExportResult {
    pub output_dir: PathBuf,
    pub png_count: u32,
    pub baked_group_count: u32,
    pub prefab_path: PathBuf,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone)]
pub enum ExportError {
    Cancelled,
    Message(String),
}

impl ExportError {
    pub fn message(&self) -> String {
        match self {
            Self::Cancelled => "导出已取消".to_string(),
            Self::Message(message) => message.clone(),
        }
    }
}

impl From<String> for ExportError {
    fn from(value: String) -> Self {
        Self::Message(value)
    }
}

impl From<&str> for ExportError {
    fn from(value: &str) -> Self {
        Self::Message(value.to_string())
    }
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// 工作线程入口。`progress` 按「已处理的 PNG 数 / 总数」回报；`cancel`
/// 在每张图开始前检查一次（取消总是停在图层边界，不会留下半张 PNG）。
pub fn run_export(
    request: &ExportRequest,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u32, u32),
) -> Result<ExportResult, ExportError> {
    let started = Instant::now();
    if cancel.load(Ordering::Relaxed) {
        return Err(ExportError::Cancelled);
    }

    let mut model = collect::collect(
        &request.doc,
        &request.options,
        &request.selected_indices,
        &request.selected_groups,
    );
    if model.layer_count == 0 {
        return Err(ExportError::Message(
            "当前选择没有可导出的图层".to_string(),
        ));
    }

    naming::plan_names(&mut model);
    if request.options.output_dir.as_os_str().is_empty() {
        return Err(ExportError::Message("请选择导出位置".to_string()));
    }
    if request.options.output_dir.to_string_lossy().len() > 240 {
        model
            .warnings
            .push("导出路径超过 240 字符，Creator 侧可能无法导入，建议换更短的目录".to_string());
    }
    std::fs::create_dir_all(&request.options.output_dir)
        .map_err(|e| format!("无法创建导出目录：{e}"))?;

    bake::write_images(
        &request.doc,
        &mut model,
        request.quality.clamp(1, 100),
        cancel,
        progress,
    )?;

    manifest::write(&model, !request.options.json_only)?;

    if !request.options.json_only {
        let target = EngineTarget::parse(&request.options.engine, &request.options.version)?;
        target.write_assets(&model, &request.options.output_dir)?;
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(ExportError::Cancelled);
    }

    Ok(ExportResult {
        output_dir: request.options.output_dir.clone(),
        png_count: model.layer_count as u32,
        baked_group_count: model.bake_count as u32,
        prefab_path: if request.options.json_only {
            PathBuf::new()
        } else {
            request.options.output_dir.join(&model.prefab_rel)
        },
        warnings: model.warnings.clone(),
        elapsed_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
    })
}
