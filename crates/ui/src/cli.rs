//! Headless command line entry for external programs.
//!
//! Invoked before Qt starts so a caller never gets a window (and never has to
//! wait for QML). Everything goes through the same `bridge::prefab` writer the
//! GUI uses, so CLI and interactive exports cannot drift apart.
//!
//!   imageedit --export-prefab <input> [options]
//!
//! On success one JSON line is printed to stdout and the process exits 0.
//! Failures print a JSON line to stderr and exit 1; bad arguments exit 2.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use editcore::Document;
use serde_json::json;

use crate::bridge::prefab::{
    self, ExportOptions, ExportRequest, ExportScope, FileLayout, NamingOptions,
};

const USAGE: &str = "\
imageedit --export-prefab <input> [options]

Export the document as a game-engine prefab, or as JSON config + resources.

Options:
  -o, --output <dir>        Export root (default: <input dir>/<stem>_prefab)
      --engine <id>         Engine id (default: cocos-creator)
      --version <ver>       Engine version (default: 2.4.x)
      --scope <scope>       all | visible | selected (default: all)
      --layout <layout>     tree | flat (default: tree)
      --pinyin              Convert Chinese layer/group names to pinyin
      --no-replace-spaces   Keep spaces in names (default: replace with '-')
      --space-repl <text>   Space replacement, max 3 chars (default: -)
      --bake-groups         Also write one baked PNG per group
      --quality <1-100>     PNG encoding quality (default: 92)
      --json-only           Only write psd-layers.json + layer PNGs
                            (no psd-tree.txt / prefab / .meta files)
      --select-ids <ids>    Layer stable ids for --scope selected (e.g. 12,18)
      --select-group <id>   Group stable id for --scope selected
  -h, --help                Show this help

