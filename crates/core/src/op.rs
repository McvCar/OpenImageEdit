// crates/core/src/op.rs
use super::*;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum EditError {
    #[error("layer index {0} out of range")]
    LayerIndex(usize),
    #[error("mark index {0} out of range")]
    MarkIndex(usize),
    #[error("selection is empty")]
    EmptySelection,
    #[error("crop rect is empty or outside the image")]
    EmptyCrop,
    #[error("target size must be at least 1x1")]
    InvalidCanvasSize,
    #[error("nothing to undo")]
    NothingToUndo,
    #[error("nothing to redo")]
    NothingToRedo,
    #[error("the base layer needs at least one other layer")]
    BaseRequired,
    #[error("layer group {0} not found")]
    GroupNotFound(GroupId),
    #[error("grouping needs at least two ordinary layers")]
    GroupNeedsTwoLayers,
    #[error("cannot move group {0} into its own subtree")]
    GroupCycle(GroupId),
    #[error("group contains a locked layer")]
    GroupLocked,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditOp {
    TransformDocument {
        transform: Transform,
    },
    CropDocument {
        from: Rect,
        to: Rect,
    },
    /// 裁剪到选区**轮廓**（不是包围盒）：画布缩到选区的包围盒，同时把
    /// 轮廓之外的像素按覆盖率清成透明 —— 椭圆/套索/羽化选区裁完是透明
    /// 外形，而不是一块矩形。base 与所有图层一起处理。
    /// 选区坐标是裁剪前的画布坐标；`from` 快照让 undo 精确还原。
    CropToSelection {
        from: DocumentSnapshot,
        selection: SelectionMask,
    },
    ResizeDocument {
        from: DocumentSnapshot,
        to: Size,
    },
    AddLayer {
        layer: Layer,
        index: usize,
    },
    RemoveLayer {
        layer: Layer,
        index: usize,
    },
    MoveLayer {
        from: usize,
        to: usize,
    },
    /// 全量排列快照（组块拖动排序等复杂重排）：两个序列都必须是
    /// `0..layers.len()` 的排列。apply 按 `to_order` 重排，undo 按
    /// `from_order` 还原 —— 比把块移动拆成一串 MoveLayer 可靠
    /// （逐成员移动会把块挤散，模拟验证过）。
    ReorderLayers {
        from_order: Vec<usize>,
        to_order: Vec<usize>,
    },
    SetVisible {
        index: usize,
        from: bool,
        to: bool,
    },
    /// 图层锁定开关（可撤销）。锁定的层拒绝移动 / 缩放 / 删除 / 排序，
    /// 现在它也进历史 —— 误锁一下能 Ctrl+Z 回来。
    SetLocked {
        index: usize,
        from: bool,
        to: bool,
    },
    SetOpacity {
        index: usize,
        from: f32,
        to: f32,
    },
    /// 图层混合模式（PS 面板顶部下拉）。进历史，可撤销。
    SetBlend {
        index: usize,
        from: BlendMode,
        to: BlendMode,
    },
    /// 组的混合模式：整组先合成、再按此模式盖到下层。
    SetGroupBlend {
        id: GroupId,
        from: BlendMode,
        to: BlendMode,
    },
    /// 组不透明度：整合成一次应用，不是乘进每个成员。
    SetGroupOpacity {
        id: GroupId,
        from: f32,
        to: f32,
    },
    /// PSD 的 `pass`（穿透）：成员直接与组下方混合，组不是隔离容器。
    SetGroupPassThrough {
        id: GroupId,
        from: bool,
        to: bool,
    },
    TranslateLayer {
        index: usize,
        from: (i32, i32),
        to: (i32, i32),
    },
    /// P0-1 参数化变换历史：from/to 只存参数 + `Arc<原图>` 的浅引用，
    /// 一条 op 取代整文档快照。P0-2 统一会话启用后，移动 / 缩放 / 旋转
    /// 全部汇流到这里；P0-1 期间 `ScaleLayer` 仍走 Lanczos3 适配层。
    SetLayerTransform {
        index: usize,
        from: Option<LayerTransform>,
        to: Option<LayerTransform>,
    },
    RenameLayer {
        index: usize,
        from: String,
        to: String,
    },
    /// 整份替换分组元数据（组数量很少，全量存最省事且撤销精确）。
    /// 与 `SetLayerGroup` 一起包进 `Batch`，就是一次可撤销的编组 / 解组。
    SetGroups {
        from: Vec<LayerGroup>,
        to: Vec<LayerGroup>,
    },
    /// 单层归属变更。`from`/`to` 都记下来，撤销时精确还原。
    SetLayerGroup {
        index: usize,
        from: Option<GroupId>,
        to: Option<GroupId>,
    },
    /// Non-destructive "delete selection pixels": the base pixels under the
    /// selection fade out (scaled by the mask's alpha coverage, so a feathered
    /// selection gets a soft edge) while layers stay untouched. The pre-op
    /// snapshot makes undo exact (same pattern as `ResizeDocument`).
    EraseBasePixels {
        from: DocumentSnapshot,
        selection: SelectionMask,
    },
    /// Scale a layer's image to `to` (Lanczos3) and move its top-left corner
    /// to `offset`, so handle-driven resizes anchor at the dragged corner /
    /// edge instead of always growing toward the bottom-right. The pre-op
    /// snapshot makes undo exact (same pattern as `ResizeDocument`).
    ScaleLayer {
        index: usize,
        from: DocumentSnapshot,
        to: Size,
        offset: (i32, i32),
        /// Handles dragged past the opposite edge: mirror the resampled
        /// bitmap on that axis (negative width / height in the UI).
        flip: (bool, bool),
    },
    /// Flip / rotate ONE layer's bitmap around its own centre (PS: with a
    /// layer selected, "flip horizontal" transforms that layer only, the
    /// base and the other layers stay put). The offset is untouched — the
    /// layer occupies the same box, its pixels are just mirrored inside it.
    /// Purely self-inverse for flips; rotations undo through `inverted()`.
    TransformLayer {
        index: usize,
        transform: Transform,
    },
    /// "删除背景"：像素清空成透明，图层条目本身保留（栈结构不变）。
    /// 撤销用快照精确还原。
    DeleteBase {
        from: DocumentSnapshot,
    },
    /// 显示 / 隐藏背景层（眼睛图标）。纯标志翻转，不走快照。
    SetBaseVisible {
        from: bool,
        to: bool,
    },
    /// Change the canvas resolution WITHOUT resampling any pixels: content
    /// keeps its size and is re-anchored to the center of the new canvas
    /// (clipped when shrinking, transparent padding when growing). The
    /// pre-op snapshot makes undo exact (same pattern as `ResizeDocument`).
    CanvasResize {
        from: DocumentSnapshot,
        to: Size,
    },
    /// Restyle / move / resize a markup layer. `index` is the **layer index**,
    /// `from`/`to` are the mark before and after (layer attributes untouched).
    UpdateMark {
        index: usize,
        from: Mark,
        to: Mark,
    },
    /// Bake a color adjustment into the target's pixels ("调整颜色" panel).
    /// Only the pre-op image of the scope is stored; redo recomputes
    /// `adjust(from)`, so a 50 MP base costs one extra image instead of two.
    AdjustPixels {
        target: AdjustTarget,
        from: RgbaImage,
        params: Adjust,
    },
    /// 像素级修补（污点修复 / 修复画笔 / 修补 / 油漆桶 / 渐变）：只保存
    /// 改动矩形内的前后两份位图。撤销/重做就是把那一块贴回去 —— 不必为
    /// 每一次涂抹留整图层快照。`rect` 是目标位图自己的坐标（base 用 view
    /// 换算后的坐标，图层用图层内坐标）。
    PixelPatch {
        target: AdjustTarget,
        rect: Rect,
        before: RgbaImage,
        after: RgbaImage,
    },
    /// 图层整体旋转（任意角度）：位图尺寸与左上角偏移都会变，直接存旋转
    /// 前后的整层状态，撤销/重做都是整体替换。
    /// 整层替换：位图 + 偏移 + 变换参数（旋转手柄落定、合并图层、栅格化
    /// 标记都走这条）。before/after 各存一份，撤销/重做都是整体替换。
    ReplaceLayer {
        index: usize,
        before: Layer,
        after: Layer,
    },
    /// 一串原子编辑当成**一条**历史：对齐 / 分布 / 批量显隐这类「一条命令
    /// 改多层」的操作走这里，Ctrl+Z 一次全部退回。
    ///
    /// apply 顺序执行，revert 逆序回滚；中途任何一步失败，已应用的部分先
    /// 回滚再报错，不留半截状态。
    Batch(Vec<EditOp>),
    /// Replace the whole selection (new marquee / invert / clear / move /
    /// resize). Selection is document state in PS and here too, so Ctrl+Z
    /// walks it back together with the pixel edits in one unified history.
    SetSelection {
        from: Option<SelectionState>,
        to: Option<SelectionState>,
    },
    /// 边界 / 平滑 / 羽化 参数调整。单独一种 op 是为了合并：数字框连点几
    /// 下箭头不该塞进五条历史（见 `History::push`）。
    SelectionOptions {
        from: SelOps,
        to: SelOps,
    },
}

impl EditOp {
    /// B5：本条历史持有的近似字节数（主要用于位图快照）。
    ///
    /// 精确字节不重要，量级才重要：T0-3 基线显示 4K 图 50 次擦除的工作集
    /// 峰值 2734MB，瓶颈就是快照类 op 各自持有整份 layers。这里按位图
    /// `w*h*4` 累加，让 History 能按字节预算淘汰最旧记录。
    pub fn estimated_bytes(&self) -> usize {
        fn snapshot_bytes(s: &DocumentSnapshot) -> usize {
            s.layers
                .iter()
                .map(|l| {
                    l.raster()
                        .map(|r| r.image.width() as usize * r.image.height() as usize * 4)
                        .unwrap_or(0)
                })
                .sum()
        }
        match self {
            EditOp::CropToSelection { from, .. }
            | EditOp::ResizeDocument { from, .. }
            | EditOp::EraseBasePixels { from, .. }
            | EditOp::ScaleLayer { from, .. } => snapshot_bytes(from),
            EditOp::AddLayer { layer, .. } | EditOp::RemoveLayer { layer, .. } => layer
                .raster()
                .map(|r| r.image.width() as usize * r.image.height() as usize * 4)
                .unwrap_or(0),
            EditOp::ReplaceLayer { before, after, .. } => {
                let b = before
                    .raster()
                    .map(|r| r.image.width() as usize * r.image.height() as usize * 4)
                    .unwrap_or(0);
                let a = after
                    .raster()
                    .map(|r| r.image.width() as usize * r.image.height() as usize * 4)
                    .unwrap_or(0);
                b + a
            }
            EditOp::Batch(ops) => ops.iter().map(|op| op.estimated_bytes()).sum(),
            _ => 0,
        }
    }

    /// 纯分组元数据操作不改像素：`Document::execute/undo/redo` 据此跳过
    /// `edit_epoch`，避免编组 / 解组把预览缓存与原生合成校准一起废掉。
    pub fn is_metadata_only(&self) -> bool {
        match self {
            EditOp::SetGroups { .. } | EditOp::SetLayerGroup { .. } => true,
            EditOp::Batch(ops) => ops.iter().all(|op| op.is_metadata_only()),
            _ => false,
        }
    }

    /// 图层渲染缓存（合成器按层缓存的预览缩放位图、面板缩略图缓存）是否
    /// 需要失效。显隐 / 锁定 / 不透明度 / 混合模式 / 重命名 / 归组 / 选区
    /// 这类「不碰位图也不碰层表结构」的操作返回 false：
    /// * 缩略图是图层自身位图的缩放，与可见性 / 不透明度 / 锁定无关；
    /// * 合成器的缩放位图按层内容缓存，不透明度在混合时现算，偏移在落位
    ///   时现算 —— 大 PSD 上开关一次眼睛不再触发几百次全尺寸重采样。
    /// 层表结构变化（增删 / 排序）必须返回 true：合成器的缓存槽按下标
    /// 对位，层序一换槽里就是别的层了。
    pub fn invalidates_layer_caches(&self) -> bool {
        match self {
            EditOp::SetVisible { .. }
            | EditOp::SetLocked { .. }
            | EditOp::SetOpacity { .. }
            | EditOp::SetBlend { .. }
            | EditOp::SetGroupBlend { .. }
            | EditOp::SetGroupOpacity { .. }
            | EditOp::SetGroupPassThrough { .. }
            | EditOp::TranslateLayer { .. }
            | EditOp::RenameLayer { .. }
            | EditOp::SetGroups { .. }
            | EditOp::SetLayerGroup { .. }
            | EditOp::SetBaseVisible { .. }
            | EditOp::SetSelection { .. }
            | EditOp::SelectionOptions { .. } => false,
            EditOp::Batch(ops) => ops.iter().any(|op| op.invalidates_layer_caches()),
            _ => true,
        }
    }

    /// 面板缩略图（按「图层 id + thumb_epoch」缓存）是否需要失效。
    /// 只关心**已存在图层的位图内容**：增删 / 重排 / 移动图层不改变任何
    /// 一张已有位图，缩略图可以原样复用。否则「删掉 1 个图层」会把几百
    /// 张缩略图全部重采样重写盘，同步阻塞 UI（用户报的删除卡顿）。
    pub fn invalidates_thumbnails(&self) -> bool {
        match self {
            EditOp::AddLayer { .. }
            | EditOp::RemoveLayer { .. }
            | EditOp::MoveLayer { .. }
            | EditOp::ReorderLayers { .. } => false,
            EditOp::Batch(ops) => ops.iter().any(|op| op.invalidates_thumbnails()),
            other => other.invalidates_layer_caches(),
        }
    }

    pub fn apply(&self, doc: &mut Document) -> Result<(), EditError> {
        match self {
            EditOp::TransformDocument { transform } => {
                transform_document(doc, *transform);
                // 坐标空间翻了/转了，旧的 alpha 覆盖图立刻就是错的：宁可
                // 让选区消失，也别让它指向错位的一块区域。
                doc.selection = None;
                Ok(())
            }
            EditOp::CropDocument { to, .. } => {
                apply_view(doc, *to);
                doc.selection = None;
                Ok(())
            }
            EditOp::CropToSelection { selection, .. } => {
                // 顺序很重要：先按**裁剪前**的画布坐标挖掉轮廓外的像素，
                // 再动 view（一旦 apply_view 改了原点，坐标就对不上了）。
                clear_outside_selection(doc, selection);
                let canvas_rect = Rect::new(0, 0, doc.canvas.width, doc.canvas.height);
                let area = selection
                    .bounds
                    .intersect(canvas_rect)
                    .ok_or(EditError::EmptyCrop)?;
                apply_view(
                    doc,
                    Rect::new(
                        doc.view.x + area.x,
                        doc.view.y + area.y,
                        area.width,
                        area.height,
                    ),
                );
                doc.selection = None;
                Ok(())
            }
            EditOp::ResizeDocument { to, .. } => {
                apply_resize(doc, *to);
                doc.selection = None;
                Ok(())
            }
            EditOp::AddLayer { layer, index } => {
                // 背景层恒占 0 号位：往 0 号插入会把背景挤到 1 号，破坏
                // 「layers[0] 是背景」这条不变量。
                if *index == 0 || *index > doc.layers.len() {
                    return Err(EditError::LayerIndex(*index));
                }
                doc.layers.insert(*index, layer.clone());
                Ok(())
            }
            EditOp::RemoveLayer { index, .. } => {
                if *index == 0 || *index >= doc.layers.len() {
                    return Err(EditError::LayerIndex(*index));
                }
                doc.layers.remove(*index);
                Ok(())
            }
            EditOp::MoveLayer { from, to } => {
                if *from >= doc.layers.len() || *to >= doc.layers.len() || *from == 0 || *to == 0 {
                    return Err(EditError::LayerIndex((*from).max(*to)));
                }
                let layer = doc.layers.remove(*from);
                doc.layers.insert(*to, layer);
                Ok(())
            }
            EditOp::ReorderLayers { to_order, .. } => {
                if to_order.len() != doc.layers.len() || !is_permutation(to_order) {
                    return Err(EditError::LayerIndex(doc.layers.len()));
                }
                let reordered: Vec<_> = to_order.iter().map(|&i| doc.layers[i].clone()).collect();
                doc.layers = reordered;
                Ok(())
            }
            EditOp::SetVisible { index, to, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.visible = *to;
                Ok(())
            }
            EditOp::SetLocked { index, to, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.locked = *to;
                Ok(())
            }
            EditOp::SetOpacity { index, to, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.opacity = to.clamp(0.0, 1.0);
                Ok(())
            }
            EditOp::SetBlend { index, to, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.blend = *to;
                Ok(())
            }
            EditOp::SetGroupBlend { id, to, .. } => {
                let group = doc
                    .groups
                    .iter_mut()
                    .find(|g| g.id == *id)
                    .ok_or(EditError::GroupNotFound(*id))?;
                group.blend = *to;
                Ok(())
            }
            EditOp::SetGroupOpacity { id, to, .. } => {
                let group = doc
                    .groups
                    .iter_mut()
                    .find(|g| g.id == *id)
                    .ok_or(EditError::GroupNotFound(*id))?;
                group.opacity = to.clamp(0.0, 1.0);
                Ok(())
            }
            EditOp::SetGroupPassThrough { id, to, .. } => {
                let group = doc
                    .groups
                    .iter_mut()
                    .find(|g| g.id == *id)
                    .ok_or(EditError::GroupNotFound(*id))?;
                group.pass_through = *to;
                Ok(())
            }
            EditOp::TranslateLayer { index, from, to } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                // 位图层的 `offset` 是绝对坐标；标记图层没有 offset，按
                // from → to 的差值平移几何。
                match &mut layer.content {
                    LayerContent::Raster(r) => r.offset = *to,
                    LayerContent::Mark(m) => {
                        *m = m.translated((to.0 - from.0) as f32, (to.1 - from.1) as f32);
                    }
                }
                Ok(())
            }
            EditOp::SetLayerTransform { index, to, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                if !layer.is_raster() {
                    return Err(EditError::LayerIndex(*index));
                }
                match to {
                    Some(t) => {
                        // P0-2b2：统一用兼容后端，落定像素与旧三条路径逐像素一致。
                        let (image, offset) = t.render_compatible();
                        layer.set_transform_pixels(image, offset, t.clone());
                    }
                    None => layer.ensure_baked(),
                }
                Ok(())
            }
            EditOp::RenameLayer { index, to, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.name = to.clone();
                Ok(())
            }
            EditOp::SetGroups { to, .. } => {
                doc.groups = to.clone();
                Ok(())
            }
            EditOp::SetLayerGroup { index, to, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.group = *to;
                Ok(())
            }
            EditOp::EraseBasePixels { selection, .. } => {
                erase_base_pixels(doc, selection);
                Ok(())
            }
            EditOp::ScaleLayer {
                index,
                from,
                to,
                offset,
                flip,
            } => {
                if to.width < 1 || to.height < 1 {
                    return Err(EditError::InvalidCanvasSize);
                }
                // P0-1 非破坏性缩放：旧实现每次都对「当前 image」再采一次，
                // 缩小→放大就累积了两次插值，越缩越糊。现在无论缩多少次，
                // 输入恒定是变换前快照里保存的未插值原图。
                let prev = from
                    .layers
                    .get(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                let prev = prev.raster().ok_or(EditError::LayerIndex(*index))?;
                let mut t = prev.transform.clone().unwrap_or_else(|| {
                    LayerTransform::from_offset(prev.image.clone(), prev.offset.0, prev.offset.1)
                });
                // 累计翻转一次生成：从原始像素出发，不能把之前已翻过的
                // image 当输入，否则第二次缩放会把翻转丢掉。
                let cumulative = (t.flip.0 ^ flip.0, t.flip.1 ^ flip.1);
                let (sw, sh) = t.source_size();
                // 回到原始尺寸时走 1:1 索引拷贝。两个原因：
                //  ① image::imageops::resize 即使 80→80 也会跑一遍 Lanczos3，
                //    负旁瓣会把文字笔画 / 单像素细线抹软（11-07 复测：像素
                //    块能还原、文字还原不了，根因就在这里）；
                //  ② QML 手柄把显示像素换算回图像像素时有 ±1~2px 误差，
                //    不吸附就永远差一点，用户拖回"100%"仍要吃一次插值。
                // 只吸附无翻转、无旋转、且两轴都接近原尺寸的情况；redo 复用
                // 同一个 op，吸附结果幂等。
                let snap_back = !cumulative.0
                    && !cumulative.1
                    && t.rotation.abs() < 1e-9
                    && (to.width as f64 - sw).abs() <= 2.0
                    && (to.height as f64 - sh).abs() <= 2.0;
                let (final_w, final_h) = if snap_back {
                    (sw, sh)
                } else {
                    (to.width as f64, to.height as f64)
                };
                t.flip = cumulative;
                // ★旋转 / 斜切过的图层不再退回「从当前位图再采一次」的老路
                //（那会让「拉伸 → 旋转 → 再拉伸」每轮多一次插值：框越拉越大、
                // 图越拉越糊）。统一按目标外接框反解 scale，source 恒为原图。
                let target = RectF::new(offset.0 as f64, offset.1 as f64, final_w, final_h);
                if !t.set_bounds_rect(target, 0) {
                    return Err(EditError::InvalidCanvasSize);
                }
                let (image, placed) = t.render_compatible();
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.set_transform_pixels(image, placed, t);
                Ok(())
            }
            EditOp::TransformLayer { index, transform } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.ensure_baked();
                let Some(img) = layer.image_mut() else {
                    return Err(EditError::LayerIndex(*index));
                };
                *img = transform.apply_to_image(img);
                Ok(())
            }
            EditOp::DeleteBase { .. } => {
                apply_delete_base(doc);
                Ok(())
            }
            EditOp::SetBaseVisible { to, .. } => {
                doc.layers[0].visible = *to;
                Ok(())
            }
            EditOp::CanvasResize { to, .. } => {
                apply_canvas_resize(doc, *to);
                doc.selection = None;
                Ok(())
            }
            EditOp::UpdateMark { index, to, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::MarkIndex(*index))?;
                match &mut layer.content {
                    LayerContent::Mark(m) => {
                        *m = to.clone();
                        Ok(())
                    }
                    LayerContent::Raster(_) => Err(EditError::MarkIndex(*index)),
                }
            }
            EditOp::AdjustPixels {
                target,
                from,
                params,
            } => {
                let adjusted = params.apply_to(from);
                match target {
                    AdjustTarget::Base => {
                        doc.layers[0].ensure_baked();
                        match doc.layers[0].image_mut() {
                            Some(img) => {
                                *img = adjusted;
                                Ok(())
                            }
                            None => Err(EditError::LayerIndex(0)),
                        }
                    }
                    AdjustTarget::Layer(index) => {
                        let layer = doc
                            .layers
                            .get_mut(*index)
                            .ok_or(EditError::LayerIndex(*index))?;
                        layer.ensure_baked();
                        match layer.image_mut() {
                            Some(img) => {
                                *img = adjusted;
                                Ok(())
                            }
                            None => Err(EditError::LayerIndex(*index)),
                        }
                    }
                }
            }
            EditOp::PixelPatch {
                target,
                rect,
                after,
                ..
            } => {
                apply_region(doc, *target, *rect, after);
                Ok(())
            }
            EditOp::ReplaceLayer { index, after, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                *layer = after.clone();
                Ok(())
            }
            EditOp::Batch(ops) => {
                for (done, op) in ops.iter().enumerate() {
                    if let Err(e) = op.apply(doc) {
                        // 回滚已经生效的那几步，避免「批量命令一半成功」。
                        for prev in ops[..done].iter().rev() {
                            let _ = prev.revert(doc);
                        }
                        return Err(e);
                    }
                }
                Ok(())
            }
            EditOp::SetSelection { to, .. } => {
                doc.selection = to.clone();
                Ok(())
            }
            EditOp::SelectionOptions { to, .. } => {
                if let Some(st) = doc.selection.as_mut() {
                    st.set_ops(*to);
                }
                Ok(())
            }
        }
    }

    pub fn revert(&self, doc: &mut Document) -> Result<(), EditError> {
        match self {
            EditOp::TransformDocument { transform } => {
                transform_document(doc, transform.inverted());
                doc.selection = None;
                Ok(())
            }
            EditOp::CropDocument { from, .. } => {
                apply_view(doc, *from);
                doc.selection = None;
                Ok(())
            }
            EditOp::CropToSelection { from, .. } => {
                // 像素被挖空过，换 view 还原不回来 —— 整份快照回滚。
                doc.restore(from.clone());
                doc.selection = None;
                Ok(())
            }
            EditOp::ResizeDocument { from, .. } => {
                doc.restore(from.clone());
                doc.selection = None;
                Ok(())
            }
            EditOp::AddLayer { index, .. } => {
                if *index >= doc.layers.len() {
                    return Err(EditError::LayerIndex(*index));
                }
                doc.layers.remove(*index);
                Ok(())
            }
            EditOp::RemoveLayer { layer, index } => {
                if *index == 0 || *index > doc.layers.len() {
                    return Err(EditError::LayerIndex(*index));
                }
                doc.layers.insert(*index, layer.clone());
                Ok(())
            }
            EditOp::MoveLayer { from, to } => {
                if *from >= doc.layers.len() || *to >= doc.layers.len() || *from == 0 || *to == 0 {
                    return Err(EditError::LayerIndex((*from).max(*to)));
                }
                let layer = doc.layers.remove(*to);
                doc.layers.insert(*from, layer);
                Ok(())
            }
            EditOp::ReorderLayers { from_order, .. } => {
                if from_order.len() != doc.layers.len() || !is_permutation(from_order) {
                    return Err(EditError::LayerIndex(doc.layers.len()));
                }
                let restored: Vec<_> = from_order.iter().map(|&i| doc.layers[i].clone()).collect();
                doc.layers = restored;
                Ok(())
            }
            EditOp::SetVisible { index, from, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.visible = *from;
                Ok(())
            }
            EditOp::SetLocked { index, from, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.locked = *from;
                Ok(())
            }
            EditOp::SetOpacity { index, from, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.opacity = *from;
                Ok(())
            }
            EditOp::SetBlend { index, from, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.blend = *from;
                Ok(())
            }
            EditOp::SetGroupBlend { id, from, .. } => {
                let group = doc
                    .groups
                    .iter_mut()
                    .find(|g| g.id == *id)
                    .ok_or(EditError::GroupNotFound(*id))?;
                group.blend = *from;
                Ok(())
            }
            EditOp::SetGroupOpacity { id, from, .. } => {
                let group = doc
                    .groups
                    .iter_mut()
                    .find(|g| g.id == *id)
                    .ok_or(EditError::GroupNotFound(*id))?;
                group.opacity = *from;
                Ok(())
            }
            EditOp::SetGroupPassThrough { id, from, .. } => {
                let group = doc
                    .groups
                    .iter_mut()
                    .find(|g| g.id == *id)
                    .ok_or(EditError::GroupNotFound(*id))?;
                group.pass_through = *from;
                Ok(())
            }
            EditOp::TranslateLayer { index, from, to } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                match &mut layer.content {
                    LayerContent::Raster(r) => r.offset = *from,
                    LayerContent::Mark(m) => {
                        *m = m.translated((from.0 - to.0) as f32, (from.1 - to.1) as f32);
                    }
                }
                Ok(())
            }
            EditOp::SetLayerTransform { index, from, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                if !layer.is_raster() {
                    return Err(EditError::LayerIndex(*index));
                }
                match from {
                    Some(t) => {
                        // P0-2b2：统一用兼容后端，落定像素与旧三条路径逐像素一致。
                        let (image, offset) = t.render_compatible();
                        layer.set_transform_pixels(image, offset, t.clone());
                    }
                    None => layer.ensure_baked(),
                }
                Ok(())
            }
            EditOp::RenameLayer { index, from, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.name = from.clone();
                Ok(())
            }
            EditOp::SetGroups { from, .. } => {
                doc.groups = from.clone();
                Ok(())
            }
            EditOp::SetLayerGroup { index, from, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.group = *from;
                Ok(())
            }
            EditOp::EraseBasePixels { from, .. } => {
                doc.restore(from.clone());
                Ok(())
            }
            EditOp::ScaleLayer { from, .. } => {
                doc.restore(from.clone());
                Ok(())
            }
            EditOp::TransformLayer { index, transform } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                layer.ensure_baked();
                let Some(img) = layer.image_mut() else {
                    return Err(EditError::LayerIndex(*index));
                };
                *img = transform.inverted().apply_to_image(img);
                Ok(())
            }
            EditOp::DeleteBase { from } => {
                doc.restore(from.clone());
                Ok(())
            }
            EditOp::SetBaseVisible { from, .. } => {
                doc.layers[0].visible = *from;
                Ok(())
            }
            EditOp::CanvasResize { from, .. } => {
                doc.restore(from.clone());
                doc.selection = None;
                Ok(())
            }
            EditOp::UpdateMark { index, from, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::MarkIndex(*index))?;
                match &mut layer.content {
                    LayerContent::Mark(m) => {
                        *m = from.clone();
                        Ok(())
                    }
                    LayerContent::Raster(_) => Err(EditError::MarkIndex(*index)),
                }
            }
            EditOp::AdjustPixels { target, from, .. } => match target {
                AdjustTarget::Base => {
                    doc.layers[0].ensure_baked();
                    match doc.layers[0].image_mut() {
                        Some(img) => {
                            *img = from.clone();
                            Ok(())
                        }
                        None => Err(EditError::LayerIndex(0)),
                    }
                }
                AdjustTarget::Layer(index) => {
                    let layer = doc
                        .layers
                        .get_mut(*index)
                        .ok_or(EditError::LayerIndex(*index))?;
                    layer.ensure_baked();
                    match layer.image_mut() {
                        Some(img) => {
                            *img = from.clone();
                            Ok(())
                        }
                        None => Err(EditError::LayerIndex(*index)),
                    }
                }
            },
            EditOp::PixelPatch {
                target,
                rect,
                before,
                ..
            } => {
                apply_region(doc, *target, *rect, before);
                Ok(())
            }
            EditOp::ReplaceLayer { index, before, .. } => {
                let layer = doc
                    .layers
                    .get_mut(*index)
                    .ok_or(EditError::LayerIndex(*index))?;
                *layer = before.clone();
                Ok(())
            }
            EditOp::Batch(ops) => {
                // 逆序回滚：后面的子步可能依赖前面的结果（先插层后改层），
                // 反着退才回到起点。
                for op in ops.iter().rev() {
                    op.revert(doc)?;
                }
                Ok(())
            }
            EditOp::SetSelection { from, .. } => {
                doc.selection = from.clone();
                Ok(())
            }
            EditOp::SelectionOptions { from, .. } => {
                if let Some(st) = doc.selection.as_mut() {
                    st.set_ops(*from);
                }
                Ok(())
            }
        }
    }
}

