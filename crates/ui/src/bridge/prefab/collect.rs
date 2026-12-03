//! 范围过滤 + 分组树 + z 排序 + 坐标换算（设计方案 4.4 / 4.6）。

use std::collections::HashSet;

use editcore::{BlendMode, Document, GroupId};

use super::{ExportOptions, ExportScope};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Group,
    Layer,
}

/// 左下原点、Y 向上的外接框（与 `psd-extract.js` 默认模式一致）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BBox {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl BBox {
    pub fn union(self, other: Self) -> Self {
        if self.width == 0 || self.height == 0 {
            return other;
        }
        if other.width == 0 || other.height == 0 {
            return self;
        }
        let left = self.x.min(other.x);
        let bottom = self.y.min(other.y);
        let right = (self.x + self.width as i32).max(other.x + other.width as i32);
        let top = (self.y + self.height as i32).max(other.y + other.height as i32);
        Self {
            x: left,
            y: bottom,
            width: (right - left).max(0) as u32,
            height: (top - bottom).max(0) as u32,
        }
    }

    pub fn center(&self) -> (f64, f64) {
        (
            self.x as f64 + self.width as f64 / 2.0,
            self.y as f64 + self.height as f64 / 2.0,
        )
    }
}

/// 导出树的一个节点。组与图层共用这一份结构：命名、烘焙、清单、prefab
/// 都只认它，避免「清单和 prefab 各算一遍」。
#[derive(Debug, Clone)]
pub struct ExportNode {
    pub kind: NodeKind,
    /// 原始名（prefab `_name` 用，保留原名）。
    pub name: String,
    /// 命名流水线后的名字（目录名 / PNG 文件名 / prefab 备用名）。
    pub final_name: String,
    /// 图层 PNG 文件名（不含扩展名）；组节点为 None。
    pub file_name: Option<String>,
    /// 图层 PNG 相对导出根的 POSIX 路径（`images/...png`）。
    pub file_rel: Option<String>,
    /// 组整组烘焙图文件名（不含扩展名）；未开启或图层节点为 None。
    pub baked_name: Option<String>,
    pub baked_rel: Option<String>,
    pub texture_uuid: Option<String>,
    pub sprite_uuid: Option<String>,
    pub baked_texture_uuid: Option<String>,
    pub baked_sprite_uuid: Option<String>,
    /// 组目录相对导出根的 POSIX 路径（tree 下的 `images/组名`）。
    pub dir_rel: Option<String>,
    pub folder_uuid: Option<String>,

    pub group_id: Option<GroupId>,
    /// 父组（清单的 `parentGroupId`）；顶层为 None。
    pub parent_group_id: Option<GroupId>,
    /// 稳定 id（图层 id 或组 id），fileId 哈希用。
    pub stable_id: u32,
    /// 图层在 `doc.layers` 的下标；组节点为 None。
    pub layer_index: Option<usize>,
    /// 组子树内所有被导出图层下标（升序）；图层节点为 [自身]。
    pub member_indices: Vec<usize>,

    /// 同级排序键：图层 = 自身下标；组 = 子树最小下标（4.4 第 7 条）。
    pub z: usize,
    pub depth: usize,
    pub visible: bool,
    /// 连祖先组后的最终显示态（prefab `_active`）。
    pub active: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    pub bbox: BBox,
    pub size: (u32, u32),
    pub center: (f64, f64),
    /// 相对父节点左下角的坐标（4.6）。
    pub pos: (f64, f64),
    pub children: Vec<ExportNode>,

    /// 实际写入 PNG 的尺寸（裁切后可能与 bbox 相同）。
    pub png_size: Option<(u32, u32)>,
    pub baked_size: Option<(u32, u32)>,
    pub mask_applied: bool,
    pub clip_baked: bool,
    /// 父组路径（清单用）；顶层为 "/"。
    pub parent_path: String,
}

#[derive(Debug, Clone)]
pub struct FolderEntry {
    pub rel: String,
    pub uuid: String,
}

