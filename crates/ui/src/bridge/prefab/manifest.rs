//! 两个人类/程序可读清单：`psd-layers.json` 与 `psd-tree.txt`。

use std::fmt::Write as _;

use serde_json::{json, Map, Value};

use super::collect::{ExportModel, ExportNode, NodeKind};
use super::ExportError;
use crate::bridge::atomic_write;

/// `write_tree = false`（json-only）时不写人类可读的 `psd-tree.txt`。
pub fn write(model: &ExportModel, write_tree: bool) -> Result<(), ExportError> {
    let out = &model.options.output_dir;
    let mut layers = Vec::new();
    let mut index = 0usize;
    for node in model.nodes.iter().rev() {
        push_node(node, &mut layers, &mut index);
    }

    let naming = &model.options.naming;
    let value = json!({
        "generator": "ImageEdit",
        "generatorVersion": "1.0",
        "engine": model.options.engine,
        "engineVersion": model.options.version,
        "scope": model.options.scope.key(),
        "fileLayout": model.options.file_layout.key(),
        "naming": {
            "pinyin": naming.pinyin,
            "replaceSpaces": naming.replace_spaces,
            "spaceReplacement": naming.space_replacement,
        },
        "bakeGroups": model.options.bake_groups,
        "sourceFile": if model.source_name.is_empty() {
            model.source_stem.clone()
        } else {
            model.source_name.clone()
        },
        "psdSize": { "width": model.canvas.0, "height": model.canvas.1 },
        "canvas": { "width": model.canvas.0, "height": model.canvas.1 },
        "coordinateSystem": { "origin": "bottom-left", "yAxis": "up" },
        "totalLayers": model.total_doc_layers,
        "exportedImages": model.layer_count,
        "exportedGroupImages": model.bake_count,
        "layers": layers,
    });
    let text = serde_json::to_string_pretty(&value)
        .map_err(|e| format!("生成 psd-layers.json 失败：{e}"))?;
    atomic_write(&out.join("psd-layers.json"), text.as_bytes())?;

    if !write_tree {
        return Ok(());
    }

    let mut tree = String::new();
    let _ = writeln!(
        tree,
        "画布 size: {}x{}",
        model.canvas.0, model.canvas.1
    );
    for node in model.nodes.iter().rev() {
        push_tree(node, &mut tree);
    }
    atomic_write(&out.join("psd-tree.txt"), tree.as_bytes())?;
    Ok(())
}

fn push_node(node: &ExportNode, out: &mut Vec<Value>, index: &mut usize) {
    let is_group = node.kind == NodeKind::Group;
    let mut entry = Map::new();
    entry.insert("index".into(), json!(*index));
    entry.insert("z".into(), json!(node.z));
    entry.insert("id".into(), json!(node.stable_id));
    entry.insert(
        "type".into(),
        json!(if is_group { "group" } else { "layer" }),
    );
    entry.insert("groupId".into(), json!(node.group_id.unwrap_or(0)));
    entry.insert("name".into(), json!(node.name));
    entry.insert("visible".into(), json!(node.visible));
    entry.insert("active".into(), json!(node.active));
    entry.insert("depth".into(), json!(node.depth));
    entry.insert("parentPath".into(), json!(node.parent_path));
    entry.insert("bbox".into(), bbox_json(node));
    entry.insert(
        "center".into(),
        json!({ "x": node.center.0, "y": node.center.1 }),
    );
    entry.insert(
        "size".into(),
        json!({ "width": node.size.0, "height": node.size.1 }),
    );
    // 图层 PNG 已把自身不透明度烘进 alpha（bake.rs），清单里写 100%，
    // 否则外部按清单渲染会再乘一次。组的不透明度烘焙在组图里、节点上仍
    // 保留原值（组节点没有 Sprite，不影响子节点）。
    let opacity = if is_group {
        (node.opacity.clamp(0.0, 1.0) * 100.0).round() as i32
    } else {
        100
    };
    entry.insert("opacity".into(), json!(opacity));
    entry.insert(
        "blend".into(),
        json!(format!("{:?}", node.blend).to_lowercase()),
    );
    entry.insert(
        "bakedImage".into(),
        node.baked_rel.as_ref().map_or(Value::Null, |v| json!(v)),
    );
    entry.insert(
        "bakedImageUuid".into(),
        node.baked_sprite_uuid
            .as_ref()
            .map_or(Value::Null, |v| json!(v)),
    );

    if is_group {
        entry.insert(
            "parentGroupId".into(),
            json!(node.parent_group_id.unwrap_or(0)),
        );
        entry.insert("exportedImage".into(), Value::Null);
        entry.insert("childrenCount".into(), json!(node.children.len()));
    } else {
        entry.insert(
            "parentGroupId".into(),
            json!(node.parent_group_id.unwrap_or(0)),
        );
        entry.insert("exportName".into(), json!(node.final_name));
        entry.insert("exportNameFinal".into(), json!(node.final_name));
        entry.insert(
            "exportedImage".into(),
            node.file_rel.as_ref().map_or(Value::Null, |v| json!(v)),
        );
        entry.insert(
            "imageUuid".into(),
            node.sprite_uuid.as_ref().map_or(Value::Null, |v| json!(v)),
        );
        entry.insert("maskApplied".into(), json!(node.mask_applied));
        entry.insert("clipBaked".into(), json!(node.clip_baked));
    }

    out.push(Value::Object(entry));
    *index += 1;
    for child in node.children.iter().rev() {
        push_node(child, out, index);
    }
}

fn bbox_json(node: &ExportNode) -> Value {
    json!({
        "x": node.bbox.x,
        "y": node.bbox.y,
        "width": node.bbox.width,
        "height": node.bbox.height,
    })
}

fn push_tree(node: &ExportNode, out: &mut String) {
    let indent = "  ".repeat(node.depth);
    let kind = if node.kind == NodeKind::Group {
        "组"
    } else {
        "图层"
    };
    let _ = writeln!(
        out,
        "{indent}- {}({kind}) size: {}x{}, center: {},{}",
        node.name,
        node.size.0,
        node.size.1,
        number(node.center.0),
        number(node.center.1)
    );
    for child in node.children.iter().rev() {
        push_tree(child, out);
    }
}

fn number(value: f64) -> String {
    if (value - value.round()).abs() < 1e-6 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}
