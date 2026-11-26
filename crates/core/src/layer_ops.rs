// crates/core/src/layer_ops.rs
//! 图层命令：新建 / 复制 / 合并 / 拼合 / 栅格化 / 对齐 / 分布。
//!
//! 这些命令都以「一条历史」的形式落到文档上（合并类内部走
//! [`EditOp::Batch`]），所以 Ctrl+Z 一次就能退回命令之前，而不是要按十几
//! 下。几何一律在**画布坐标**里算，图层自己的 `offset` 只负责落到文档。
use super::*;

/// 对齐的参照边 / 中心。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignEdge {
    Left,
    HCenter,
    Right,
    Top,
    VCenter,
    Bottom,
}

impl AlignEdge {
    pub fn from_token(token: &str) -> Option<Self> {
        Some(match token {
            "left" => Self::Left,
            "hcenter" | "cx" => Self::HCenter,
            "right" => Self::Right,
            "top" => Self::Top,
            "vcenter" | "cy" => Self::VCenter,
            "bottom" => Self::Bottom,
            _ => return None,
        })
    }
}

/// 分布方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributeAxis {
    Horizontal,
    Vertical,
}

impl DistributeAxis {
    pub fn from_token(token: &str) -> Option<Self> {
        Some(match token {
            "h" | "horizontal" => Self::Horizontal,
            "v" | "vertical" => Self::Vertical,
            _ => return None,
        })
    }
}

/// 把 `src` 图像按不透明度叠到 `out` 的 `(dx, dy)` 处（越界自动裁剪）。
pub(crate) fn blend_image_at(
    out: &mut RgbaImage,
    src: &RgbaImage,
    dx: i32,
    dy: i32,
    opacity: f32,
) {
    blend_image_at_mode(out, src, dx, dy, opacity, BlendMode::Normal);
}

/// 同上，但显式指定混合模式（PSD 带入的图层用）。
pub(crate) fn blend_image_at_mode(
    out: &mut RgbaImage,
    src: &RgbaImage,
    dx: i32,
    dy: i32,
    opacity: f32,
    mode: BlendMode,
) {
    if opacity <= 0.0 {
        return;
    }
    let x0 = dx.max(0);
    let y0 = dy.max(0);
    let x1 = (dx + src.width() as i32).min(out.width() as i32);
    let y1 = (dy + src.height() as i32).min(out.height() as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let s = src.get_pixel((x - dx) as u32, (y - dy) as u32).0;
            if s[3] == 0 {
                continue;
            }
            let px = out.get_pixel_mut(x as u32, y as u32);
            blend_over_with(&mut px.0, s, opacity, mode, x, y);
        }
    }
}

/// 把一个图层按**画布坐标**叠到以 `origin` 为原点的图像上。
fn draw_layer_into(out: &mut RgbaImage, origin: (i32, i32), layer: &Layer) {
    match &layer.content {
        LayerContent::Raster(r) => blend_image_at_mode(
            out,
            &r.image,
            r.offset.0 - origin.0,
            r.offset.1 - origin.1,
            layer.opacity,
            layer.blend,
        ),
        LayerContent::Mark(m) => {
            // 标记直接用画布坐标绘制：先画到同尺寸临时图再按不透明度混合，
            // 这样「标记的不透明度」与整层合成保持同一套语义。
            let mut tmp = RgbaImage::new(out.width(), out.height());
            m.translated(-origin.0 as f32, -origin.1 as f32).draw(&mut tmp);
            blend_image_at(out, &tmp, 0, 0, layer.opacity);
        }
    }
}

impl Document {
    /// 新建空（全透明）图层，盖住整个画布并插到栈顶。
    pub fn new_empty_layer(&mut self) -> Result<usize, EditError> {
        self.new_empty_layer_at(self.layers.len())
    }

    /// 新建空（全透明）图层并插到 `at` 号位（`0` 号位恒为背景，会被夹到 1）。
    ///
    /// 面板的「新建图层」按当前选中位置插入（选中层下方 / 选中组内最上），
    /// 不再恒顶 —— 恒顶会导致「在图层中间新建，新层跑到整摞最上面」。
    pub fn new_empty_layer_at(&mut self, at: usize) -> Result<usize, EditError> {
        self.new_empty_layer_in(at, None)
    }

    /// 同上，并把新层直接挂进 `group`（插入到组内时用，省一次 `set_layer_group`
    /// 的撤销步）。
    pub fn new_empty_layer_in(
        &mut self,
        at: usize,
        group: Option<GroupId>,
    ) -> Result<usize, EditError> {
        let image = RgbaImage::new(self.canvas.width, self.canvas.height);
        let mut layer = Layer::new(self.next_layer_name(), image);
        layer.set_offset((-self.view.x, -self.view.y));
        layer.group = group;
        let index = at.clamp(1, self.layers.len());
        self.execute(EditOp::AddLayer { layer, index })?;
        Ok(index)
    }

    /// 粘贴一批图层到 `at` 号位，可选地把它们收进一个**新建**的同名分组。
    ///
    /// * `layers` 按 z 序自底向顶给（`layers[0]` 会先落位）。
    /// * 组 id 由目标文档重新分配：跨文档粘贴时源文档的 id 没有意义，沿用
    ///   会挂到别人的组上（用户报的「粘贴图层把上级分组也带过来了」）。
    /// * 整件事是一条 `EditOp::Batch`：加层 + 建组一次撤销。
    ///
    /// 嵌套子组会被摊平成这一层组（成员的 z 序与像素不变，只是少了中间那
    /// 层标题行）—— 粘贴一个多级 PSD 组时先给这个够用的版本。
    pub fn paste_layers_at(
        &mut self,
        layers: Vec<Layer>,
        at: usize,
        group: Option<LayerGroup>,
    ) -> Result<Vec<usize>, EditError> {
        if layers.is_empty() {
            return Err(EditError::LayerIndex(at));
        }
        let mut index = at.clamp(1, self.layers.len());
        let mut ops: Vec<EditOp> = Vec::new();
        let gid = match group {
            Some(src) => {
                // 新组 id 由本文件重新分配：源文档 / 源组的 id 沿用到目标文档
                // 会撞上已有组（跨文档粘贴时甚至指向别人的组）。
                let mut fresh = LayerGroup::new(src.name.clone());
                fresh.visible = src.visible;
                fresh.blend = src.blend;
                fresh.opacity = src.opacity;
                fresh.pass_through = src.pass_through;
                // 新组恒为顶层组：粘贴出来的组不该继承源文档的父组。
                fresh.parent = None;
                let gid = fresh.id;
                let mut groups = self.groups.clone();
                groups.push(fresh);
                ops.push(EditOp::SetGroups {
                    from: self.groups.clone(),
                    to: groups,
                });
                Some(gid)
            }
            None => None,
        };
        let mut placed = Vec::with_capacity(layers.len());
        for mut layer in layers {
            // ★剪贴板里的副本沿用源层 id（同一文档内复制时就是原层的 id）。
            //   面板多选 / 组子树 / 缩略图缓存都按 id 认层，不换会「选中原层
            //   时粘贴层一起高亮」，跨文档还会撞到别人的 id。
            layer = layer.with_fresh_id();
            // 建组时强制归属新组；不带组时保留调用方给的归属（单层粘进组内）。
            if gid.is_some() {
                layer.group = gid;
            }
            ops.push(EditOp::AddLayer {
                layer,
                index,
            });
            placed.push(index);
            index += 1;
        }
        self.execute(EditOp::Batch(ops))?;
        Ok(placed)
    }

