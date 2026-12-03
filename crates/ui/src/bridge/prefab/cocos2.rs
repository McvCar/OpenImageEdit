//! Cocos Creator 2.4.15：PNG / 文件夹 / prefab / json 的 `.meta` 与 `.prefab`。
//!
//! 字段集合按本机 2.4.15 源码与真实工程逐项核对，见设计方案 4.9 / 4.10。

use std::path::Path;

use serde_json::{json, Map, Value};

use super::collect::{ExportModel, ExportNode, NodeKind};
use super::{uuid, ExportError};
use crate::bridge::atomic_write;

/// 内置 2D Sprite 材质（2.4.15 工程默认值）。
const BUILTIN_SPRITE_MATERIAL: &str = "eca5d2f2-8ef6-41c2-bbe6-f9c79d09c432";

pub fn write_assets(model: &ExportModel, out: &Path) -> Result<(), ExportError> {
    // PNG 的 meta（图层 + 整组烘焙图）。
    walk_nodes(&model.nodes, &mut |node| {
        if let (Some(rel), Some(stem), Some(texture), Some(sprite)) = (
            &node.file_rel,
            &node.file_name,
            &node.texture_uuid,
            &node.sprite_uuid,
        ) {
            let size = node.png_size.unwrap_or(node.size);
            write_meta(
                out,
                &format!("{rel}.meta"),
                &png_meta(stem, texture, sprite, size.0, size.1),
            )?;
        }
        if let (Some(rel), Some(stem), Some(texture), Some(sprite)) = (
            &node.baked_rel,
            &node.baked_name,
            &node.baked_texture_uuid,
            &node.baked_sprite_uuid,
        ) {
            let size = node.baked_size.unwrap_or(node.size);
            write_meta(
                out,
                &format!("{rel}.meta"),
                &png_meta(stem, texture, sprite, size.0, size.1),
            )?;
        }
        Ok(())
    })?;

    // 文件夹 meta（images/ 与每个组目录；导出根自身不生成）。
    for folder in &model.folders {
        write_meta(
            out,
            &format!("{}.meta", folder.rel),
            &folder_meta(&folder.uuid),
        )?;
    }

    // prefab 与清单 meta。
    write_meta(
        out,
        &format!("{}.meta", model.prefab_rel),
        &prefab_meta(&model.prefab_uuid),
    )?;
    write_meta(out, "psd-layers.json.meta", &json_meta(&model.json_uuid))?;

    // prefab 本体。
    let prefab = build_prefab(model);
    let text = serde_json::to_string_pretty(&prefab)
        .map_err(|e| format!("生成 prefab 失败：{e}"))?;
    atomic_write(&out.join(&model.prefab_rel), text.as_bytes())?;
    Ok(())
}

fn walk_nodes(
    nodes: &[ExportNode],
    f: &mut dyn FnMut(&ExportNode) -> Result<(), ExportError>,
) -> Result<(), ExportError> {
    for node in nodes {
        f(node)?;
        walk_nodes(&node.children, f)?;
    }
    Ok(())
}

fn write_meta(out: &Path, rel: &str, value: &Value) -> Result<(), ExportError> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| format!("生成 meta 失败（{rel}）：{e}"))?;
    atomic_write(&out.join(rel.replace('\\', "/")), text.as_bytes())?;
    Ok(())
}