/// B5：历史字节预算。T0-3 基线（4K 图 50 次擦除）工作集峰值 2734MB，
/// 512MB 预算足以覆盖常规编辑且不会线性增长；超额从最旧丢弃。
pub const HISTORY_BYTE_BUDGET: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub(crate) struct History {
    pub(crate) undo: Vec<EditOp>,
    pub(crate) redo: Vec<EditOp>,
    pub(crate) limit: usize,
    /// undo 栈当前持有的近似字节数（按 estimated_bytes 累加）。
    bytes: usize,
}

impl History {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit,
            bytes: 0,
        }
    }

    /// 从最旧开始丢，直到字节数回到预算内（或栈空）。被丢弃的历史不再可撤销，
    /// 这是显式的内存/可撤销深度权衡（计划 R4 要求如实反映到 can_undo）。
    fn trim_bytes(&mut self) {
        while self.bytes > HISTORY_BYTE_BUDGET && !self.undo.is_empty() {
            let old = self.undo.remove(0);
            self.bytes = self.bytes.saturating_sub(old.estimated_bytes());
        }
    }

    pub(crate) fn push(&mut self, op: EditOp) {
        // 边界/平滑/羽化 的内联数字框每点一下就是一个新值：连着点十下不该
        // 留十条历史。连续两次参数调整合并成一条（保留最早的 from、最新的
        // to），Ctrl+Z 一次退回调整前的状态 —— 和 PS 的数字框手感一致。
        if let EditOp::SelectionOptions { to, .. } = &op {
            if let Some(EditOp::SelectionOptions { to: prev, .. }) = self.undo.last_mut() {
                *prev = *to;
                self.redo.clear();
                return;
            }
        }
        self.bytes = self.bytes.saturating_add(op.estimated_bytes());
        self.undo.push(op);
        if self.limit > 0 && self.undo.len() > self.limit {
            let old = self.undo.remove(0);
            self.bytes = self.bytes.saturating_sub(old.estimated_bytes());
        }
        self.trim_bytes();
        // redo 栈的 op 不计入预算字节（只有 undo 栈持有可撤销内存），
        // 新 push 让它们失效时直接清空即可。
        self.redo.clear();
    }

    /// 撤销栈出栈（同步扣字节）。
    pub(crate) fn pop_undo(&mut self) -> Option<EditOp> {
        let op = self.undo.pop()?;
        self.bytes = self.bytes.saturating_sub(op.estimated_bytes());
        Some(op)
    }

    /// 重做栈出栈（不涉预算字节，只是把 op 交回调用方重新 push）。
    pub(crate) fn pop_redo(&mut self) -> Option<EditOp> {
        self.redo.pop()
    }

    /// undo 栈近似字节数（诊断 / 探针）。
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }
}