#[derive(Debug, Clone)]
pub struct ExportModel {
    pub canvas: (u32, u32),
    pub source_name: String,
    pub source_stem: String,
    pub total_doc_layers: usize,
    pub options: ExportOptions,
    pub nodes: Vec<ExportNode>,
    pub folders: Vec<FolderEntry>,
    pub warnings: Vec<String>,
    pub layer_count: usize,
    pub bake_count: usize,
    /// uuid 的资源标识（源文件绝对路径；无源文件时用 stem + 画布尺寸）。
    pub res_key: String,
    pub prefab_stem: String,
    pub prefab_rel: String,
    pub prefab_uuid: String,
    pub json_uuid: String,
}

/// 一个范围的计数（窗口打开时刷新「将导出 N 个图层 / M 个分组」）。
#[derive(Debug, Clone, Copy, Default)]
pub struct ScopeSummary {
    pub layers: usize,
    pub groups: usize,
}

/// 只读统计某个范围会导出多少图层 / 分组。`prefab_export_info` 用它，
/// 不构造整棵树，避免打开窗口就克隆文档。
pub fn summarize(
    doc: &Document,
    scope: ExportScope,
    selected: &[usize],
    selected_groups: &[GroupId],
) -> ScopeSummary {
    let (layers, groups) = included_sets(doc, scope, selected, selected_groups);
    ScopeSummary {
        layers: layers.len(),
        groups: groups.len(),
    }
}

pub fn collect(
    doc: &Document,
    options: &ExportOptions,
    selected: &[usize],
    selected_groups: &[GroupId],
) -> ExportModel {
    let (included, group_ids) = included_sets(doc, options.scope, selected, selected_groups);
    let included_set: HashSet<usize> = included.iter().copied().collect();
    let canvas_h = doc.canvas.height as i32;
    let mut warnings = Vec::new();

    let mut top: Vec<ExportNode> = Vec::new();
    // 未分组的被导出图层。
    for &index in &included {
        let layer = &doc.layers[index];
        if layer.group.is_none() {
            if let Some(node) = build_layer(
                doc,
                index,
                0,
                "/",
                true,
                canvas_h,
                &included_set,
                &mut warnings,
            ) {
                top.push(node);
            }
        }
    }
    // 顶层组（parent = None 且子树里有被导出图层）。
    for group in &doc.groups {
        if group.parent.is_none() && group_ids.contains(&group.id) {
            if let Some(node) = build_group(
                doc,
                group.id,
                0,
                "/",
                true,
                canvas_h,
                &included_set,
                &group_ids,
                &mut warnings,
            ) {
                top.push(node);
            }
        }
    }
    top.sort_by_key(|node| node.z);
    // 根节点左下角固定 (0,0)，子节点坐标 = 自身中心/左下角（画布坐标）。
    for node in &mut top {
        node.pos = match node.kind {
            NodeKind::Group => (node.bbox.x as f64, node.bbox.y as f64),
            NodeKind::Layer => node.center,
        };
    }

    let layer_count = top.iter().map(count_layers).sum();
    let group_count = top.iter().map(count_groups).sum();
    let bake_count = if options.bake_groups { group_count } else { 0 };

    let source_name = doc
        .source
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let source_stem = doc
        .source
        .as_ref()
        .and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "untitled".to_string());
    let res_key = doc
        .source
        .as_ref()
        .map(|p| p.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{source_stem}|{}x{}", doc.canvas.width, doc.canvas.height));

    let mut model = ExportModel {
        canvas: (doc.canvas.width, doc.canvas.height),
        source_name,
        source_stem,
        total_doc_layers: doc.layers.len(),
        options: options.clone(),
        nodes: top,
        folders: Vec::new(),
        warnings,
        layer_count,
        bake_count,
        res_key,
        prefab_stem: String::new(),
        prefab_rel: String::new(),
        prefab_uuid: String::new(),
        json_uuid: String::new(),
    };
    model.prefab_stem = model.source_stem.clone();
    model
}

fn count_layers(node: &ExportNode) -> usize {
    match node.kind {
        NodeKind::Layer => 1,
        NodeKind::Group => node.children.iter().map(count_layers).sum(),
    }
}

fn count_groups(node: &ExportNode) -> usize {
    match node.kind {
        NodeKind::Layer => 0,
        NodeKind::Group => 1 + node.children.iter().map(count_groups).sum::<usize>(),
    }
}