    /// 复制图层：副本插到原件**上面**并偏移 8px（与 PS 一致，避免完全重叠
    /// 让人以为没生效）。
    pub fn duplicate_layer(&mut self, index: usize) -> Result<usize, EditError> {
        let made = self.duplicate_layers(&[index])?;
        made.into_iter()
            .next()
            .ok_or(EditError::LayerIndex(index))
    }

    /// 批量复制：一条历史（面板多选 Ctrl+J / 右键复制）。
    ///
    /// 逆序插入，和逐个调用 `duplicate_layer` 的落点完全一致；返回值是
    /// 各副本在**操作完成后**的最终下标（升序）。
    pub fn duplicate_layers(&mut self, indices: &[usize]) -> Result<Vec<usize>, EditError> {
        let mut picked: Vec<usize> = indices.to_vec();
        picked.sort_unstable();
        picked.dedup();
        picked.retain(|&i| i < self.layers.len());
        if picked.is_empty() {
            return Ok(Vec::new());
        }
        let copies: Vec<Layer> = picked
            .iter()
            .map(|&i| {
                let mut dup = self.layers[i].duplicated();
                let (ox, oy) = dup.offset();
                dup.set_offset((ox + DUPLICATE_SHIFT, oy + DUPLICATE_SHIFT));
                if let Some(t) = dup.xform_mut() {
                    t.center = (
                        t.center.0 + DUPLICATE_SHIFT as f64,
                        t.center.1 + DUPLICATE_SHIFT as f64,
                    );
                }
                dup
            })
            .collect();
        // 逆序插入：先处理 z 更高的源层，低处的插入不会让它漂移。
        let ops: Vec<EditOp> = picked
            .iter()
            .zip(copies)
            .rev()
            .map(|(&i, layer)| EditOp::AddLayer {
                layer,
                index: i + 1,
            })
            .collect();
        // 最终下标 = i + 1 + 比它低的源层数（升序序列里就是它的序号）。
        let finals: Vec<usize> = picked
            .iter()
            .enumerate()
            .map(|(k, &i)| i + 1 + k)
            .collect();
        self.execute(EditOp::Batch(ops))?;
        Ok(finals)
    }

    /// 批量设置不透明度：一条历史（多选拖滑杆）。
    pub fn set_layers_opacity(
        &mut self,
        indices: &[usize],
        opacity: f32,
    ) -> Result<(), EditError> {
        let to = opacity.clamp(0.0, 1.0);
        let mut ops = Vec::new();
        for &i in indices {
            let Some(layer) = self.layers.get(i) else {
                continue;
            };
            if (layer.opacity - to).abs() <= f32::EPSILON {
                continue;
            }
            ops.push(EditOp::SetOpacity {
                index: i,
                from: layer.opacity,
                to,
            });
        }
        if ops.is_empty() {
            return Ok(());
        }
        self.execute(EditOp::Batch(ops))
    }

    /// 按完整顺序重排（`order[k]` = 新第 k 位应为的旧下标），一条历史。
    ///
    /// 面板的上移/下移/置顶/置底都先算出目标顺序再走这里；`ReorderLayers`
    /// 用整表置换记录历史，比一串 `MoveLayer` 更可靠（块移动不会被挤散）。
    pub fn set_layer_order(&mut self, order: &[usize]) -> Result<(), EditError> {
        let n = self.layers.len();
        if order.len() != n {
            return Err(EditError::LayerIndex(n));
        }
        let mut seen = vec![false; n];
        for &i in order {
            if i >= n || seen[i] {
                return Err(EditError::LayerIndex(n));
            }
            seen[i] = true;
        }
        let from: Vec<usize> = (0..n).collect();
        if from == order {
            return Ok(());
        }
        // revert 需要逆映射：from_order[旧下标] = 新位置（见 group_ops 同款注释）。
        let mut inv = vec![0usize; n];
        for (pos, &old_idx) in order.iter().enumerate() {
            inv[old_idx] = pos;
        }
        self.execute(EditOp::ReorderLayers {
            from_order: inv,
            to_order: order.to_vec(),
        })
    }

    /// 选中图层整体上移（`delta > 0`）/ 下移（`delta < 0`）若干格。
    ///
    /// 块内相对顺序不变；背景恒在 0 号位、不会被挤动；已到边界时原地不动。
    /// 一条历史。
    pub fn shift_layers(&mut self, indices: &[usize], delta: i32) -> Result<(), EditError> {
        let n = self.layers.len();
        if n < 2 || delta == 0 {
            return Ok(());
        }
        let moving: Vec<bool> = (0..n)
            .map(|i| i > 0 && indices.contains(&i))
            .collect();
        let mut order: Vec<usize> = (0..n).collect();
        let steps = (delta.unsigned_abs() as usize).min(n);
        for _ in 0..steps {
            if delta > 0 {
                // 上移 = z 增大：从上往下扫，选中层与上方（p + 1）的非选中层交换。
                for p in (1..n - 1).rev() {
                    if moving[order[p]] && !moving[order[p + 1]] {
                        order.swap(p, p + 1);
                    }
                }
            } else {
                // 下移 = z 减小：从下往上扫；位置 0 的背景不参与交换。
                for p in 1..n {
                    if moving[order[p]] && !moving[order[p - 1]] && order[p - 1] != 0 {
                        order.swap(p, p - 1);
                    }
                }
            }
        }
        self.set_layer_order(&order)
    }