Line protocol:
  stdout  {\"phase\":\"cli\",\"event\":\"prefab-export-done\",...}
  stderr  {\"phase\":\"cli\",\"event\":\"prefab-export-failed\",\"error\":\"...\"}
";

/// Returns `Some(exit_code)` when this invocation is a CLI run, `None` for the
/// normal GUI path.
pub fn run_if_requested(args: &[String]) -> Option<i32> {
    let export = args
        .iter()
        .any(|arg| arg == "--export-prefab" || arg == "--probe-prefab-export");
    let help = args.iter().any(|arg| arg == "--help" || arg == "-h");
    if !export && !help {
        return None;
    }
    Some(run(args))
}

fn run(args: &[String]) -> i32 {
    let options = match parse(args) {
        Ok(Parsed::Help) => {
            print!("{USAGE}");
            return 0;
        }
        Ok(Parsed::Export(options)) => options,
        Err(message) => {
            fail(&message);
            eprint!("{USAGE}");
            return 2;
        }
    };

    match export(&options) {
        Ok(report) => {
            println!("{report}");
            0
        }
        Err(message) => {
            fail(&message);
            1
        }
    }
}

fn fail(message: &str) {
    let payload = json!({
        "phase": "cli",
        "event": "prefab-export-failed",
        "error": message,
    });
    eprintln!("{payload}");
}

#[derive(Debug)]
struct Options {
    input: PathBuf,
    output: PathBuf,
    engine: String,
    version: String,
    scope: ExportScope,
    layout: FileLayout,
    pinyin: bool,
    replace_spaces: bool,
    space_replacement: String,
    bake_groups: bool,
    quality: u8,
    json_only: bool,
    select_ids: Vec<u32>,
    select_group: Option<u32>,
}

enum Parsed {
    Help,
    Export(Options),
}

fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut engine = "cocos-creator".to_string();
    let mut version = "2.4.x".to_string();
    let mut scope = ExportScope::All;
    let mut layout = FileLayout::Tree;
    let mut pinyin = false;
    let mut replace_spaces = true;
    let mut space_replacement = "-".to_string();
    let mut bake_groups = false;
    let mut quality: u8 = 92;
    let mut json_only = false;
    let mut select_ids: Vec<u32> = Vec::new();
    let mut select_group: Option<u32> = None;

    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--export-prefab" | "--probe-prefab-export" => {}
            "-h" | "--help" => return Ok(Parsed::Help),
            "-o" | "--output" | "--input" | "--engine" | "--version" | "--scope" | "--layout"
            | "--space-repl" | "--quality" | "--select-ids" | "--select-group" => {
                let value = next_value(args, &mut i, arg)?;
                match arg {
                    "--input" => input = Some(PathBuf::from(value)),
                    "-o" | "--output" => output = Some(PathBuf::from(value)),
                    "--engine" => engine = value,
                    "--version" => version = value,
                    "--scope" => {
                        scope = match value.as_str() {
                            "all" => ExportScope::All,
                            "visible" => ExportScope::Visible,
                            "selected" => ExportScope::Selected,
                            _ => {
                                return Err(format!(
                                    "未知导出范围「{value}」，可选 all/visible/selected"
                                ))
                            }
                        };
                    }
                    "--layout" => {
                        layout = match value.as_str() {
                            "tree" => FileLayout::Tree,
                            "flat" => FileLayout::Flat,
                            _ => return Err(format!("未知文件结构「{value}」，可选 tree/flat")),
                        };
                    }
                    "--space-repl" => {
                        if let Err(message) = validate_replacement(&value) {
                            return Err(message);
                        }
                        space_replacement = value;
                    }
                    "--quality" => {
                        quality = value
                            .parse::<u8>()
                            .ok()
                            .filter(|q| (1..=100).contains(q))
                            .ok_or_else(|| format!("质量必须是 1-100 的整数，收到「{value}」"))?;
                    }
                    "--select-ids" => {
                        select_ids = value
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| {
                                s.parse::<u32>()
                                    .map_err(|_| format!("图层 id 必须是整数，收到「{s}」"))
                            })
                            .collect::<Result<_, _>>()?;
                    }
                    "--select-group" => {
                        select_group = Some(
                            value
                                .parse::<u32>()
                                .map_err(|_| format!("分组 id 必须是整数，收到「{value}」"))?,
                        );
                    }
                    _ => unreachable!(),
                }
            }
            "--pinyin" => pinyin = true,
            "--replace-spaces" => replace_spaces = true,
            "--no-replace-spaces" => replace_spaces = false,
            "--bake-groups" => bake_groups = true,
            "--json-only" | "--no-prefab" => json_only = true,
            other if other.starts_with('-') => {
                return Err(format!("未知选项「{other}」"));
            }
            other => {
                if input.is_some() {
                    return Err(format!("多余的输入路径「{other}」"));
                }
                input = Some(PathBuf::from(other));
            }
        }
        i += 1;
    }

    let input = input.ok_or_else(|| "缺少输入文件路径".to_string())?;
    if !input.is_file() {
        return Err(format!("输入文件不存在：{}", input.display()));
    }
    let output = output.unwrap_or_else(|| default_output_dir(&input));
    if scope == ExportScope::Selected && select_ids.is_empty() && select_group.is_none() {
        return Err("scope=selected 需要 --select-ids 或 --select-group".to_string());
    }

    Ok(Parsed::Export(Options {
        input,
        output,
        engine,
        version,
        scope,
        layout,
        pinyin,
        replace_spaces,
        space_replacement,
        bake_groups,
        quality,
        json_only,
        select_ids,
        select_group,
    }))
}

fn next_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| format!("选项「{flag}」缺少参数"))
}

fn default_output_dir(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "untitled".to_string());
    let base = input.parent().unwrap_or_else(|| Path::new("."));
    base.join(format!("{stem}_prefab"))
}