/// 解析范围 → (被导出的层下标升序, 需要出现的组 id)。
fn included_sets(
    doc: &Document,
    scope: ExportScope,
    selected: &[usize],
    selected_groups: &[GroupId],
) -> (Vec<usize>, HashSet<GroupId>) {
    let selected_set: HashSet<usize> = selected.iter().copied().collect();
    // 多组同时选中：每个选中组的整棵子树都并入（`selected` 里只有非影子
    // 成员，组样式的处理仍需要子树里的影子层）。
    let mut subtree: HashSet<usize> = HashSet::new();
    for &gid in selected_groups {
        subtree.extend(doc.group_subtree_layers(gid));
    }

    let mut layers = Vec::new();
    for (index, layer) in doc.layers.iter().enumerate() {
        // synthetic 影子层永远不导出（PSD 组样式的派生替身）。
        if layer.synthetic {
            continue;
        }
        if layer.bounds().is_empty() {
            continue;
        }
        let keep = match scope {
            ExportScope::All => true,
            ExportScope::Visible => layer.visible && groups_visible(doc, layer.group),
            ExportScope::Selected => {
                selected_set.contains(&index) || subtree.contains(&index)
            }
        };
        if keep {
            layers.push(index);
        }
    }
    layers.sort_unstable();

    let mut groups = HashSet::new();
    for &index in &layers {
        let mut parent = doc.layers[index].group;
        while let Some(gid) = parent {
            if !groups.insert(gid) {
                break;
            }
            parent = doc
                .groups
                .iter()
                .find(|g| g.id == gid)
                .and_then(|g| g.parent);
        }
    }
    (layers, groups)
}

#[allow(clippy::too_many_arguments)]
fn build_group(
    doc: &Document,
    gid: GroupId,
    depth: usize,
    parent_path: &str,
    ancestor_visible: bool,
    canvas_h: i32,
    included: &HashSet<usize>,
    group_ids: &HashSet<GroupId>,
    warnings: &mut Vec<String>,
) -> Option<ExportNode> {
    let group = doc.groups.iter().find(|g| g.id == gid)?;
    let self_path = if parent_path == "/" {
        format!("/{}", group.name)
    } else {
        format!("{parent_path}/{}", group.name)
    };
    let active = ancestor_visible && group.visible;

    let mut children: Vec<ExportNode> = Vec::new();
    // 直属图层。
    for (index, layer) in doc.layers.iter().enumerate() {
        if layer.group == Some(gid) && included.contains(&index) {
            if let Some(node) = build_layer(
                doc,
                index,
                depth + 1,
                &self_path,
                active,
                canvas_h,
                included,
                warnings,
            ) {
                children.push(node);
            }
        }
    }
    // 直属子组。
    for child in &doc.groups {
        if child.parent == Some(gid) && group_ids.contains(&child.id) {
            if let Some(node) = build_group(
                doc,
                child.id,
                depth + 1,
                &self_path,
                active,
                canvas_h,
                included,
                group_ids,
                warnings,
            ) {
                children.push(node);
            }
        }
    }
    if children.is_empty() {
        return None;
    }
    children.sort_by_key(|node| node.z);

    let mut member_indices: Vec<usize> = Vec::new();
    let mut bbox = BBox::default();
    for child in &children {
        member_indices.extend(child.member_indices.iter().copied());
        bbox = bbox.union(child.bbox);
    }
    member_indices.sort_unstable();
    member_indices.dedup();
    let z = member_indices.first().copied().unwrap_or(0);

    // 非连续组：子树外还有被导出图层夹在中间 → 收缩会改变 z 序，报一条。
    if let (Some(&min), Some(&max)) = (member_indices.first(), member_indices.last()) {
        let member_set: HashSet<usize> = member_indices.iter().copied().collect();
        let interleaved = (min..=max).any(|i| included.contains(&i) && !member_set.contains(&i));
        if interleaved {
            warnings.push(format!(
                "组「{}」的成员在图层栈里不连续，prefab 会收缩成连续块，画布 z 序可能不完全一致",
                group.name
            ));
        }
    }

    if !group.blend.is_normal() {
        warnings.push(format!(
            "组「{}」的混合模式为 {}，Cocos 2.4 不支持组级混合，按正常导出",
            group.name,
            group.blend.label()
        ));
    }

    // 子节点坐标改成相对本组左下角（4.6）。
    let origin_x = bbox.x as f64;
    let origin_y = bbox.y as f64;
    for child in &mut children {
        child.pos = match child.kind {
            NodeKind::Group => (
                child.bbox.x as f64 - origin_x,
                child.bbox.y as f64 - origin_y,
            ),
            NodeKind::Layer => (child.center.0 - origin_x, child.center.1 - origin_y),
        };
    }

    let (cx, cy) = bbox.center();
    Some(ExportNode {
        kind: NodeKind::Group,
        name: group.name.clone(),
        final_name: group.name.clone(),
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
        group_id: Some(gid),
        parent_group_id: group.parent,
        stable_id: gid,
        layer_index: None,
        member_indices,
        z,
        depth,
        visible: group.visible,
        active,
        opacity: group.opacity,
        blend: group.blend,
        bbox,
        size: (bbox.width, bbox.height),
        center: (cx, cy),
        // 父节点坐标在父级构建时统一改写。
        pos: (bbox.x as f64, bbox.y as f64),
        children,
        png_size: None,
        baked_size: None,
        mask_applied: false,
        clip_baked: false,
        parent_path: parent_path.to_string(),
    })
}

