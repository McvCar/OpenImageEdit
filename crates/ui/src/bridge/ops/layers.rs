// 全部图层操作。
use super::super::*;
use super::transform::*;

impl qobject::Bridge {
    pub fn layer_name(self: Pin<&mut Self>, index: i32) -> QString {
        let name = self
            .session
            .borrow()
            .as_ref()
            .and_then(|s| s.doc.layers.get(index.max(0) as usize))
            .map(|l| l.name.clone())
            .unwrap_or_default();
        QString::from(name.as_str())
    }

    pub fn layer_visible(self: Pin<&mut Self>, index: i32) -> bool {
        self.session
            .borrow()
            .as_ref()
            .and_then(|s| s.doc.layers.get(index.max(0) as usize))
            .map(|l| l.visible)
            .unwrap_or(false)
    }

    pub fn layer_hit_alpha(self: Pin<&mut Self>, index: i32, x: i32, y: i32) -> i32 {
        self.session
            .borrow()
            .as_ref()
            .map(|s| s.doc.hit_alpha_at(index.max(0) as usize, x, y) as i32)
            .unwrap_or(0)
    }

    pub fn select_layer(mut self: Pin<&mut Self>, index: i32) {
        // 单选 = 多选集合被替换成这一层（`select_layer_ex` 里统一处理，
        // 顺带把 `layerSelectionIds` 一起发布出去，面板高亮不会残留）。
        self.as_mut().select_layer_ex(index, 0);
    }