/// 与 GUI 导出窗口相同的替代符校验。
fn validate_replacement(value: &str) -> Result<(), String> {
    if value.chars().count() > 3 {
        return Err("替代符最多 3 个字符".to_string());
    }
    if value.chars().any(|c| {
        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
    }) {
        return Err("替代符不能包含 Windows 文件名非法字符".to_string());
    }
    Ok(())
}

fn export(options: &Options) -> Result<String, String> {
    let doc = load_document(&options.input)?;
    let selected_indices = resolve_layers(&doc, &options.select_ids)?;
    let selected_groups: Vec<editcore::GroupId> = match options.select_group {
        Some(id) => {
            if !doc.groups.iter().any(|group| group.id == id) {
                return Err(format!("找不到分组 id {id}"));
            }
            vec![id]
        }
        None => Vec::new(),
    };

    let request = ExportRequest {
        doc,
        options: ExportOptions {
            engine: options.engine.clone(),
            version: options.version.clone(),
            scope: options.scope,
            output_dir: options.output.clone(),
            file_layout: options.layout,
            naming: NamingOptions {
                pinyin: options.pinyin,
                replace_spaces: options.replace_spaces,
                space_replacement: options.space_replacement.clone(),
            },
            bake_groups: options.bake_groups,
            json_only: options.json_only,
        },
        selected_indices,
        selected_groups,
        quality: options.quality,
    };

    let cancel = AtomicBool::new(false);
    let result =
        prefab::run_export(&request, &cancel, &mut |_, _| {}).map_err(|err| err.message())?;

    let json_path = result.output_dir.join("psd-layers.json");
    let payload = json!({
        "phase": "cli",
        "event": "prefab-export-done",
        "outputDir": slash(&result.output_dir),
        "jsonPath": slash(&json_path),
        "prefabPath": if result.prefab_path.as_os_str().is_empty() {
            String::new()
        } else {
            slash(&result.prefab_path)
        },
        "jsonOnly": options.json_only,
        "pngCount": result.png_count,
        "bakedGroupCount": result.baked_group_count,
        "warnings": result.warnings,
        "elapsedMs": result.elapsed_ms,
    });
    Ok(payload.to_string())
}

/// 同步加载文档：PSD 优先走分层解析（与 GUI 自动化路径一致），无图层数据
/// 时退回合成图；其它格式走单图层文档。面板的 `layers[0]` 背景层由 core
/// 自动补上。
fn load_document(path: &Path) -> Result<Document, String> {
    let opts = decode::DecodeOptions::default();
    let bytes = std::fs::read(path).map_err(|err| format!("读取文件失败：{err}"))?;
    let mut doc = if bytes.starts_with(b"8BPS") {
        match decode::decode_psd_layers(&bytes, opts) {
            Ok(set) if !set.layers.is_empty() => {
                let canvas = set.canvas;
                let icc = set.icc_profile.clone();
                let group_seeds = set.group_seeds();
                let mut doc =
                    Document::from_psd_layers_with_groups(canvas, set.into_seeds(), group_seeds);
                doc.set_icc_profile(icc.as_deref());
                doc
            }
            _ => Document::from_image(composite(&bytes, opts)?),
        }
    } else {
        Document::from_image(composite(&bytes, opts)?)
    };
    doc.source = Some(std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
    Ok(doc)
}

fn composite(bytes: &[u8], opts: decode::DecodeOptions) -> Result<image::RgbaImage, String> {
    decode::decode_bytes(bytes, opts)
        .map(|decoded| decoded.image)
        .map_err(|err| err.to_string())
}

fn resolve_layers(doc: &Document, ids: &[u32]) -> Result<Vec<usize>, String> {
    let mut indices = Vec::with_capacity(ids.len());
    for &id in ids {
        let index = doc
            .layers
            .iter()
            .position(|layer| layer.id == id)
            .ok_or_else(|| format!("找不到图层 id {id}"))?;
        if !indices.contains(&index) {
            indices.push(index);
        }
    }
    Ok(indices)
}

fn slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