fn png_meta(stem: &str, texture_uuid: &str, sprite_uuid: &str, width: u32, height: u32) -> Value {
    let mut sprite = Map::new();
    sprite.insert("ver".into(), json!("1.0.6"));
    sprite.insert("uuid".into(), json!(sprite_uuid));
    sprite.insert("importer".into(), json!("sprite-frame"));
    sprite.insert("rawTextureUuid".into(), json!(texture_uuid));
    sprite.insert("trimType".into(), json!("auto"));
    sprite.insert("trimThreshold".into(), json!(1));
    sprite.insert("rotated".into(), json!(false));
    sprite.insert("offsetX".into(), json!(0));
    sprite.insert("offsetY".into(), json!(0));
    sprite.insert("trimX".into(), json!(0));
    sprite.insert("trimY".into(), json!(0));
    sprite.insert("width".into(), json!(width));
    sprite.insert("height".into(), json!(height));
    sprite.insert("rawWidth".into(), json!(width));
    sprite.insert("rawHeight".into(), json!(height));
    sprite.insert("borderTop".into(), json!(0));
    sprite.insert("borderBottom".into(), json!(0));
    sprite.insert("borderLeft".into(), json!(0));
    sprite.insert("borderRight".into(), json!(0));
    sprite.insert("subMetas".into(), json!({}));

    let mut sub_metas = Map::new();
    sub_metas.insert(stem.to_string(), Value::Object(sprite));

    let mut root = Map::new();
    root.insert("ver".into(), json!("2.3.7"));
    root.insert("uuid".into(), json!(texture_uuid));
    root.insert("importer".into(), json!("texture"));
    root.insert("type".into(), json!("sprite"));
    root.insert("wrapMode".into(), json!("clamp"));
    root.insert("filterMode".into(), json!("bilinear"));
    root.insert("premultiplyAlpha".into(), json!(false));
    root.insert("genMipmaps".into(), json!(false));
    root.insert("packable".into(), json!(true));
    root.insert("width".into(), json!(width));
    root.insert("height".into(), json!(height));
    root.insert("platformSettings".into(), json!({}));
    root.insert("subMetas".into(), Value::Object(sub_metas));
    Value::Object(root)
}

fn folder_meta(uuid: &str) -> Value {
    json!({
        "ver": "1.1.3",
        "uuid": uuid,
        "importer": "folder",
        "isBundle": false,
        "bundleName": "",
        "priority": 1,
        "compressionType": {},
        "optimizeHotUpdate": {},
        "inlineSpriteFrames": {},
        "isRemoteBundle": {},
        "subMetas": {},
    })
}

fn prefab_meta(uuid: &str) -> Value {
    json!({
        "ver": "1.3.2",
        "uuid": uuid,
        "importer": "prefab",
        "optimizationPolicy": "AUTO",
        "asyncLoadAssets": false,
        "readonly": false,
        "subMetas": {},
    })
}

fn json_meta(uuid: &str) -> Value {
    json!({
        "ver": "1.0.2",
        "uuid": uuid,
        "importer": "json",
        "subMetas": {},
    })
}

struct NodeSpec<'a> {
    name: &'a str,
    active: bool,
    opacity: f32,
    size: (u32, u32),
    anchor: (f64, f64),
    pos: (f64, f64),
    file_id: String,
    sprite_uuid: Option<&'a str>,
    children: &'a [ExportNode],
}

fn build_prefab(model: &ExportModel) -> Value {
    let mut arena: Vec<Value> = Vec::new();
    // 0 号位固定是 cc.Prefab 资源本体，节点从 1 开始。
    arena.push(Value::Null);
    let root_spec = NodeSpec {
        name: if model.prefab_stem.is_empty() {
            "unnamed"
        } else {
            &model.prefab_stem
        },
        active: true,
        opacity: 1.0,
        size: model.canvas,
        anchor: (0.0, 0.0),
        pos: (0.0, 0.0),
        file_id: String::new(),
        sprite_uuid: None,
        children: &model.nodes,
    };
    let root_idx = push_node(&mut arena, None, &root_spec, 0, model, "/");
    arena[0] = json!({
        "__type__": "cc.Prefab",
        "_name": "",
        "_objFlags": 0,
        "_native": "",
        "data": { "__id__": root_idx },
        "optimizationPolicy": 0,
        "asyncLoadAssets": false,
        "readonly": false,
    });
    Value::Array(arena)
}

