//! 命名流水线（设计方案 4.7.2）：拼音 → 去空格 → sanitize → 一维前缀 → 去重。
//!
//! 顺序固定；图层名与组名走同一套。

use std::collections::HashMap;

use pinyin::ToPinyin;

use super::collect::{ExportModel, ExportNode, FolderEntry, NodeKind};
use super::{uuid, FileLayout, NamingOptions};

/// 同一目录下的命名空间：文件名 / 子目录名 / 整组烘焙图共用。
#[derive(Default)]
struct NameSpace {
    used: std::collections::HashSet<String>,
}

impl NameSpace {
    fn unique(&mut self, base: &str) -> String {
        let base = if base.is_empty() { "unnamed" } else { base };
        let mut candidate = base.to_string();
        let mut n = 1u32;
        while !self.used.insert(candidate.to_lowercase()) {
            candidate = format!("{base}_{n}");
            n += 1;
        }
        candidate
    }
}

/// 给整棵树分配文件名 / 目录名 / uuid，并补齐 `images/` 文件夹 meta 信息。
pub fn plan_names(model: &mut ExportModel) {
    let flat = model.options.file_layout == FileLayout::Flat;
    model.prefab_stem = sanitize_name(&model.source_stem);
    model.prefab_rel = format!("{}.prefab", model.prefab_stem);
    model.prefab_uuid = uuid::prefab_uuid(&model.res_key, &model.prefab_rel);
    model.json_uuid = uuid::json_uuid(&model.res_key, "psd-layers.json");

    model.folders.clear();
    model.folders.push(FolderEntry {
        rel: "images".to_string(),
        uuid: uuid::folder_uuid(&model.res_key, "images"),
    });

    let mut namespaces: HashMap<String, NameSpace> = HashMap::new();
    namespaces.entry("images".to_string()).or_default();
    let mut warnings = Vec::new();
    plan_nodes(
        &mut model.nodes,
        "images",
        &[],
        flat,
        &model.options.naming,
        model.options.bake_groups,
        &model.res_key,
        &mut namespaces,
        &mut model.folders,
        &mut warnings,
    );
    model.warnings.extend(warnings);
    assign_uuids(&mut model.nodes, &model.res_key);
}

#[allow(clippy::too_many_arguments)]
fn plan_nodes(
    nodes: &mut [ExportNode],
    dir_rel: &str,
    ancestors: &[String],
    flat: bool,
    naming: &NamingOptions,
    bake_groups: bool,
    res_key: &str,
    namespaces: &mut HashMap<String, NameSpace>,
    folders: &mut Vec<FolderEntry>,
    warnings: &mut Vec<String>,
) {
    for node in nodes.iter_mut() {
        let processed = process_name(&node.name, naming, warnings);
        node.final_name = processed.clone();

        match node.kind {
            NodeKind::Layer => {
                let namespace = namespaces.entry(dir_rel.to_string()).or_default();
                let base = if flat {
                    flat_base(ancestors, &processed)
                } else {
                    processed.clone()
                };
                let name = namespace.unique(&base);
                node.final_name = name.clone();
                node.file_name = Some(name.clone());
                node.file_rel = Some(posix_join(dir_rel, &format!("{name}.png")));
            }
            NodeKind::Group => {
                let (child_dir, base_name) = if flat {
                    // 一维结构的组名只是子层文件名的前缀，本身不落任何文件 /
                    // 目录；若在这里占用命名空间，烘焙图会被迫加 `_1`（组名
                    // 与烘焙图同名但组名并不存在为文件）。
                    let base = flat_base(ancestors, &processed);
                    node.final_name = base.clone();
                    (dir_rel.to_string(), base)
                } else {
                    let namespace = namespaces.entry(dir_rel.to_string()).or_default();
                    let dir_name = namespace.unique(&processed);
                    node.final_name = dir_name.clone();
                    let child_dir = posix_join(dir_rel, &dir_name);
                    node.dir_rel = Some(child_dir.clone());
                    node.folder_uuid = Some(uuid::folder_uuid(res_key, &child_dir));
                    if !folders.iter().any(|f| f.rel == child_dir) {
                        folders.push(FolderEntry {
                            rel: child_dir.clone(),
                            uuid: uuid::folder_uuid(res_key, &child_dir),
                        });
                    }
                    (child_dir, dir_name)
                };

                if bake_groups {
                    let namespace = namespaces.entry(child_dir.clone()).or_default();
                    let baked = namespace.unique(&base_name);
                    node.baked_name = Some(baked.clone());
                    node.baked_rel = Some(posix_join(&child_dir, &format!("{baked}.png")));
                }

                let mut next_ancestors = ancestors.to_vec();
                // ★一维结构的前缀必须用「本组自己的名字」逐级拼。以前推入的
                // 是 node.final_name —— flat 下它本身就是「祖先-自己」的完整
                // 前缀，下一层再 join 一次就会指数级重复（用户报的
                // `第x关-第x关-01-第x关-第x关-01-ss-…` 文件名）。
                next_ancestors.push(if flat {
                    processed.clone()
                } else {
                    node.final_name.clone()
                });
                plan_nodes(
                    &mut node.children,
                    &child_dir,
                    &next_ancestors,
                    flat,
                    naming,
                    bake_groups,
                    res_key,
                    namespaces,
                    folders,
                    warnings,
                );
            }
        }
    }
}

