//! A2 · 手势收尾的唯一落定入口。
//!
//! 旧路径是「QML 先调四个 `*end` 旧函数落定，再调 `transform_end` 清场」，
//! 同一件事两段代码、四个入口，AI 改手势时极易只改其中一条。
//! 本模块把四种落定逻辑按 `TransformSession` 变体收进
//! [`Bridge::transform_end`] 一个入口，旧函数全部删除。
//!
//! ★落定参数必须通过 `settle` 传进来，不能只读会话：QML 按 16/60ms 节流
//! 调 update，会话里存的是**上一帧**；缩放的等比高度反解、旋转的「最后一帧
//! 还没画出来」都在松手那一刻才算最终值。本步只搬落定逻辑，不改采样/取整。
//!
//! live 写入规则（搬迁前后一致）：
//! * `Move` / `Batch(Move)`：每帧改文档 offset/center，**不动像素、不记历史**；
//!   落定时回滚到起手再记一条历史。
//! * `Batch(Scale/Rotate)`：每帧改参数并烘一版位图，**不记历史**；落定时回滚
//!   到起手再记一条 Batch。
//! * `Scale` / `Rotate` 单层：每帧只改合成器里的临时快照，**文档像素完全不动**；
//!   落定时一次 `SetLayerTransform`（「不扩展」旋转是唯一烘焙例外）。
//! * `nudge`：复用 `Move` 会话，靠 `nudge_active` 判归属 —— 会话被别的手势
//!   接管时只清标记，绝不提交别人的位移。

use super::super::*;
use super::transform::{MAGNET_TOL, MOD_MAGNET, MOD_SHIFT};
use editcore::snap::SnapResult;
use serde::Deserialize;

const SETTLE_VERSION: u32 = 1;

/// 松手瞬间的最终参数。`v` 用于后续演进时拒绝旧格式而不是静默套默认值。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(in crate::bridge) struct TransformSettle {
    pub v: u32,
    // 缩放
    pub w: i32,
    pub h: i32,
    pub ox: i32,
    pub oy: i32,
    pub fx: bool,
    pub fy: bool,
    pub edges: i32,
    pub kx: f64,
    pub ky: f64,
    // 旋转
    pub deg: f64,
    pub expand: bool,
}

impl TransformSettle {
    pub(in crate::bridge) fn parse(text: &str) -> Self {
        if text.trim().is_empty() {
            return Self::default();
        }
        match serde_json::from_str::<Self>(text) {
            Ok(v) if v.v <= SETTLE_VERSION => v,
            Ok(v) => {
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"settle-version\",\"got\":{},\"want\":{}}}",
                    v.v, SETTLE_VERSION
                );
                Self::default()
            }
            Err(e) => {
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"settle-invalid\",\"why\":\"{}\"}}",
                    e.to_string().replace('"', "'")
                );
                Self::default()
            }
        }
    }
}

pub(in crate::bridge) fn scale_settle_json(
    w: i32,
    h: i32,
    ox: i32,
    oy: i32,
    fx: bool,
    fy: bool,
    edges: i32,
    kx: f64,
    ky: f64,
) -> String {
    serde_json::json!({
        "v": SETTLE_VERSION,
        "w": w, "h": h, "ox": ox, "oy": oy,
        "fx": fx, "fy": fy, "edges": edges, "kx": kx, "ky": ky
    })
    .to_string()
}

pub(in crate::bridge) fn rotate_settle_json(deg: f64, expand: bool) -> String {
    serde_json::json!({
        "v": SETTLE_VERSION, "deg": deg, "expand": expand
    })
    .to_string()
}