#[allow(clippy::too_many_arguments)]
fn build_layer(
    doc: &Document,
    index: usize,
    depth: usize,
    parent_path: &str,
    ancestor_visible: bool,
    canvas_h: i32,
    included: &HashSet<usize>,
    warnings: &mut Vec<String>,
) -> Option<ExportNode> {
    let layer = doc.layers.get(index)?;
    let rect = layer.bounds();
    if rect.is_empty() {
        warnings.push(format!("图层「{}」尺寸为 0，已跳过", layer.name));
        return None;
    }
    let bbox = BBox {
        x: rect.x,
        y: canvas_h - rect.bottom(),
        width: rect.width,
        height: rect.height,
    };
    let (cx, cy) = bbox.center();

    let mut clip_baked = false;
    if layer.clipping {
        if let Some(base) = clip_base_index(doc, index) {
            if included.contains(&base) {
                clip_baked = true;
            } else {
                warnings.push(format!(
                    "图层「{}」的剪贴基底不在导出集合内，未烘焙剪贴蒙版",
                    layer.name
                ));
            }
        } else {
            warnings.push(format!(
                "图层「{}」是剪贴层但找不到基底，未烘焙剪贴蒙版",
                layer.name
            ));
        }
    }
    if !layer.blend.is_normal() {
        warnings.push(format!(
            "图层「{}」的混合模式为 {}，Cocos 2.4 导出为 Normal",
            layer.name,
            layer.blend.label()
        ));
    }

    Some(ExportNode {
        kind: NodeKind::Layer,
        name: layer.name.clone(),
        final_name: layer.name.clone(),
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
        group_id: layer.group,
        parent_group_id: layer.group,
        stable_id: layer.id,
        layer_index: Some(index),
        member_indices: vec![index],
        z: index,
        depth,
        visible: layer.visible,
        active: ancestor_visible && layer.visible,
        opacity: layer.opacity,
        blend: layer.blend,
        bbox,
        size: (bbox.width, bbox.height),
        center: (cx, cy),
        pos: (cx, cy),
        children: Vec::new(),
        png_size: None,
        baked_size: None,
        mask_applied: layer.mask.is_some(),
        clip_baked,
        parent_path: parent_path.to_string(),
    })
}

fn groups_visible(doc: &Document, mut parent: Option<GroupId>) -> bool {
    while let Some(gid) = parent {
        let Some(group) = doc.groups.iter().find(|g| g.id == gid) else {
            return false;
        };
        if !group.visible {
            return false;
        }
        parent = group.parent;
    }
    true
}

/// 剪贴链基底：同一组内、下方最近的第一个非剪贴层。
pub fn clip_base_index(doc: &Document, index: usize) -> Option<usize> {
    let layer = doc.layers.get(index)?;
    if !layer.clipping {
        return None;
    }
    let gid = layer.group;
    doc.layers[..index]
        .iter()
        .enumerate()
        .rev()
        .take_while(|(_, l)| l.group == gid)
        .find(|(_, l)| !l.clipping)
        .map(|(i, _)| i)
}

/// 当前选项下导出的 PNG 总数（进度分母）。
pub fn image_total(model: &ExportModel) -> u32 {
    (model.layer_count + model.bake_count) as u32
}