    /// 选中图层整体置顶 / 置底（背景恒在最底）。一条历史。
    pub fn move_layers_to_edge(
        &mut self,
        indices: &[usize],
        to_top: bool,
    ) -> Result<(), EditError> {
        let n = self.layers.len();
        if n < 2 {
            return Ok(());
        }
        let moving: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|&i| i > 0 && i < n)
            .collect();
        if moving.is_empty() {
            return Ok(());
        }
        let resting: Vec<usize> = (1..n).filter(|i| !moving.contains(i)).collect();
        let mut order = vec![0usize];
        if to_top {
            order.extend(resting);
            order.extend(moving);
        } else {
            order.extend(moving);
            order.extend(resting);
        }
        self.set_layer_order(&order)
    }

    /// 向下合并：本层合成到下面一层，本层删除。
    ///
    /// 下面那层是**标记**也照样能合并 —— 先把它的几何画成位图再叠，结果层
    /// 一律是位图（PS 的「向下合并」不会因为目标层是矢量就罢工）。
    ///
    /// 返回合并后图层的新下标（= `index - 1`）。
    pub fn merge_down(&mut self, index: usize) -> Result<usize, EditError> {
        if index == 0 || index >= self.layers.len() {
            return Err(EditError::LayerIndex(index));
        }
        let below = index - 1;
        let dest_before = self.layers[below].clone();
        let src = self.layers[index].clone();

        // 结果层的底图 = 下层自己的「画布平面」（先把它的不透明度烘焙进去，
        // 否则合并后再按 dest.opacity 合成会把它的透明度算两遍）。
        let (mut dest_img, dest_offset) = dest_before.plane();
        bake_opacity(&mut dest_img, dest_before.opacity);

        // ★范围必须取两层的**并集**：上层可能比下层大、也可能偏出去，沿用
        //  下层的尺寸会把多出来的那块像素直接裁掉（视觉上「合并后少了东西」）。
        let sb = src.bounds();
        let x0 = dest_offset.0.min(sb.x);
        let y0 = dest_offset.1.min(sb.y);
        let x1 = (dest_offset.0 + dest_img.width() as i32)
            .max(sb.x + sb.width as i32);
        let y1 = (dest_offset.1 + dest_img.height() as i32)
            .max(sb.y + sb.height as i32);
        let mut merged = RgbaImage::new((x1 - x0) as u32, (y1 - y0) as u32);
        blend_image_at(
            &mut merged,
            &dest_img,
            dest_offset.0 - x0,
            dest_offset.1 - y0,
            1.0,
        );
        draw_layer_into(&mut merged, (x0, y0), &src);

        let mut after = dest_before.clone();
        after.content = LayerContent::Raster(RasterLayer {
            image: merged,
            offset: (x0, y0),
            transform: None,
        });
        after.opacity = 1.0;

        self.execute(EditOp::Batch(vec![
            EditOp::ReplaceLayer {
                index: below,
                before: dest_before,
                after,
            },
            EditOp::RemoveLayer {
                index,
                layer: src,
            },
        ]))?;
        Ok(below)
    }

    /// 把 `targets`（升序、已过滤）按 z 序合成成一个新位图层，元数据沿用
    /// 最高层。范围取并集并做 1×1 退化保护 —— 细节见 `merge_layers` 注释。
    /// `merge_layers` 与 `merge_group` 共用这一份，保证两条路的像素完全一致。
    fn compose_merged_layer(&self, targets: &[usize]) -> Layer {
        let (mut x0, mut y0) = (i32::MAX, i32::MAX);
        let (mut x1, mut y1) = (i32::MIN, i32::MIN);
        for &i in targets {
            let b = self.layers[i].bounds();
            x0 = x0.min(b.x);
            y0 = y0.min(b.y);
            x1 = x1.max(b.x + b.width as i32);
            y1 = y1.max(b.y + b.height as i32);
        }
        let w = (x1 - x0).max(1) as u32;
        let h = (y1 - y0).max(1) as u32;
        let mut merged = RgbaImage::new(w, h);
        for &i in targets {
            draw_layer_into(&mut merged, (x0, y0), &self.layers[i]);
        }
        let top = *targets.last().unwrap();
        let mut after = self.layers[top].clone();
        after.content = LayerContent::Raster(RasterLayer {
            image: merged,
            offset: (x0, y0),
            transform: None,
        });
        after.opacity = 1.0;
        after.visible = true;
        after
    }

    /// 合并**选中的**图层（PS 的「合并图层」，菜单项只在多选时可用）。
    ///
    /// 结果落在最高那层的 z 位上，名字 / 锁定状态沿用最高层，内容按 z 序
    /// 从低到高合成 —— 所以合并前后画面完全一致。背景层（下标 0）永远不
    /// 参与：它是文档的底，合进去就没有「背景」这个概念了。
    ///
    /// 少于两层时返回 [`EditError::BaseRequired`]（UI 会先拦一次给中文提示）。
    pub fn merge_layers(&mut self, indices: &[usize]) -> Result<usize, EditError> {
        let mut targets: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|&i| i > 0 && i < self.layers.len())
            .collect();
        targets.sort_unstable();
        targets.dedup();
        if targets.len() < 2 {
            return Err(EditError::BaseRequired);
        }
        let top = *targets.last().unwrap();
        let before = self.layers[top].clone();
        let after = self.compose_merged_layer(&targets);

        // 被删掉的都在 top 下面（targets 升序），所以先 Replace 再按降序删，
        // 每次删除都不会影响还没处理的那些下标。
        let mut ops = vec![EditOp::ReplaceLayer {
            index: top,
            before,
            after,
        }];
        for &i in targets.iter().rev() {
            if i != top {
                ops.push(EditOp::RemoveLayer {
                    index: i,
                    layer: self.layers[i].clone(),
                });
            }
        }
        self.execute(EditOp::Batch(ops))?;
        Ok(top - (targets.len() - 1))
    }

    /// 把整组（含嵌套子组）就地合并成一个**普通图层**：组本身消失。
    ///
    /// 与 `merge_layers` 的区别：
    /// * 目标取自 `group_subtree_layers`（整棵子树），并剔除背景/影子层；
    /// * 结果层的 `group` 清成 `None`（不再属于任何组）；
    /// * 一次 Batch 里同时移除该组及所有后代组（`SetGroups`），并把子组的
    ///   parent 改挂到被合并组的父组，避免留下面板里渲染不出的孤儿组。
    ///
    /// 结果落在组内最高成员的 z 位 —— 那正是面板里组标题行的位置。像素用
    /// `compose_merged_layer`，与 `merge_layers` 完全一致。一次撤销复原全部。
    pub fn merge_group(&mut self, gid: GroupId) -> Result<usize, EditError> {
        if self.find_group(gid).is_none() {
            return Err(EditError::GroupNotFound(gid));
        }
        let parent = self.find_group(gid).and_then(|g| g.parent);
        let mut targets: Vec<usize> = self
            .group_subtree_layers(gid)
            .into_iter()
            .filter(|&i| i > 0 && !self.layers[i].background && !self.layers[i].synthetic)
            .collect();
        targets.sort_unstable();
        targets.dedup();
        if targets.len() < 2 {
            return Err(EditError::GroupNeedsTwoLayers);
        }
        let top = *targets.last().unwrap();
        let before = self.layers[top].clone();
        let mut after = self.compose_merged_layer(&targets);
        after.group = None; // ★组变成普通图层：不再带任何组归属

        // 组表：移除 gid + 全部后代组；后代组的 parent 重挂到 gid 的 parent。
        let removed: Vec<GroupId> = {
            let mut v = self.descendant_groups(gid);
            v.push(gid);
            v
        };
        let mut groups = self.groups.clone();
        groups.retain(|g| !removed.contains(&g.id));
        for g in groups.iter_mut() {
            if let Some(p) = g.parent {
                if removed.contains(&p) {
                    g.parent = parent;
                }
            }
        }

        // SetGroups 放第一：撤销时最后 revert，先恢复各层归属再恢复组表。
        let mut ops: Vec<EditOp> = vec![EditOp::SetGroups {
            from: self.groups.clone(),
            to: groups,
        }];
        ops.push(EditOp::ReplaceLayer {
            index: top,
            before,
            after,
        });
        for &i in targets.iter().rev() {
            if i != top {
                ops.push(EditOp::RemoveLayer {
                    index: i,
                    layer: self.layers[i].clone(),
                });
            }
        }
        self.execute(EditOp::Batch(ops))?;
        Ok(top - (targets.len() - 1))
    }

    /// 合并所有可见图层（背景层不参与，保持垫底）为一层。
    ///
    /// 结果放在最低那个可见层的 z 位上，名字「合并图层」，不透明度 100%。
    pub fn merge_visible(&mut self) -> Result<usize, EditError> {
        let visible: Vec<usize> = (1..self.layers.len())
            .filter(|&i| self.layers[i].visible && self.layers[i].opacity > 0.0)
            .collect();
        if visible.len() < 2 {
            return Err(EditError::BaseRequired);
        }
        let origin = (-self.view.x, -self.view.y);
        let mut merged = RgbaImage::new(self.canvas.width, self.canvas.height);
        for &i in &visible {
            draw_layer_into(&mut merged, origin, &self.layers[i]);
        }

        let at = visible[0];
        let mut layer = Layer::new("合并图层", merged);
        layer.set_offset(origin);

        // 先按**从高到低**删（高下标先删，剩下的下标不受影响），再把合并
        // 结果插回原最低位。撤销时逆序执行，天然还原。
        let mut ops = Vec::new();
        for &i in visible.iter().rev() {
            ops.push(EditOp::RemoveLayer {
                index: i,
                layer: self.layers[i].clone(),
            });
        }
        ops.push(EditOp::AddLayer {
            layer,
            index: at,
        });
        self.execute(EditOp::Batch(ops))?;
        Ok(at)
    }

    /// 拼合图像：所有可见内容合进背景层，其余图层全部删除。
    pub fn flatten_stack(&mut self) -> Result<(), EditError> {
        if self.layers.len() <= 1 {
            return Err(EditError::BaseRequired);
        }
        let flat = self.flatten();
        let before = self.layers[0].clone();
        let mut after = before.clone();
        if let Some(r) = after.raster_mut() {
            r.image = flat;
            r.transform = None;
            r.offset = (-self.view.x, -self.view.y);
        }
        after.opacity = 1.0;
        after.visible = true;

        let mut ops = vec![EditOp::ReplaceLayer {
            index: 0,
            before,
            after,
        }];
        for i in (1..self.layers.len()).rev() {
            ops.push(EditOp::RemoveLayer {
                index: i,
                layer: self.layers[i].clone(),
            });
        }
        self.execute(EditOp::Batch(ops))
    }

    /// 标记栅格化：把矢量标记画成位图图层，z 位与属性保留。
    pub fn rasterize_mark(&mut self, index: usize) -> Result<usize, EditError> {
        let before = self
            .layers
            .get(index)
            .ok_or(EditError::LayerIndex(index))?
            .clone();
        let mark = match &before.content {
            LayerContent::Mark(m) => m.clone(),
            LayerContent::Raster(_) => return Err(EditError::LayerIndex(index)),
        };
        let rect = mark.canvas_rect();
        // 描边有一半在 rect 外面，四周留出 描边宽/2 + 2 的余量。
        let pad = (mark.stroke.max(1) / 2 + 2) as i32;
        let ox = rect.x - pad;
        let oy = rect.y - pad;
        let w = (rect.width as i32 + pad * 2).max(1) as u32;
        let h = (rect.height as i32 + pad * 2).max(1) as u32;
        let mut image = RgbaImage::new(w, h);
        mark.translated(-ox as f32, -oy as f32).draw(&mut image);

        let mut after = before.clone();
        after.content = LayerContent::Raster(RasterLayer {
            image,
            offset: (ox, oy),
            transform: None,
        });
        self.execute(EditOp::ReplaceLayer {
            index,
            before,
            after,
        })?;
        Ok(index)
    }

    /// 把 `indices` 里的图层按 `edge` 对齐到 `reference`（画布或选区框）。
    ///
    /// 锁定图层跳过（锁定的语义就是「别动我」）；整体算一条历史。
    pub fn align_layers(
        &mut self,
        indices: &[usize],
        edge: AlignEdge,
        reference: Rect,
    ) -> Result<(), EditError> {
        let mut ops = Vec::new();
        for &i in indices {
            let Some(layer) = self.layers.get(i) else {
                continue;
            };
            if layer.locked {
                continue;
            }
            let cur = layer.offset();
            let b = layer.bounds();
            let (dx, dy) = match edge {
                AlignEdge::Left => (reference.x - b.x, 0),
                AlignEdge::HCenter => (
                    reference.x + (reference.width as i32 - b.width as i32) / 2 - b.x,
                    0,
                ),
                AlignEdge::Right => (
                    reference.x + reference.width as i32 - (b.x + b.width as i32),
                    0,
                ),
                AlignEdge::Top => (0, reference.y - b.y),
                AlignEdge::VCenter => (
                    0,
                    reference.y + (reference.height as i32 - b.height as i32) / 2 - b.y,
                ),
                AlignEdge::Bottom => (
                    0,
                    reference.y + reference.height as i32 - (b.y + b.height as i32),
                ),
            };
            if dx == 0 && dy == 0 {
                continue;
            }
            ops.push(EditOp::TranslateLayer {
                index: i,
                from: cur,
                to: (cur.0 + dx, cur.1 + dy),
            });
        }
        if ops.is_empty() {
            return Ok(());
        }
        self.execute(EditOp::Batch(ops))
    }

    /// 按 `axis` 等间距分布：首尾两层不动，中间各层的**中心**均匀铺开。
    pub fn distribute_layers(
        &mut self,
        indices: &[usize],
        axis: DistributeAxis,
    ) -> Result<(), EditError> {
        let mut items: Vec<(usize, f64)> = Vec::new(); // (index, 中心坐标)
        for &i in indices {
            let Some(layer) = self.layers.get(i) else {
                continue;
            };
            if layer.locked {
                continue;
            }
            let b = layer.bounds();
            let center = match axis {
                DistributeAxis::Horizontal => b.x as f64 + b.width as f64 / 2.0,
                DistributeAxis::Vertical => b.y as f64 + b.height as f64 / 2.0,
            };
            items.push((i, center));
        }
        if items.len() < 3 {
            // 少于三层没有「中间」可分布，直接当成功（不动）。
            return Ok(());
        }
        items.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let first = items[0].1;
        let last = items[items.len() - 1].1;
        let step = (last - first) / (items.len() - 1) as f64;

        let mut ops = Vec::new();
        for (k, &(i, center)) in items.iter().enumerate() {
            if k == 0 || k == items.len() - 1 {
                continue;
            }
            let target = first + step * k as f64;
            let delta = (target - center).round() as i32;
            if delta == 0 {
                continue;
            }
            let cur = self.layers[i].offset();
            let (dx, dy) = match axis {
                DistributeAxis::Horizontal => (delta, 0),
                DistributeAxis::Vertical => (0, delta),
            };
            ops.push(EditOp::TranslateLayer {
                index: i,
                from: cur,
                to: (cur.0 + dx, cur.1 + dy),
            });
        }
        if ops.is_empty() {
            return Ok(());
        }
        self.execute(EditOp::Batch(ops))
    }
}