impl qobject::Bridge {
    /// 手势唯一的收尾入口：清场 → 按会话变体落定 → 出真实帧。
    /// `commit=false` 走统一 abort（移动 / 批量回滚，其余丢弃临时快照）。
    pub fn transform_end(
        mut self: Pin<&mut Self>,
        commit: bool,
        mods: i32,
        settle: QString,
    ) -> bool {
        let settle = TransformSettle::parse(settle.to_string().as_str());

        // 方向键的归属守卫：会话被鼠标 / 缩放 / 旋转接管后，
        // 空闲收尾绝不能把别人的位移当自己的提交。
        let (nudge_active, nudge_ours) = {
            let guard = self.session.borrow();
            match guard.as_ref() {
                Some(s) => (
                    s.nudge_active,
                    s.nudge_active
                        && (matches!(s.transform, Some(TransformSession::Move { .. }))
                            || s.batch_kind() == Some(BATCH_MOVE)),
                ),
                None => (false, false),
            }
        };
        if nudge_active {
            if let Some(s) = self.session.borrow_mut().as_mut() {
                s.nudge_active = false;
            }
            if !nudge_ours {
                return false;
            }
        }

        {
            let mut guard = self.session.borrow_mut();
            if let Some(s) = guard.as_mut() {
                s.mods = mods;
                s.snap = SnapResult::default();
                s.snap_statics.clear();
                s.gesture = -1;
                s.gpu_end();
            }
        }
        self.as_mut().set_gpu_live(false);
        if !commit {
            return self.as_mut().transform_abort();
        }

        let viewport = *self.viewport.borrow();
        let (batch_kind, is_move, is_scale, is_rotate) = {
            let guard = self.session.borrow();
            let s = guard.as_ref();
            (
                s.and_then(|s| s.batch_kind()),
                matches!(
                    s.and_then(|s| s.transform.as_ref()),
                    Some(TransformSession::Move { .. })
                ),
                matches!(
                    s.and_then(|s| s.transform.as_ref()),
                    Some(TransformSession::Scale(_))
                ),
                matches!(
                    s.and_then(|s| s.transform.as_ref()),
                    Some(TransformSession::Rotate { .. })
                ),
            )
        };

        let result = if let Some(kind) = batch_kind {
            Some(self.as_mut().land_batch(kind, &settle, mods))
        } else if is_move {
            Some(self.as_mut().land_move())
        } else if is_scale {
            self.as_mut().land_scale(&settle);
            None
        } else if is_rotate {
            self.as_mut().land_rotate(&settle, mods);
            None
        } else {
            None
        };
        if let Some(r) = result {
            self.as_mut().apply_layer_edit(viewport, r);
        }
        // ★真实渲染，不能用 epoch 判重用：live 期间像素/offset 已动而 epoch
        // 故意不变（不记历史），按 epoch 复用会把拖动前那一帧顶上屏。
        self.as_mut().refresh_preview();
        true
    }