fn push_node(
    arena: &mut Vec<Value>,
    parent: Option<usize>,
    spec: &NodeSpec<'_>,
    root_idx: usize,
    model: &ExportModel,
    node_path: &str,
) -> usize {
    let index = arena.len();
    arena.push(Value::Null);

    let mut child_ids = Vec::with_capacity(spec.children.len());
    for child in spec.children {
        let child_path = format!("{node_path}/{}", child.name);
        let child_spec = node_spec(child, model, &child_path);
        child_ids.push(push_node(
            arena,
            Some(index),
            &child_spec,
            root_idx,
            model,
            &child_path,
        ));
    }

    let mut components = Vec::new();
    if let Some(sprite_uuid) = spec.sprite_uuid {
        components.push(json!({ "__id__": arena.len() }));
        arena.push(sprite_component(index, sprite_uuid));
    }

    let prefab_info = arena.len();
    arena.push(json!({
        "__type__": "cc.PrefabInfo",
        "root": { "__id__": root_idx },
        "asset": { "__id__": 0 },
        "fileId": spec.file_id,
        "sync": false,
    }));

    arena[index] = json!({
        "__type__": "cc.Node",
        "_name": spec.name,
        "_objFlags": 0,
        "_parent": parent.map_or(Value::Null, |p| json!({ "__id__": p })),
        "_children": child_ids
            .iter()
            .map(|id| json!({ "__id__": id }))
            .collect::<Vec<_>>(),
        "_active": spec.active,
        "_components": components,
        "_prefab": { "__id__": prefab_info },
        "_opacity": (spec.opacity.clamp(0.0, 1.0) * 255.0).round() as i32,
        "_color": { "__type__": "cc.Color", "r": 255, "g": 255, "b": 255, "a": 255 },
        "_contentSize": {
            "__type__": "cc.Size",
            "width": spec.size.0,
            "height": spec.size.1,
        },
        "_anchorPoint": {
            "__type__": "cc.Vec2",
            "x": spec.anchor.0,
            "y": spec.anchor.1,
        },
        "_trs": {
            "__type__": "TypedArray",
            "ctor": "Float64Array",
            "array": [spec.pos.0, spec.pos.1, 0, 0, 0, 0, 1, 1, 1, 1],
        },
        "_eulerAngles": { "__type__": "cc.Vec3", "x": 0, "y": 0, "z": 0 },
        "_skewX": 0,
        "_skewY": 0,
        "_is3DNode": false,
        "_groupIndex": 0,
        "groupIndex": 0,
        "_id": "",
    });
    index
}

fn node_spec<'a>(node: &'a ExportNode, model: &ExportModel, path: &str) -> NodeSpec<'a> {
    let file_id = if node.kind == NodeKind::Group {
        uuid::file_id(&model.res_key, path, node.stable_id)
    } else {
        uuid::file_id(&model.res_key, path, node.stable_id)
    };
    if node.kind == NodeKind::Group {
        NodeSpec {
            name: non_empty(&node.name),
            active: node.active,
            opacity: node.opacity,
            size: node.size,
            anchor: (0.0, 0.0),
            pos: node.pos,
            file_id,
            sprite_uuid: None,
            children: &node.children,
        }
    } else {
        NodeSpec {
            name: non_empty(&node.name),
            active: node.active,
            // 图层 PNG 已烘进自身不透明度，节点上不再重复设置，避免双重变淡。
            opacity: 1.0,
            size: node.png_size.unwrap_or(node.size),
            anchor: (0.5, 0.5),
            pos: node.pos,
            file_id,
            sprite_uuid: node.sprite_uuid.as_deref(),
            children: &[],
        }
    }
}

fn non_empty(value: &str) -> &str {
    if value.is_empty() {
        "unnamed"
    } else {
        value
    }
}

fn sprite_component(node_index: usize, sprite_uuid: &str) -> Value {
    json!({
        "__type__": "cc.Sprite",
        "_name": "",
        "_objFlags": 0,
        "node": { "__id__": node_index },
        "_enabled": true,
        "_materials": [ { "__uuid__": BUILTIN_SPRITE_MATERIAL } ],
        "_srcBlendFactor": 770,
        "_dstBlendFactor": 771,
        "_spriteFrame": { "__uuid__": sprite_uuid },
        "_type": 0,
        "_sizeMode": 0,
        "_fillType": 0,
        "_fillCenter": { "__type__": "cc.Vec2", "x": 0, "y": 0 },
        "_fillStart": 0,
        "_fillRange": 0,
        "_isTrimmedMode": true,
        "_atlas": null,
        "_id": "",
    })
}