/// 复制图层时的默认偏移（像素）。
pub const DUPLICATE_SHIFT: i32 = 8;

/// 把图层不透明度烘焙进位图（只改 alpha，符合非预乘的合成语义）。
fn bake_opacity(image: &mut RgbaImage, opacity: f32) {
    if opacity >= 0.999 {
        return;
    }
    for px in image.pixels_mut() {
        let a = px.0[3] as f32 * opacity;
        px.0[3] = a.round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba([0, 0, 0, 255]))
    }

    fn dot(x: i32, y: i32, w: u32, h: u32, color: [u8; 4]) -> Layer {
        let mut l = Layer::new("dot", RgbaImage::from_pixel(w, h, image::Rgba(color)));
        l.set_offset((x, y));
        l
    }

    fn rect_mark() -> Mark {
        let mut m = Mark::new(MarkKind::Rect);
        m.rect = (4.0, 4.0, 12.0, 12.0);
        m.stroke = 3;
        m.color = [255, 0, 0, 255];
        m.fill = true;
        m.fill_color = [0, 255, 0, 255];
        m
    }

    #[test]
    fn new_empty_layer_is_transparent_canvas_sized_and_undoable() {
        let mut doc = Document::from_image(blank(20, 10));
        let i = doc.new_empty_layer().unwrap();
        assert_eq!(i, 1);
        let layer = &doc.layers[i];
        assert_eq!(layer.img().dimensions(), (20, 10));
        assert_eq!(layer.offset(), (0, 0));
        assert!(layer.image().unwrap().pixels().all(|p| p.0[3] == 0));
        // 全透明层不影响合成结果。
        assert_eq!(doc.flatten(), blank(20, 10));
        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 1);
    }

    #[test]
    fn new_empty_layer_at_inserts_at_the_anchor_not_the_top() {
        let mut doc = Document::from_image(blank(20, 10));
        doc.add_layer(dot(0, 0, 2, 2, [255, 0, 0, 255])).unwrap();
        doc.add_layer(dot(2, 2, 2, 2, [0, 255, 0, 255])).unwrap();
        // 插到 1 号位 = 最下面那个图层下面；背景 (0 号) 不受影响。
        let i = doc.new_empty_layer_at(1).unwrap();
        assert_eq!(i, 1);
        assert_eq!(doc.layers.len(), 4);
        assert!(doc.layers[0].background);
        // 0 号位被夹开：背景恒在 0。
        let j = doc.new_empty_layer_at(0).unwrap();
        assert_eq!(j, 1);
        assert!(doc.layers[0].background);
        doc.undo().unwrap();
        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 3);
    }

    #[test]
    fn paste_layers_at_rebuilds_a_group_in_one_undo() {
        let mut doc = Document::from_image(blank(16, 16));
        doc.add_layer(dot(0, 0, 4, 4, [255, 0, 0, 255])).unwrap();
        let mut bottom = dot(1, 1, 3, 3, [0, 255, 0, 255]);
        let mut top = dot(2, 2, 3, 3, [0, 0, 255, 255]);
        bottom.group = Some(999); // 源文档的组 id：粘贴时必须丢弃
        top.group = Some(999);
        let group = LayerGroup::new("粘贴来的组");
        let placed = doc
            .paste_layers_at(vec![bottom, top], 1, Some(group))
            .unwrap();
        assert_eq!(placed, vec![1, 2]);
        let gid = doc.layers[1].group.expect("新组");
        assert_eq!(doc.layers[2].group, Some(gid));
        assert_ne!(gid, 999);
        assert_eq!(doc.find_group(gid).unwrap().name, "粘贴来的组");
        assert_eq!(doc.find_group(gid).unwrap().parent, None);
        // 一条 Batch = 一次撤销，图层和组表一起回退。
        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 2);
        assert!(doc.find_group(gid).is_none());
    }

    #[test]
    fn paste_layers_at_assigns_fresh_layer_ids() {
        // 复制出的 Layer 仍带源层的 id（同文档内复制粘贴时必然撞车）。面板
        // 多选、组子树、缩略图缓存都按 id 认层，粘贴必须换发 id。
        let mut doc = Document::from_image(blank(16, 16));
        let src = dot(1, 1, 4, 4, [255, 0, 0, 255]);
        let src_id = src.id;
        doc.add_layer(dot(0, 0, 2, 2, [0, 255, 0, 255])).unwrap();
        let copy = src.clone();
        assert_eq!(copy.id, src_id); // 复现剪贴板里的形态
        let placed = doc.paste_layers_at(vec![copy], 1, None).unwrap();
        assert_eq!(placed, vec![1]);
        assert_ne!(doc.layers[1].id, src_id, "粘贴层必须有独立 id");
        assert!(
            doc.layers.iter().enumerate().all(|(i, l)| i == 1 || l.id != doc.layers[1].id),
            "id 必须全局唯一"
        );
        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 2); // 背景 + 测试加的那一层
    }

    #[test]
    fn duplicate_layer_offsets_copy_and_undoes() {
        let mut doc = Document::from_image(blank(32, 32));
        doc.add_layer(dot(2, 3, 4, 4, [10, 20, 30, 255])).unwrap();
        let dup = doc.duplicate_layer(1).unwrap();
        assert_eq!(dup, 2);
        assert_eq!(doc.layers[dup].offset(), (10, 11));
        assert_eq!(doc.layers[dup].img().dimensions(), (4, 4));
        assert_ne!(doc.layers[dup].id, doc.layers[1].id);
        assert!(doc.layers[dup].name.contains("副本"));
        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 2);
    }

    #[test]
    fn merge_down_bakes_pixels_and_undoes() {
        let mut doc = Document::from_image(blank(32, 32));
        doc.add_layer(dot(4, 4, 10, 10, [0, 0, 255, 255])).unwrap();
        doc.add_layer(dot(8, 8, 10, 10, [255, 0, 0, 255])).unwrap();
        let before = doc.flatten();

        let at = doc.merge_down(2).unwrap();
        assert_eq!(at, 1);
        assert_eq!(doc.layers.len(), 2);
        assert_eq!(doc.layers[1].opacity, 1.0);
        // 合并前后视觉完全一致。
        assert_eq!(doc.flatten(), before);
        assert_eq!(doc.flatten().get_pixel(9, 9).0, [255, 0, 0, 255]);

        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 3);
        assert_eq!(doc.flatten(), before);
    }

    #[test]
    fn merge_down_into_a_mark_layer_works() {
        // 下面那层是矢量标记时也要能合并：结果层变位图，视觉不变。
        let mut doc = Document::from_image(blank(32, 32));
        doc.add_mark(rect_mark()).unwrap();
        doc.add_layer(dot(6, 6, 8, 8, [255, 0, 0, 255])).unwrap();
        let before = doc.flatten();

        let at = doc.merge_down(2).unwrap();
        assert_eq!(at, 1);
        assert_eq!(doc.layers.len(), 2);
        assert!(doc.layers[1].is_raster());
        assert_eq!(doc.flatten(), before);

        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 3);
        assert!(doc.layers[1].is_mark());
        assert_eq!(doc.flatten(), before);
    }

    #[test]
    fn merge_layers_merges_only_the_selected_ones() {
        let mut doc = Document::from_image(blank(32, 32));
        doc.add_layer(dot(2, 2, 8, 8, [0, 0, 255, 255])).unwrap();
        doc.add_layer(dot(6, 6, 8, 8, [255, 0, 0, 255])).unwrap();
        doc.add_layer(dot(10, 10, 8, 8, [0, 255, 0, 255])).unwrap();
        let before = doc.flatten();

        // 只合并下面两层，最上面那层保持独立。
        let at = doc.merge_layers(&[1, 2]).unwrap();
        assert_eq!(at, 1);
        assert_eq!(doc.layers.len(), 3);
        assert!(doc.layers[1].is_raster());
        assert_eq!(doc.layers[1].opacity, 1.0);
        // 合并前后视觉逐像素一致。
        assert_eq!(doc.flatten(), before);

        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 4);
        assert_eq!(doc.flatten(), before);
    }

    #[test]
    fn merge_layers_takes_the_union_of_bounds() {
        let mut doc = Document::from_image(blank(40, 40));
        doc.add_layer(dot(0, 0, 4, 4, [10, 20, 30, 255])).unwrap();
        doc.add_layer(dot(30, 30, 4, 4, [40, 50, 60, 255])).unwrap();
        let at = doc.merge_layers(&[1, 2]).unwrap();
        let layer = &doc.layers[at];
        assert_eq!(layer.offset(), (0, 0));
        assert_eq!(layer.img().dimensions(), (34, 34));
        // 右上角那块像素没被裁掉。
        assert_eq!(doc.flatten().get_pixel(31, 31).0, [40, 50, 60, 255]);
    }

    #[test]
    fn merge_layers_needs_two_non_base_layers() {
        let mut doc = Document::from_image(blank(16, 16));
        doc.add_layer(dot(0, 0, 4, 4, [1, 2, 3, 255])).unwrap();
        // 只有一层 / 只有「背景 + 一层」都不够。
        assert!(doc.merge_layers(&[1]).is_err());
        assert!(doc.merge_layers(&[0, 1]).is_err());
        assert!(doc.merge_layers(&[]).is_err());
        assert_eq!(doc.layers.len(), 2);
    }

    #[test]
    fn merge_layers_tolerates_empty_layers() {
        // 两层都是空的（新建的空图层就是 0×0）：并集退化，但「合并不了」
        // 是用户最没法自救的反馈，必须照样减层、照样可撤销。
        let mut doc = Document::from_image(blank(16, 16));
        doc.add_layer(Layer::new("empty-a", image::RgbaImage::new(0, 0)))
            .unwrap();
        doc.add_layer(Layer::new("empty-b", image::RgbaImage::new(0, 0)))
            .unwrap();
        assert_eq!(doc.layers.len(), 3);
        let at = doc.merge_layers(&[1, 2]).unwrap();
        assert_eq!(at, 1);
        assert_eq!(doc.layers.len(), 2);
        assert!(doc.layers[1].is_raster());
        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 3);
    }

    #[test]
    fn merge_visible_keeps_hidden_layers() {
        let mut doc = Document::from_image(blank(32, 32));
        doc.add_layer(dot(0, 0, 8, 8, [0, 0, 255, 255])).unwrap();
        doc.add_layer(dot(4, 4, 8, 8, [255, 0, 0, 255])).unwrap();
        let hidden = doc.add_layer(dot(20, 20, 4, 4, [0, 255, 0, 255])).unwrap();
        doc.set_layer_visible(hidden, false).unwrap();
        let before = doc.flatten();

        let at = doc.merge_visible().unwrap();
        assert_eq!(at, 1);
        // 背景 + 合并结果 + 那个隐藏层。
        assert_eq!(doc.layers.len(), 3);
        assert_eq!(doc.layers[1].name, "合并图层");
        assert!(!doc.layers[2].visible);
        assert_eq!(doc.flatten(), before);

        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 4);
        assert_eq!(doc.flatten(), before);
    }

    #[test]
    fn flatten_stack_leaves_one_layer_and_undoes() {
        let mut doc = Document::from_image(blank(24, 24));
        doc.add_layer(dot(2, 2, 6, 6, [0, 0, 255, 255])).unwrap();
        doc.add_mark(rect_mark()).unwrap();
        let before = doc.flatten();

        doc.flatten_stack().unwrap();
        assert_eq!(doc.layers.len(), 1);
        assert!(doc.layers[0].background);
        assert_eq!(doc.flatten(), before);

        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 3);
        assert_eq!(doc.flatten(), before);
    }

    #[test]
    fn rasterize_mark_preserves_pixels_and_z() {
        let mut doc = Document::from_image(blank(24, 24));
        doc.add_layer(dot(0, 0, 4, 4, [0, 0, 255, 255])).unwrap();
        doc.add_mark(rect_mark()).unwrap();
        let before = doc.flatten();

        let i = doc.rasterize_mark(2).unwrap();
        assert_eq!(i, 2);
        assert!(doc.layers[2].is_raster());
        assert_eq!(doc.layers[2].name, "矩形");
        // 位图只包住标记本身，不是整块画布。
        assert!(doc.layers[2].img().width() < 24);
        assert_eq!(doc.flatten(), before);

        doc.undo().unwrap();
        assert!(doc.layers[2].is_mark());
    }

    #[test]
    fn align_layers_hits_requested_edge() {
        let mut doc = Document::from_image(blank(40, 40));
        let a = doc.add_layer(dot(2, 2, 6, 6, [1, 1, 1, 255])).unwrap();
        let b = doc.add_layer(dot(10, 10, 8, 4, [2, 2, 2, 255])).unwrap();
        let c = doc.add_layer(dot(20, 20, 4, 8, [3, 3, 3, 255])).unwrap();
        let canvas = Rect::new(0, 0, 40, 40);

        doc.align_layers(&[a, b, c], AlignEdge::Left, canvas)
            .unwrap();
        assert_eq!(doc.layers[a].offset().0, 0);
        assert_eq!(doc.layers[b].offset().0, 0);
        assert_eq!(doc.layers[c].offset().0, 0);

        doc.align_layers(&[a, b, c], AlignEdge::Right, canvas)
            .unwrap();
        assert_eq!(doc.layers[a].offset().0, 40 - 6);
        assert_eq!(doc.layers[b].offset().0, 40 - 8);

        doc.align_layers(&[a, b, c], AlignEdge::VCenter, canvas)
            .unwrap();
        assert_eq!(doc.layers[a].offset().1, 20 - 3);
        assert_eq!(doc.layers[b].offset().1, 20 - 2);

        // 一条命令 = 一条历史（撤销回到 VCenter 之前）。
        doc.undo().unwrap();
        assert_eq!(doc.layers[a].offset().1, 2);
    }

    #[test]
    fn align_skips_locked_layers() {
        let mut doc = Document::from_image(blank(40, 40));
        let a = doc.add_layer(dot(5, 5, 4, 4, [1, 1, 1, 255])).unwrap();
        doc.set_layer_locked(a, true).unwrap();
        doc.align_layers(&[a], AlignEdge::Left, Rect::new(0, 0, 40, 40))
            .unwrap();
        assert_eq!(doc.layers[a].offset().0, 5);
    }

    #[test]
    fn distribute_layers_spreads_centers_evenly() {
        let mut doc = Document::from_image(blank(100, 20));
        let a = doc.add_layer(dot(0, 0, 10, 10, [1, 1, 1, 255])).unwrap();
        let b = doc.add_layer(dot(20, 0, 10, 10, [2, 2, 2, 255])).unwrap();
        let c = doc.add_layer(dot(80, 0, 10, 10, [3, 3, 3, 255])).unwrap();

        doc.distribute_layers(&[a, b, c], DistributeAxis::Horizontal)
            .unwrap();
        // 首尾中心 5 与 85，中间应该落在 45。
        assert_eq!(doc.layers[a].offset().0, 0);
        assert_eq!(doc.layers[b].offset().0, 40);
        assert_eq!(doc.layers[c].offset().0, 80);

        doc.undo().unwrap();
        assert_eq!(doc.layers[b].offset().0, 20);
    }

    #[test]
    fn batch_revert_is_reverse_ordered() {
        // 先删再插：撤销必须先把插入的那层拿掉，否则下面的 index 全错位。
        let mut doc = Document::from_image(blank(10, 10));
        doc.add_layer(dot(0, 0, 2, 2, [1, 1, 1, 255])).unwrap();
        let before = doc.layers.clone();
        let mut probe = dot(5, 5, 2, 2, [9, 9, 9, 255]);
        probe.name = "probe".into();
        doc.execute(EditOp::Batch(vec![
            EditOp::RemoveLayer {
                index: 1,
                layer: doc.layers[1].clone(),
            },
            EditOp::AddLayer {
                layer: probe,
                index: 1,
            },
        ]))
        .unwrap();
        assert_eq!(doc.layers[1].name, "probe");
        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), before.len());
        assert_eq!(doc.layers[1].name, before[1].name);
    }

    #[test]
    fn duplicate_layers_is_one_history_and_returns_final_indices() {
        let mut doc = Document::from_image(blank(16, 16));
        doc.add_layer(dot(0, 0, 2, 2, [255, 0, 0, 255])).unwrap();
        doc.add_layer(dot(2, 2, 2, 2, [0, 255, 0, 255])).unwrap();
        doc.add_layer(dot(4, 4, 2, 2, [0, 0, 255, 255])).unwrap();
        let made = doc.duplicate_layers(&[1, 2]).unwrap();
        assert_eq!(made, vec![2, 4], "副本最终下标（升序）");
        assert_eq!(doc.layers.len(), 6);
        // 一条历史：一次撤销删掉两个副本。
        doc.undo().unwrap();
        assert_eq!(doc.layers.len(), 4);
    }

    #[test]
    fn set_layers_opacity_is_one_history_step() {
        let mut doc = Document::from_image(blank(16, 16));
        doc.add_layer(dot(0, 0, 2, 2, [255, 0, 0, 255])).unwrap();
        doc.add_layer(dot(2, 2, 2, 2, [0, 255, 0, 255])).unwrap();
        doc.set_layers_opacity(&[1, 2], 0.4).unwrap();
        assert!((doc.layers[1].opacity - 0.4).abs() < 1e-6);
        assert!((doc.layers[2].opacity - 0.4).abs() < 1e-6);
        doc.undo().unwrap();
        assert!((doc.layers[1].opacity - 1.0).abs() < 1e-6);
        assert!((doc.layers[2].opacity - 1.0).abs() < 1e-6);
    }

    #[test]
    fn set_layer_order_moves_a_block_in_one_history() {
        let mut doc = Document::from_image(blank(16, 16));
        doc.add_layer(dot(0, 0, 2, 2, [255, 0, 0, 255])).unwrap();
        doc.add_layer(dot(2, 2, 2, 2, [0, 255, 0, 255])).unwrap();
        doc.add_layer(dot(4, 4, 2, 2, [0, 0, 255, 255])).unwrap();
        let ids: Vec<u32> = doc.layers.iter().map(|l| l.id).collect();
        doc.set_layer_order(&[0, 2, 3, 1]).unwrap();
        let after: Vec<u32> = doc.layers.iter().map(|l| l.id).collect();
        assert_eq!(after, vec![ids[0], ids[2], ids[3], ids[1]]);
        assert!(doc.layers[0].background, "背景恒在 0 号位");
        doc.undo().unwrap();
        let restored: Vec<u32> = doc.layers.iter().map(|l| l.id).collect();
        assert_eq!(restored, ids);
    }

    fn ids_of(doc: &Document) -> Vec<u32> {
        doc.layers.iter().map(|l| l.id).collect()
    }

    #[test]
    fn shift_layers_moves_blocks_and_stops_at_edges() {
        let mut doc = Document::from_image(blank(16, 16));
        for k in 0..3 {
            doc.add_layer(dot(k as i32 * 2, 0, 2, 2, [255, 0, 0, 255]))
                .unwrap();
        }
        let base = ids_of(&doc);

        // 单层上移一格。
        doc.shift_layers(&[1], 1).unwrap();
        assert_eq!(ids_of(&doc), vec![base[0], base[2], base[1], base[3]]);
        doc.undo().unwrap();
        assert_eq!(ids_of(&doc), base);

        // 相邻两层作为块一起上移，相对顺序不变。
        doc.shift_layers(&[1, 2], 1).unwrap();
        assert_eq!(ids_of(&doc), vec![base[0], base[3], base[1], base[2]]);
        doc.undo().unwrap();

        // 已到顶（3 号）再上移：原地不动。
        doc.shift_layers(&[3], 1).unwrap();
        assert_eq!(ids_of(&doc), base);
        // 已到底（1 号，紧挨背景）再下移：原地不动，背景恒定。
        doc.shift_layers(&[1], -1).unwrap();
        assert_eq!(ids_of(&doc), base);
        assert!(doc.layers[0].background);

        // 下移一格。
        doc.shift_layers(&[3], -1).unwrap();
        assert_eq!(ids_of(&doc), vec![base[0], base[1], base[3], base[2]]);
        doc.undo().unwrap();
        assert_eq!(ids_of(&doc), base);
    }

    #[test]
    fn move_layers_to_edge_keeps_background_and_is_one_history() {
        let mut doc = Document::from_image(blank(16, 16));
        for k in 0..3 {
            doc.add_layer(dot(k as i32 * 2, 0, 2, 2, [255, 0, 0, 255]))
                .unwrap();
        }
        let base = ids_of(&doc);

        doc.move_layers_to_edge(&[1], true).unwrap();
        assert_eq!(ids_of(&doc), vec![base[0], base[2], base[3], base[1]]);
        doc.undo().unwrap();
        assert_eq!(ids_of(&doc), base);

        doc.move_layers_to_edge(&[3], false).unwrap();
        assert_eq!(ids_of(&doc), vec![base[0], base[3], base[1], base[2]]);
        assert!(doc.layers[0].background);
        doc.undo().unwrap();
        assert_eq!(ids_of(&doc), base);
    }
}