fn assign_uuids(nodes: &mut [ExportNode], res_key: &str) {
    for node in nodes.iter_mut() {
        if let Some(rel) = &node.file_rel {
            node.texture_uuid = Some(uuid::texture_uuid(res_key, rel));
            node.sprite_uuid = Some(uuid::sprite_uuid(res_key, rel));
        }
        if let Some(rel) = &node.baked_rel {
            node.baked_texture_uuid = Some(uuid::texture_uuid(res_key, rel));
            node.baked_sprite_uuid = Some(uuid::sprite_uuid(res_key, rel));
        }
        assign_uuids(&mut node.children, res_key);
    }
}

fn flat_base(ancestors: &[String], own: &str) -> String {
    if ancestors.is_empty() {
        own.to_string()
    } else {
        format!("{}-{own}", ancestors.join("-"))
    }
}

fn posix_join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// 单次命名：拼音（可选）→ 去空格（可选）→ sanitize。
pub fn process_name(raw: &str, options: &NamingOptions, warnings: &mut Vec<String>) -> String {
    let mut name = raw.to_string();
    if options.pinyin {
        name = to_pinyin(&name, warnings);
    }
    if options.replace_spaces {
        name = replace_spaces(&name, &options.space_replacement);
    }
    sanitize_name(&name)
}

/// 逐汉字转无声调小写拼音并直接拼接；非汉字原样保留。
fn to_pinyin(text: &str, warnings: &mut Vec<String>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, pinyin) in text.to_pinyin().enumerate() {
        match pinyin {
            Some(value) => out.push_str(value.plain()),
            None => {
                let ch = chars.get(index).copied().unwrap_or_default();
                if is_cjk(ch) {
                    warnings.push(format!("「{ch}」没有可用的拼音，保留原字符"));
                }
                out.push(ch);
            }
        }
    }
    out
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

/// 把连续半角空格 / 全角空格 / Tab 替换成替代符（每个连续段只替换一次）。
fn replace_spaces(text: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_gap = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\u{3000}' | '\t') {
            if !in_gap {
                out.push_str(replacement);
                in_gap = true;
            }
        } else {
            out.push(ch);
            in_gap = false;
        }
    }
    out
}

/// Windows 文件名兜底：非法字符换 `_`、去首尾空格与点、空名 → `unnamed`、
/// 保留名加前缀。
pub fn sanitize_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let out = out.trim_matches(|c: char| c == ' ' || c == '.').to_string();
    if out.is_empty() {
        return "unnamed".to_string();
    }
    let first = out
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let reserved = matches!(
        first.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if reserved {
        format!("_{out}")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(pinyin: bool, replace: bool) -> NamingOptions {
        NamingOptions {
            pinyin,
            replace_spaces: replace,
            space_replacement: "-".to_string(),
        }
    }

    #[test]
    fn pinyin_joins_lowercase_plain() {
        let mut warnings = Vec::new();
        let name = process_name("按钮", &opts(true, true), &mut warnings);
        assert_eq!(name, "anniu");
        let name = process_name("图层A", &opts(true, true), &mut warnings);
        assert_eq!(name, "tucengA");
    }

    #[test]
    fn spaces_and_illegal_chars() {
        let mut warnings = Vec::new();
        assert_eq!(
            process_name("分组  A", &opts(false, true), &mut warnings),
            "分组-A"
        );
        assert_eq!(
            process_name("a/b:c", &opts(false, false), &mut warnings),
            "a_b_c"
        );
    }

    #[test]
    fn reserved_and_empty() {
        assert_eq!(sanitize_name("CON"), "_CON");
        assert_eq!(sanitize_name("   "), "unnamed");
        assert_eq!(sanitize_name("x."), "x");
    }

    fn node(kind: NodeKind, name: &str, children: Vec<ExportNode>) -> ExportNode {
        ExportNode {
            kind,
            name: name.to_string(),
            final_name: String::new(),
            file_name: None,
            file_rel: None,
            baked_name: None,
            baked_rel: None,
            texture_uuid: None,
            sprite_uuid: None,
            baked_texture_uuid: None,
            baked_sprite_uuid: None,
            dir_rel: None,
            folder_uuid: None,
            group_id: None,
            parent_group_id: None,
            stable_id: 0,
            layer_index: None,
            member_indices: Vec::new(),
            z: 0,
            depth: 0,
            visible: true,
            active: true,
            opacity: 1.0,
            blend: editcore::BlendMode::Normal,
            bbox: Default::default(),
            size: (1, 1),
            center: (0.0, 0.0),
            pos: (0.0, 0.0),
            children,
            png_size: None,
            baked_size: None,
            mask_applied: false,
            clip_baked: false,
            parent_path: "/".to_string(),
        }
    }

    #[test]
    fn flat_prefix_does_not_repeat_ancestors() {
        // 组套组：按钮 > 子组 > btn_ok。一维前缀必须是「按钮-子组-btn_ok」；
        // 不能把已带完整前缀的组名再当祖先拼一次（用户报的大量重复文件名）。
        let mut nodes = vec![node(
            NodeKind::Group,
            "按钮",
            vec![node(
                NodeKind::Group,
                "子组",
                vec![node(NodeKind::Layer, "btn_ok", Vec::new())],
            )],
        )];
        let mut namespaces: HashMap<String, NameSpace> = HashMap::new();
        namespaces.entry("images".to_string()).or_default();
        let mut folders = Vec::new();
        let mut warnings = Vec::new();
        plan_nodes(
            &mut nodes,
            "images",
            &[],
            true,
            &opts(false, false),
            false,
            "rk",
            &mut namespaces,
            &mut folders,
            &mut warnings,
        );
        assert_eq!(nodes[0].final_name, "按钮");
        assert_eq!(nodes[0].children[0].final_name, "按钮-子组");
        assert_eq!(
            nodes[0].children[0].children[0].file_rel.as_deref(),
            Some("images/按钮-子组-btn_ok.png")
        );
    }
}