    /// 批量落定：取消已在 `transform_abort` 里整组回滚，这里只处理提交。
    fn land_batch(
        self: Pin<&mut Self>,
        kind: i32,
        settle: &TransformSettle,
        mods: i32,
    ) -> Result<bool, String> {
        let mut guard = self.session.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return Err("no document".into());
        };
        let Some(mut b) = session.take_batch_state() else {
            return Ok(false);
        };
        let r = match kind {
            BATCH_MOVE => commit_batch(&mut session.doc, &b),
            BATCH_SCALE => {
                let w = settle.w.max(1) as u32;
                let h = settle.h.max(1) as u32;
                apply_batch_scale(
                    &mut session.doc,
                    &mut b,
                    (settle.ox as f64, settle.oy as f64, w as f64, h as f64),
                );
                commit_batch(&mut session.doc, &b)
            }
            BATCH_ROTATE => {
                let snapped = editcore::snap_angle(
                    settle.deg,
                    mods & MOD_SHIFT != 0,
                    15.0,
                    if mods & MOD_MAGNET != 0 {
                        MAGNET_TOL
                    } else {
                        0.0
                    },
                );
                apply_batch_rotate(&mut session.doc, &mut b, snapped);
                commit_batch(&mut session.doc, &b)
            }
            _ => Ok(false),
        };
        if let Ok(true) = r {
            session.dirty = true;
        }
        let event = match kind {
            BATCH_SCALE => "batch-scale-end",
            BATCH_ROTATE => "batch-rotate-end",
            _ => "batch-move-end",
        };
        println!(
            "{{\"phase\":\"ui\",\"event\":\"{event}\",\"commit\":true,\
             \"w\":{},\"h\":{},\"deg\":{:.2}}}",
            settle.w, settle.h, settle.deg
        );
        r
    }

    /// 单层移动落定：先撤 Tier 1 纹理（避免 `take_batch_state` / refresh 读到
    /// 归零的 delta 导致「松手跳回原处」），回滚到起手再记一条历史。
    fn land_move(self: Pin<&mut Self>) -> Result<bool, String> {
        let Some((_, start, start_center)) = self
            .session
            .borrow_mut()
            .as_mut()
            .and_then(|s| s.take_move_start())
        else {
            return Ok(false);
        };
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return Ok(false);
        };
        let mut guard = self.session.borrow_mut();
        let Some(session) = guard.as_mut() else {
            return Err("no document".into());
        };
        let cur = session
            .doc
            .layers
            .get(ix)
            .map(|l| l.offset())
            .unwrap_or(start);
        if cur == start {
            if let Some(layer) = session.doc.layers.get_mut(ix) {
                layer.set_offset(start);
                if let (Some(c), Some(t)) = (start_center, layer.xform_mut()) {
                    t.center = c;
                }
            }
            return Ok(true);
        }
        // 回到起手，再 translate 一次，让历史记录 from=start / to=cur。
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

    /// 单层缩放落定：参数化写回一条 `SetLayerTransform`，不烘焙、不累积插值。
    fn land_scale(mut self: Pin<&mut Self>, settle: &TransformSettle) {
        let Some(ix) = self.selected_guard(*self.selected_layer()) else {
            return;
        };
        let mut outcome: Result<bool, String> = Ok(false);
        {
            let mut guard = self.session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                // 文档位图从未被 live 缩放改过，取消无需回滚。
                match session.take_scale_state() {
                    Some(ls) if ls.index == ix => {
                        let to = Size::new(settle.w.max(1) as u32, settle.h.max(1) as u32);
                        // 所有图层都走参数化落定：从 source 按目标外接框反解
                        // scale，旋转 / 斜切过的层也不会每轮多一次插值。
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
                        let cumulative = (t.flip.0 ^ settle.fx, t.flip.1 ^ settle.fy);
                        let skew = (settle.kx, settle.ky);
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
                            // 拖回原始尺寸（±2px 手柄误差）时回到 1:1 原图。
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
                            if t.set_bounds_rect(
                                editcore::RectF::new(settle.ox as f64, settle.oy as f64, fw, fh),
                                (settle.edges.max(0) as u8) & 0x2d,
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
                self.as_mut().set_dirty(true);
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
            Ok(false) => {}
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

    /// 单层旋转落定：按累计角吸附，参数化写回；「不扩展」才烘焙进位图。
    fn land_rotate(self: Pin<&mut Self>, settle: &TransformSettle, mods: i32) {
        {
            let mut guard = self.session.borrow_mut();
            let Some(session) = guard.as_mut() else {
                return;
            };
            // 吸附按累计角算，base 要在 take 之前偷看。
            let base = match session.transform.as_ref() {
                Some(TransformSession::Rotate { live, .. }) => live.base_degrees as f64,
                _ => 0.0,
            };
            let degrees = editcore::snap_angle(
                base + settle.deg,
                mods & MOD_SHIFT != 0,
                15.0,
                if mods & MOD_MAGNET != 0 {
                    MAGNET_TOL
                } else {
                    0.0
                },
            ) - base;
            let Some(st) = session.take_rotate_live() else {
                // 迟到 / 重复的收尾：会话已结束但临时预览态可能残留，清掉重画。
                let stale = session.clear_live_gestures();
                if stale.0 || stale.1 || stale.2 || stale.3 {
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"live-stale\",\"where\":\"rotate-finish\",\
                         \"rotate_live\":{},\"live_rotate\":{},\"live_scale\":{},\"cap\":{}}}",
                        stale.0, stale.1, stale.2, stale.3
                    );
                }
                return;
            };
            let total = st.base_degrees + degrees as f32;
            // 净效果为零（含压根没动）：文档没被改过，什么都不用做。取消也
            // 不清连续会话锚点，否则下一轮会拿烘焙过的位图当原图，框平白大一圈。
            if (total - st.base_degrees).abs() >= 0.001 {
                let commit_t0 = std::time::Instant::now();
                // 摆放按起手时的精确中心：转轴就是中心，尺寸怎么变中心都不动。
                let (cx, cy) = st.start_center;
                let (start_offset, start_size) = (
                    st.start.offset(),
                    (st.start.img().width(), st.start.img().height()),
                );
                if settle.expand {
                    let layer = &session.doc.layers[st.index];
                    let mut t = layer.xform().cloned().unwrap_or_else(|| {
                        LayerTransform::from_offset(
                            layer.img().clone(),
                            layer.offset().0,
                            layer.offset().1,
                        )
                    });
                    t.rotation = total as f64;
                    t.center = (cx, cy);
                    if session.doc.set_layer_transform(st.index, Some(t)).is_ok() {
                        let placed = session.doc.layers[st.index].offset();
                        let new_size = session.doc.layers[st.index].img().dimensions();
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"rotate-place\",\"start\":[{},{}],\"start_size\":[{}x{}],\
                             \"new_size\":[{}x{}],\"placed\":[{},{}],\"center\":[{:.3},{:.3}]}}",
                            start_offset.0, start_offset.1, start_size.0, start_size.1,
                            new_size.0, new_size.1, placed.0, placed.1, cx, cy
                        );
                    }
                } else {
                    let (image, _delta) = editcore::rotate_image_hq(&st.before.img(), total, false);
                    let offset = (
                        editcore::round_center(cx - image.width() as f64 / 2.0) as i32,
                        editcore::round_center(cy - image.height() as f64 / 2.0) as i32,
                    );
                    let mut after = (*st.start).clone();
                    if let Some(r) = after.raster_mut() {
                        r.image = image;
                        r.offset = offset;
                        r.transform = None;
                    }
                    if *st.start != after {
                        let _ = session
                            .doc
                            .commit_layer(st.index, (*st.start).clone(), after);
                    }
                }
                session.rotate_origin = None;
                let _ = (st.keep, &st.before);
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"rotate-commit\",\"ms\":{},\"degrees\":{:.2}}}",
                    commit_t0.elapsed().as_millis(),
                    total
                );
            }
        }
        // 收尾保险：任何分支都不把临时预览态留给下一次手势。
        {
            let mut guard = self.session.borrow_mut();
            if let Some(s) = guard.as_mut() {
                s.clear_live_gestures();
            }
        }
    }
}