    pub fn toggle_selected_visible(mut self: Pin<&mut Self>) {
        let viewport = *self.viewport.borrow();
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    let cur = session.doc.layers[ix].visible;
                    session
                        .doc
                        .set_layer_visible(ix, !cur)
                        .map(|()| true)
                        .map_err(|e| e.to_string())
                }
            }
        };
        match result {
            Ok(true) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                        s.dirty = true;
                    }
                }
                self.as_mut().refresh_preview();
            }
            Ok(false) => {}
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    /// 显示 / 隐藏 PSD 的标注层（「标注 / 备注」文件夹里的尺寸、色值等说明
    /// 性图层）。一次性提交成一条 `Batch` 历史，撤销一下就全回来。
    ///
    /// 记录的是一组**稳定 id**：图层重排、删层之后下标会变，id 不变。
    pub fn toggle_annotation_layers(mut self: Pin<&mut Self>) -> bool {
        let ids = self.annotation_ids.borrow().clone();
        if ids.is_empty() {
            return *self.annotations_hidden();
        }
        let hide = !*self.annotations_hidden();
        let viewport = *self.viewport.borrow();
        let mut ops: Vec<EditOp> = Vec::new();
        {
            let guard = self.session.borrow();
            let Some(session) = guard.as_ref() else {
                return *self.annotations_hidden();
            };
            for id in &ids {
                let Some(index) = session.doc.layers.iter().position(|l| l.id == *id) else {
                    continue;
                };
                let from = session.doc.layers[index].visible;
                if from != !hide {
                    ops.push(EditOp::SetVisible {
                        index,
                        from,
                        to: !hide,
                    });
                }
            }
        }
        if !ops.is_empty() {
            let result = {
                let mut guard = self.session.borrow_mut();
                match guard.as_mut() {
                    None => Err("no document".to_string()),
                    Some(session) => session
                        .doc
                        .execute(EditOp::Batch(ops))
                        .map_err(|e| e.to_string()),
                }
            };
            if let Err(message) = result {
                self.as_mut().set_status(QString::from(message.as_str()));
                return *self.annotations_hidden();
            }
            {
                let mut guard = self.session.borrow_mut();
                if let Some(session) = guard.as_mut() {
                    session.refit_if_needed(viewport);
                    session.dirty = true;
                }
            }
            self.as_mut().refresh_preview();
        }
        self.as_mut().set_annotations_hidden(hide);
        hide
    }

    pub fn set_layer_visible_at(mut self: Pin<&mut Self>, index: i32, visible: bool) {
        self.as_mut().set_layer_visible_impl(index, visible, false);
    }

    /// 面板眼睛点击：组隐藏时改的是成员「自身显隐意愿」（不动合成真值）。
    pub fn set_layer_eye(mut self: Pin<&mut Self>, index: i32, visible: bool) {
        self.as_mut().set_layer_visible_impl(index, visible, true);
    }

    fn set_layer_visible_impl(mut self: Pin<&mut Self>, index: i32, visible: bool, eye_only: bool) {
        if index < 0 {
            return;
        }
        let viewport = *self.viewport.borrow();
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    if index as usize >= session.doc.layers.len() {
                        Err("layer index out of range".into())
                    } else if eye_only {
                        session
                            .doc
                            .set_layer_eye(index as usize, visible)
                            .map(|()| true)
                            .map_err(|e| e.to_string())
                    } else {
                        session
                            .doc
                            .set_layer_visible(index as usize, visible)
                            .map(|()| true)
                            .map_err(|e| e.to_string())
                    }
                }
            }
        };
        match result {
            Ok(true) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                        s.dirty = true;
                    }
                }
                // 自身意愿的变化不改像素，但面板眼睛图标 / 组快照要刷新；
                // 走完整预览刷新在隐藏组里是无害的（合成真值没变）。
                self.as_mut().refresh_preview();
            }
            Ok(false) => {}
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    pub fn delete_selected_layer(mut self: Pin<&mut Self>) {
        let viewport = *self.viewport.borrow();
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        if self.layer_locked(ix) {
            self.as_mut()
                .set_status(QString::from("图层已锁定，先解锁再删除"));
            return;
        }
        let result: Result<i32, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => match session.doc.remove_layer(ix) {
                    Ok(()) => {
                        let new_count = session.doc.layers.len();
                        Ok(selection_after_removal(ix, new_count))
                    }
                    Err(e) => Err(e.to_string()),
                },
            }
        };
        match result {
            Ok(sel) => {
                self.as_mut().set_selected_layer(sel);
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                        s.dirty = true;
                    }
                }
                self.as_mut().refresh_preview();
                println!("{{\"phase\":\"ui\",\"event\":\"layer-deleted\",\"index\":{ix}}}");
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    pub fn move_selected_up(mut self: Pin<&mut Self>) {
        let viewport = *self.viewport.borrow();
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    if ix + 1 >= session.doc.layers.len() {
                        Ok(false)
                    } else {
                        match session.doc.move_layer(ix, ix + 1) {
                            Ok(()) => {
                                session.dirty = true;
                                Ok(true)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        };
        if result.as_ref().ok().copied() == Some(true) {
            self.as_mut().set_selected_layer((ix + 1) as i32);
        }
        self.apply_layer_edit(viewport, result);
    }

    pub fn move_selected_down(mut self: Pin<&mut Self>) {
        let viewport = *self.viewport.borrow();
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    if ix == 0 {
                        Ok(false)
                    } else {
                        match session.doc.move_layer(ix, ix - 1) {
                            Ok(()) => {
                                session.dirty = true;
                                Ok(true)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        };
        if result.as_ref().ok().copied() == Some(true) {
            self.as_mut().set_selected_layer((ix - 1) as i32);
        }
        self.apply_layer_edit(viewport, result);
    }

    pub fn reorder_layer(mut self: Pin<&mut Self>, from: i32, to: i32) {
        if from < 0 || to < 0 || from == to {
            return;
        }
        let viewport = *self.viewport.borrow();
        if self.layer_locked(from as usize) || self.layer_locked(to as usize) {
            self.as_mut()
                .set_status(QString::from("已锁定的图层不能调整顺序"));
            return;
        }
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    let len = session.doc.layers.len() as i32;
                    if from >= len || to >= len {
                        Err("layer index out of range".into())
                    } else {
                        match session.doc.move_layer(from as usize, to as usize) {
                            Ok(()) => {
                                session.dirty = true;
                                Ok(true)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        };
        if result.as_ref().ok().copied() == Some(true) {
            self.as_mut().set_selected_layer(to);
        }
        self.apply_layer_edit(viewport, result);
    }

    pub fn translate_selected(mut self: Pin<&mut Self>, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        let viewport = *self.viewport.borrow();
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        if self.layer_locked(ix) {
            self.as_mut()
                .set_status(QString::from("图层已锁定，先解锁再移动"));
            return;
        }
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => match session.doc.translate_layer(ix, dx, dy) {
                    Ok(()) => {
                        session.dirty = true;
                        Ok(true)
                    }
                    Err(e) => Err(e.to_string()),
                },
            }
        };
        self.apply_layer_edit(viewport, result);
    }

    pub fn set_selected_opacity(mut self: Pin<&mut Self>, opacity: f32, commit: bool) {
        let viewport = *self.viewport.borrow();
        // 多选时滑杆作用于**所有选中层**（一条历史）；只有一个选中层时
        // 与旧行为完全一致。
        let targets = self.as_mut().selection_indices();
        if targets.is_empty() {
            return;
        }
        let op = opacity.clamp(0.0, 1.0);
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    if commit {
                        // Rewind any live (history-free) change first so the
                        // history op records the true pre-drag opacity.
                        let start = self.opacity_live.borrow_mut().take();
                        if let Some(start) = start {
                            for (ix, from) in start {
                                if let Some(layer) = session.doc.layers.get_mut(ix) {
                                    layer.opacity = from;
                                }
                            }
                        }
                        match session.doc.set_layers_opacity(&targets, op) {
                            Ok(()) => {
                                session.dirty = true;
                                Ok(true)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    } else {
                        if self.opacity_live.borrow().is_none() {
                            let starts: Vec<(usize, f32)> = targets
                                .iter()
                                .filter_map(|&ix| {
                                    session.doc.layers.get(ix).map(|l| (ix, l.opacity))
                                })
                                .collect();
                            *self.opacity_live.borrow_mut() = Some(starts);
                        }
                        for &ix in &targets {
                            if let Some(layer) = session.doc.layers.get_mut(ix) {
                                layer.opacity = op;
                            }
                        }
                        Ok(true)
                    }
                }
            }
        };
        self.apply_layer_edit(viewport, result);
    }

    pub fn rename_selected_layer(mut self: Pin<&mut Self>, name: &QString) {
        let ix = self.selected_guard(*self.selected_layer());
        self.as_mut().rename_layer_impl(ix, name);
    }

    /// 按显示行下标重命名（面板双击 / 右键菜单用，不依赖当前选中态）。
    pub fn rename_layer_at(mut self: Pin<&mut Self>, index: i32, name: &QString) {
        let ix = if index < 0 {
            None
        } else {
            Some(index as usize)
        };
        self.as_mut().rename_layer_impl(ix, name);
    }

    fn rename_layer_impl(self: Pin<&mut Self>, ix: Option<usize>, name: &QString) {
        let new_name = name.to_string();
        if new_name.trim().is_empty() {
            return;
        }
        let Some(ix) = ix else {
            return;
        };
        let viewport = *self.viewport.borrow();
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => match session.doc.rename_layer(ix, new_name.as_str()) {
                    Ok(()) => {
                        session.dirty = true;
                        Ok(true)
                    }
                    Err(e) => Err(e.to_string()),
                },
            }
        };
        self.apply_layer_edit(viewport, result);
    }

    pub fn scale_selected_layer(
        mut self: Pin<&mut Self>,
        width: i32,
        height: i32,
        keep_ratio: bool,
    ) {
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        if self.layer_locked(ix) {
            self.as_mut()
                .set_status(QString::from("图层已锁定，先解锁再缩放"));
            return;
        }
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    let layer = &session.doc.layers[ix];
                    let (ow, oh) = (layer.img().width() as i32, layer.img().height() as i32);
                    let offset = layer.offset();
                    let (mut tw, mut th) = (width, height);
                    if keep_ratio && (tw <= 0 || th <= 0) {
                        // Derive the missing side from the current aspect.
                        if tw <= 0 && th > 0 {
                            tw = ((th as f64) * (ow as f64 / oh as f64)).round() as i32;
                        } else if th <= 0 && tw > 0 {
                            th = ((tw as f64) * (oh as f64 / ow as f64)).round() as i32;
                        }
                    }
                    if tw < 1 || th < 1 {
                        Err("缩放尺寸至少为 1×1".into())
                    } else if tw == ow && th == oh {
                        Ok(false)
                    } else {
                        match session
                            .doc
                            .scale_layer(ix, Size::new(tw as u32, th as u32), offset)
                        {
                            Ok(()) => {
                                session.dirty = true;
                                Ok(true)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        };
        match result {
            Ok(true) => {
                self.as_mut().refresh_preview();
                self.as_mut().set_dirty(true);
                println!("{{\"phase\":\"ui\",\"event\":\"layer-scaled\",\"index\":{ix}}}");
            }
            Ok(false) => {}
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    pub fn scale_layer_begin(self: Pin<&mut Self>) {
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        if self.layer_locked(ix) {
            return;
        }
        let mut guard = self.session.borrow_mut();
        if let Some(session) = guard.as_mut() {
            // 合成器的 special 分支里 live_rotate 优先于 live_scale：上一次
            // 没收尾的旋转会整个吞掉这次缩放预览。起手先清干净。
            session.clear_live_gestures();
            if let Some(layer) = session.doc.layers.get(ix) {
                session.transform = Some(TransformSession::Scale(LiveScaleState {
                    index: ix,
                    snapshot: layer.img().clone(),
                    to: Size::new(layer.img().width(), layer.img().height()),
                    offset: layer.offset(),
                    flip: (false, false),
                    // P1-A：Ctrl+拖边 = 斜切，量由 `transform_solve_scale` 解出。
                    skew: (0.0, 0.0),
                    center_delta: (0.0, 0.0),
                }));
            }
        }
    }

    pub fn scale_layer_update(
        mut self: Pin<&mut Self>,
        w: i32,
        h: i32,
        ox: i32,
        oy: i32,
        flip_x: bool,
        flip_y: bool,
        skew_x: f64,
        skew_y: f64,
        center_dx: f64,
        center_dy: f64,
    ) {
        // ★批量缩放实时帧：整组按「并集框 → 新框」映射，逐层写参数层并
        //   烘一版像素（渲染器只认烘焙位图）。起手快照在 BatchState 里，
        //   每帧都从快照重算，不累积插值。
        let batch = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                Some(session) if session.batch_kind() == Some(BATCH_SCALE) => {
                    let Some(mut b) = session.take_batch_state() else {
                        return;
                    };
                    if w >= 1 && h >= 1 {
                        apply_batch_scale(
                            &mut session.doc,
                            &mut b,
                            (ox as f64, oy as f64, w as f64, h as f64),
                        );
                    }
                    session.put_batch_state(b);
                    true
                }
                _ => false,
            }
        };
        if batch {
            self.refresh_preview();
            return;
        }
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        if w < 1 || h < 1 || self.layer_locked(ix) {
            return;
        }
        {
            let mut guard = self.session.borrow_mut();
            let Some(session) = guard.as_mut() else {
                return;
            };
            match &mut session.transform {
                Some(TransformSession::Scale(ls)) if ls.index == ix => {
                    ls.to = Size::new(w as u32, h as u32);
                    ls.offset = (ox, oy);
                    ls.flip = (flip_x, flip_y);
                    ls.skew = (skew_x, skew_y);
                    ls.center_delta = (center_dx, center_dy);
                }
                _ => return,
            }
            // 诊断（拖动帧专用）：实时帧用的是哪套数字，以及文档里每一层
            // 现在的真实位置/尺寸。用户报「拖的时候出现两份副本」时，靠
            // boxes 一眼看出实时框画的是不是被拖的那一层。
            let boxes = session
                .doc
                .layers
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    format!(
                        "{}:{},{},{},{}",
                        i,
                        l.offset().0,
                        l.offset().1,
                        l.img().width(),
                        l.img().height()
                    )
                })
                .collect::<Vec<_>>()
                .join("|");
            println!(
                "{{\"phase\":\"ui\",\"event\":\"scale-live\",\"ix\":{ix},\"w\":{w},\"h\":{h},\
                 \"ox\":{ox},\"oy\":{oy},\"fx\":{flip_x},\"fy\":{flip_y},\
                 \"kx\":{skew_x:.4},\"ky\":{skew_y:.4},\"layers\":{},\"opacity\":{:.3},\
                 \"visible\":{},\"canvas\":\"{}x{}\",\"boxes\":\"{boxes}\"}}",
                session.doc.layers.len(),
                session.doc.layers.get(ix).map(|l| l.opacity).unwrap_or(0.0),
                session
                    .doc
                    .layers
                    .get(ix)
                    .map(|l| l.visible)
                    .unwrap_or(false),
                session.doc.canvas.width,
                session.doc.canvas.height
            );
        }
        self.refresh_preview();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn scale_layer_end(
        mut self: Pin<&mut Self>,
        commit: bool,
        w: i32,
        h: i32,
        ox: i32,
        oy: i32,
        flip_x: bool,
        flip_y: bool,
        edges: i32,
        skew_x: f64,
        skew_y: f64,
    ) {
        let viewport = *self.viewport.borrow();
        // ★批量缩放落定：取消 = 整组回滚；提交 = 用最终框重算一遍再提交。
        let batch: Option<Result<bool, String>> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                Some(session) if session.batch_kind() == Some(BATCH_SCALE) => {
                    let Some(mut b) = session.take_batch_state() else {
                        return;
                    };
                    if commit {
                        if w >= 1 && h >= 1 {
                            apply_batch_scale(
                                &mut session.doc,
                                &mut b,
                                (ox as f64, oy as f64, w as f64, h as f64),
                            );
                        }
                        let r = commit_batch(&mut session.doc, &b);
                        if let Ok(true) = r {
                            session.dirty = true;
                        }
                        Some(r)
                    } else {
                        rollback_batch(&mut session.doc, &b);
                        Some(Ok(false))
                    }
                }
                _ => None,
            }
        };
        if let Some(result) = batch {
            let ok = matches!(result, Ok(true));
            self.as_mut().apply_layer_edit(viewport, result);
            if !ok {
                // 取消时 apply_layer_edit 不会重绘，实时帧要自己抹掉。
                self.as_mut().refresh_preview();
            }
            println!(
                "{{\"phase\":\"ui\",\"event\":\"batch-scale-end\",\"commit\":{commit},\"w\":{w},\"h\":{h}}}"
            );
            return;
        }
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        let mut outcome: Result<bool, String> = Ok(false);
        {
            let mut guard = self.session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                // Drop the live state first: the document bitmap was never
                // modified during the gesture, so a cancel needs no rollback.
                match session.take_scale_state() {
                    Some(ls) if ls.index == ix && commit => {
                        let to = Size::new(w.max(1) as u32, h.max(1) as u32);
                        // ★P0-2b2 / 11-07 复测：**所有**图层都走参数化落定
                        //（一条 SetLayerTransform）。以前旋转 / 斜切过的图层
                        // 走 Lanczos3 烘焙回退，于是「拉伸 → 旋转 → 再拉伸」
                        // 每轮多一次插值，框越转越大、图越拉越糊；现在从
                        // 未插值原图按目标外接框反解 scale，永不累积。
                        let (mut t, sw, sh) = {
                            let layer = &session.doc.layers[ix];
                            let t = layer.xform().cloned().unwrap_or_else(|| {
                                LayerTransform::from_offset(
                                    layer.img().clone(),
                                    layer.offset().0,
                                    layer.offset().1,
                                )
                            });
                            let (sw, sh) = t.source_size();
                            (t, sw, sh)
                        };
                        let cumulative = (t.flip.0 ^ flip_x, t.flip.1 ^ flip_y);
                        // ★P1-A：斜切手势落定 —— 缩放 / 中心在剪切里保持
                        // 不变（剪切绕 source 中心），只写 skew；W/N 缘的
                        // 对侧锚定补偿在 gesture 期间已累计进 ls.center_delta。
                        let skew = (skew_x, skew_y);
                        let result = if skew != (0.0, 0.0) {
                            t.skew = (
                                (t.skew.0 + skew.0).max(-4.0).min(4.0),
                                (t.skew.1 + skew.1).max(-4.0).min(4.0),
                            );
                            t.center = (
                                t.center.0 + ls.center_delta.0,
                                t.center.1 + ls.center_delta.1,
                            );
                            session.doc.set_layer_transform(ix, Some(t))
                        } else {
                            // 回到原始尺寸（±2px 手柄误差吸附）时 1:1 回到原图，
                            // 与 P0-2a 的「拖回来不糊」保持逐像素一致。
                            let snap_back = !cumulative.0
                                && !cumulative.1
                                && t.rotation.abs() < 1e-9
                                && (to.width as f64 - sw).abs() <= 2.0
                                && (to.height as f64 - sh).abs() <= 2.0;
                            let (fw, fh) = if snap_back {
                                (sw, sh)
                            } else {
                                (to.width as f64, to.height as f64)
                            };
                            t.flip = cumulative;
                            // edges 位掩码与 core 的 EDGE_* 一致：被拖的边贴
                            // 目标，对侧锚点不动（八向手柄的手感）。
                            if t.set_bounds_rect(
                                editcore::RectF::new(ox as f64, oy as f64, fw, fh),
                                (edges.max(0) as u8) & 0x2d,
                            ) {
                                session.doc.set_layer_transform(ix, Some(t))
                            } else {
                                Err(editcore::EditError::InvalidCanvasSize)
                            }
                        };
                        match result {
                            Ok(()) => {
                                session.dirty = true;
                                outcome = Ok(true);
                            }
                            Err(e) => outcome = Err(e.to_string()),
                        }
                    }
                    _ => {}
                }
            }
        }
        match outcome {
            Ok(true) => {
                self.as_mut().refresh_preview();
                self.as_mut().set_dirty(true);
                // 诊断：落定后图层真正变成多大、放在哪里（real = 显示位图 /
                // offset）。用户报「拖完没变大」时，这里能区分「没落定」和
                // 「落定了但预览没跟上」。
                let (rw, rh, rox, roy) = {
                    let guard = self.session.borrow();
                    guard
                        .as_ref()
                        .and_then(|s| s.doc.layers.get(ix))
                        .map(|l| {
                            (
                                l.img().width() as i32,
                                l.img().height() as i32,
                                l.offset().0,
                                l.offset().1,
                            )
                        })
                        .unwrap_or((0, 0, 0, 0))
                };
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"layer-scaled\",\"index\":{ix},\
                     \"real\":\"{rw}x{rh}@{rox},{roy}\"}}"
                );
            }
            Ok(false) => self.as_mut().refresh_preview(),
            Err(message) => {
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"layer-scale-failed\",\"index\":{ix},\
                     \"reason\":\"{}\"}}",
                    message.replace('"', "'")
                );
                self.as_mut().set_status(QString::from(message.as_str()));
            }
        }
    }

    pub fn set_layer_locked(mut self: Pin<&mut Self>, index: i32, locked: bool) {
        if index < 0 {
            return;
        }
        {
            let mut guard = self.session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                let same = session
                    .doc
                    .layers
                    .get(index as usize)
                    .map(|l| l.locked == locked)
                    .unwrap_or(true);
                if !same {
                    match session.doc.set_layer_locked(index as usize, locked) {
                        Ok(()) => session.dirty = true,
                        Err(e) => println!(
                            "{{\"phase\":\"ui\",\"event\":\"layer-lock-failed\",\
                             \"index\":{index},\"reason\":\"{}\"}}",
                            e.to_string().replace('"', "'")
                        ),
                    }
                }
            }
        }
        self.as_mut().refresh_layers_only();
    }

    pub fn set_base_locked(mut self: Pin<&mut Self>, locked: bool) {
        // 背景就是 0 号图层：解锁 / 加锁都是普通的一次可撤销编辑，
        // 不再有「解锁即把背景迁移成普通层」的隐式动作。
        {
            let mut guard = self.session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                let same = session.doc.background().locked == locked;
                if !same {
                    match session.doc.set_layer_locked(0, locked) {
                        Ok(()) => session.dirty = true,
                        Err(e) => println!(
                            "{{\"phase\":\"ui\",\"event\":\"base-lock-failed\",\
                             \"reason\":\"{}\"}}",
                            e.to_string().replace('"', "'")
                        ),
                    }
                }
            }
        }
        self.as_mut().refresh_layers_only();
    }

    pub fn toggle_base_visible(mut self: Pin<&mut Self>) {
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    let make_visible = session.doc.base_hidden();
                    match session.doc.set_base_visible(make_visible) {
                        Ok(()) => {
                            session.dirty = true;
                            Ok(make_visible)
                        }
                        Err(e) => Err(e.to_string()),
                    }
                }
            }
        };
        match result {
            Ok(_) => {
                // Visibility flips don't change the canvas size: no refit.
                self.as_mut().refresh_preview();
            }
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    pub fn delete_base_layer(mut self: Pin<&mut Self>) {
        let viewport = *self.viewport.borrow();
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    if session.doc.background().locked {
                        Err("背景已锁定，先点击锁图标解锁".into())
                    } else if session.doc.base_deleted() {
                        Ok(false)
                    } else {
                        match session.doc.delete_base() {
                            Ok(()) => {
                                session.dirty = true;
                                Ok(true)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        };
        match result {
            Ok(true) => {
                {
                    let mut guard = self.session.borrow_mut();
                    if let Some(s) = guard.as_mut() {
                        s.refit_if_needed(viewport);
                    }
                }
                self.as_mut().refresh_preview();
                println!("{{\"phase\":\"ui\",\"event\":\"base-deleted\"}}");
            }
            Ok(false) => {}
            Err(message) => self.as_mut().set_status(QString::from(message.as_str())),
        }
    }

    pub fn drag_translate_begin(mut self: Pin<&mut Self>) {
        // ★起手先把可能残留的旋转 / 缩放临时预览态清干净。合成器只要还停在
        //   special 分支，画的就是「旧快照 + 旧 offset」，而 layers_json 报的
        //   是当前文档的新 offset —— 框跟着鼠标走、内容钉在原地。旋转 45°
        //   之后拖图层最容易撞上（只有旋转会设置 live_rotate）。
        let stale = {
            let mut guard = self.session.borrow_mut();
            guard
                .as_mut()
                .map(|s| s.clear_live_gestures())
                .unwrap_or((false, false, false, false))
        };
        if stale.0 || stale.1 || stale.2 || stale.3 {
            println!(
                "{{\"phase\":\"ui\",\"event\":\"live-stale\",\"where\":\"drag-begin\",\
                 \"rotate_live\":{},\"live_rotate\":{},\"live_scale\":{},\"cap\":{}}}",
                stale.0, stale.1, stale.2, stale.3
            );
            // 立刻按真实文档重画一帧，把残留的临时合成帧换掉。
            self.as_mut().refresh_preview();
        }
        // ★批量（多选 ≥2 / 组选中）：一整组实时平移，落定一条 Batch 历史。
        let targets = batch_targets_of(&*self, false);
        if targets.len() >= 2 {
            let mut guard = self.session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                if let Some(b) = build_batch_state(session, &targets, BATCH_MOVE) {
                    session.put_batch_state(b);
                }
            }
            return;
        }
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        if self.layer_locked(ix) {
            return;
        }
        // 起点不再是 BridgeRust 上另一个孤立字段，而是统一会话的一部分：
        // 缩放 / 旋转起手时清会话会连带把旧起点一起丢掉，不会再出现
        // 「新手势已经起手、旧 drag_start 还留着」的错位。
        let mut guard = self.session.borrow_mut();
        if let Some(session) = guard.as_mut() {
            if let Some(layer) = session.doc.layers.get(ix) {
                let start = layer.offset();
                let start_center = layer.xform().as_ref().map(|t| t.center);
                session.transform = Some(TransformSession::Move {
                    index: ix,
                    start,
                    start_center,
                    last: start,
                });
            }
        }
    }

    pub fn drag_translate_update(mut self: Pin<&mut Self>, dx: i32, dy: i32) {
        // 批量移动：整组按「起手快照 + 总位移」实时写文档（不记历史）。
        let handled: Option<bool> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                Some(session) if session.batch_kind() == Some(BATCH_MOVE) => {
                    let Some(mut b) = session.take_batch_state() else {
                        return;
                    };
                    let same = b.live && b.delta == (dx, dy);
                    if !same {
                        apply_batch_move(&mut session.doc, &mut b, dx, dy);
                    }
                    session.put_batch_state(b);
                    Some(!same)
                }
                _ => None,
            }
        };
        if let Some(changed) = handled {
            if changed {
                self.refresh_preview();
            }
            return;
        }
        let Some((start, start_center)) =
            self.session
                .borrow()
                .as_ref()
                .and_then(|s| match s.transform.as_ref() {
                    Some(TransformSession::Move {
                        start,
                        start_center,
                        ..
                    }) => Some((*start, *start_center)),
                    _ => None,
                })
        else {
            return;
        };
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        if self.layer_locked(ix) {
            return;
        }
        {
            let guard = self.session.borrow();
            match guard.as_ref() {
                Some(session) => {
                    // Skip render when the offset did not actually change.
                    if session.doc.layers.get(ix).map(|l| l.offset())
                        == Some((start.0 + dx, start.1 + dy))
                    {
                        return;
                    }
                }
                None => return,
            }
        }
        {
            let mut guard = self.session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                let next = (start.0 + dx, start.1 + dy);
                if let Some(layer) = session.doc.layers.get_mut(ix) {
                    // Live preview only: no history entry until commit.
                    layer.set_offset(next);
                    // ★参数层与 offset 同步（见 TransformSession::Move 的注释）：
                    // 渲染走 transform.center，不跟着动就会「框走、内容不动」。
                    if let (Some(c), Some(t)) = (start_center, layer.xform_mut()) {
                        t.center = (c.0 + dx as f64, c.1 + dy as f64);
                    }
                }
                if let Some(TransformSession::Move { last, .. }) = session.transform.as_mut() {
                    *last = next;
                }
            }
        }
        self.refresh_preview();
    }

    pub fn drag_translate_end(mut self: Pin<&mut Self>, commit: bool) {
        let viewport = *self.viewport.borrow();
        // ★落定前先撤掉 Tier 1 纹理（gpuLive → false），两件事一起解决：
        //   1) 批量提交会 `take_batch_state`，`transform` 被清空；紧接着的
        //      refresh 里 `gpu_update_rect` 读不到 `b.delta`，只能按 (0,0)
        //      重算 → `gpuRectJson` 被打回起手位置 → 整组纹理「跳回原处」，
        //      松手瞬间在原位闪一下（用户报的现象）。
        //   2) 提前结束 GPU 后，这次 refresh 不再走 `gpu-skip`，会真的产出一帧
        //      落定画面 —— QML 侧「等新帧上屏再淡出」才有帧可等。
        {
            let mut guard = self.session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                session.gpu_end();
            }
        }
        self.as_mut().set_gpu_live(false);
        // 批量落定：取消 = 整组回滚；提交 = 一条 Batch 历史。
        let batch: Option<Result<bool, String>> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                Some(session) if session.batch_kind() == Some(BATCH_MOVE) => {
                    let Some(b) = session.take_batch_state() else {
                        return;
                    };
                    if commit {
                        let r = commit_batch(&mut session.doc, &b);
                        if let Ok(true) = r {
                            session.dirty = true;
                        }
                        Some(r)
                    } else {
                        rollback_batch(&mut session.doc, &b);
                        Some(Ok(false))
                    }
                }
                _ => None,
            }
        };
        if let Some(result) = batch {
            self.as_mut().apply_layer_edit(viewport, result);
            println!("{{\"phase\":\"ui\",\"event\":\"batch-move-end\",\"commit\":{commit}}}");
            return;
        }
        let Some((_, start, start_center)) = self
            .session
            .borrow_mut()
            .as_mut()
            .and_then(|s| s.take_move_start())
        else {
            return;
        };
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => {
                    let cur = session
                        .doc
                        .layers
                        .get(ix)
                        .map(|l| l.offset())
                        .unwrap_or(start);
                    // 参数层的 center 也回到起手时的值：提交走 translate_layer
                    // （它按 center 加位移），不回滚就会把拖动量算两遍。
                    if !commit || cur == start {
                        // Roll back the live (history-free) offset.
                        if let Some(layer) = session.doc.layers.get_mut(ix) {
                            layer.set_offset(start);
                            if let (Some(c), Some(t)) = (start_center, layer.xform_mut()) {
                                t.center = c;
                            }
                        }
                        Ok(true)
                    } else {
                        // Reset to the drag start, then translate once so the
                        // history op records from=start to=cur.
                        if let Some(layer) = session.doc.layers.get_mut(ix) {
                            layer.set_offset(start);
                            if let (Some(c), Some(t)) = (start_center, layer.xform_mut()) {
                                t.center = c;
                            }
                        }
                        match session
                            .doc
                            .translate_layer(ix, cur.0 - start.0, cur.1 - start.1)
                        {
                            Ok(()) => {
                                session.dirty = true;
                                Ok(true)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                }
            }
        };
        self.apply_layer_edit(viewport, result);
    }

    // ---- 混合模式（P0）------------------------------------------------
    pub fn blend_mode_count(self: Pin<&mut Self>) -> i32 {
        editcore::BlendMode::count()
    }

    pub fn blend_mode_label(self: Pin<&mut Self>, index: i32) -> QString {
        editcore::BlendMode::from_index(index)
            .map(|m| QString::from(m.label()))
            .unwrap_or_default()
    }

    pub fn layer_blend_mode(self: Pin<&mut Self>, index: i32) -> i32 {
        let ix = if index < 0 {
            *self.selected_layer()
        } else {
            index
        };
        self.session
            .borrow()
            .as_ref()
            .and_then(|s| s.doc.layers.get(ix.max(0) as usize))
            .map(|l| l.blend.index())
            .unwrap_or(0)
    }

    pub fn set_layer_blend_mode(mut self: Pin<&mut Self>, index: i32, mode: i32) {
        let Some(to) = editcore::BlendMode::from_index(mode) else {
            self.as_mut()
                .set_status(QString::from("未知的混合模式索引"));
            return;
        };
        let ix = if index < 0 {
            *self.selected_layer()
        } else {
            index
        };
        let Some(ix) = self.selected_guard(ix) else {
            return;
        };
        if self.layer_locked(ix) {
            self.as_mut().set_status(QString::from("图层已锁定"));
            return;
        }
        let viewport = *self.viewport.borrow();
        let result: Result<bool, String> = {
            let mut guard = self.session.borrow_mut();
            match guard.as_mut() {
                None => Err("no document".into()),
                Some(session) => session
                    .doc
                    .set_layer_blend(ix, to)
                    .map(|()| {
                        session.dirty = true;
                        true
                    })
                    .map_err(|e| e.to_string()),
            }
        };
        self.apply_layer_edit(viewport, result);
    }
}