/// `order` 是否为 `0..len` 的排列（每个值恰好出现一次）。
fn is_permutation(order: &[usize]) -> bool {
    let n = order.len();
    let mut seen = vec![false; n];
    order.iter().all(|&i| {
        i < n && !seen[i] && {
            seen[i] = true;
            true
        }
    })
}

#[cfg(test)]
mod history_budget_tests {
    use super::*;

    fn big_snapshot(bytes_per_layer: usize, layers: usize) -> DocumentSnapshot {
        let mut snap = DocumentSnapshot {
            canvas: Size::new(1, 1),
            view: Rect::new(0, 0, 1, 1),
            layers: Vec::new(),
            groups: Vec::new(),
        };
        for _ in 0..layers {
            // 构造占位：用 from_pixel 让 raster 有正确尺寸，字节按 w*h*4 估。
            let side = ((bytes_per_layer / 4) as f64).sqrt().round().max(1.0) as u32;
            snap.layers.push(Layer::new(
                "big",
                RgbaImage::from_pixel(side, side, image::Rgba([0, 0, 0, 0])),
            ));
        }
        snap
    }

    #[test]
    fn estimated_bytes_counts_snapshot_layers() {
        let op = EditOp::EraseBasePixels {
            from: big_snapshot(1024 * 1024, 2),
            selection: SelectionMask::default(),
        };
        assert!(op.estimated_bytes() >= 2 * 1024 * 1024);
    }

    #[test]
    fn byte_budget_drops_oldest_and_reports_can_undo() {
        let mut h = History::new(1000);
        // 每条 ~200MB，3 条 600MB 超 512MB 预算 → 最旧一条被丢。
        for _ in 0..3 {
            h.push(EditOp::EraseBasePixels {
                from: big_snapshot(50 * 1024 * 1024, 4),
                selection: SelectionMask::default(),
            });
        }
        assert_eq!(h.undo.len(), 2, "应丢弃最旧一条");
        assert!(h.bytes() <= HISTORY_BYTE_BUDGET);
    }

    #[test]
    fn pop_undo_keeps_byte_accounting_consistent() {
        let mut h = History::new(1000);
        h.push(EditOp::EraseBasePixels {
            from: big_snapshot(1024 * 1024, 4),
            selection: SelectionMask::default(),
        });
        let before = h.bytes();
        assert!(before > 0);
        let op = h.pop_undo().unwrap();
        assert!(op.estimated_bytes() > 0);
        assert_eq!(h.bytes(), 0);
    }
}
