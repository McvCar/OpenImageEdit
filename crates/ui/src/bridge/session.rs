// Session 渲染管线核心。所有项标 pub(in crate::bridge)，mod.rs 再导出。
use std::collections::HashMap;

use super::*;

pub(in crate::bridge) struct Session {
    pub(in crate::bridge) id: u32,
    pub(in crate::bridge) doc: Document,
    pub(in crate::bridge) source: Option<PathBuf>,
    pub(in crate::bridge) zoom: f64,
    pub(in crate::bridge) fit: bool,
    pub(in crate::bridge) render_count: u32,
    pub(in crate::bridge) dirty: bool,
    /// Save quality snapshot from AppConfig at session creation (updated
    /// live by `update_save_quality`).
    pub(in crate::bridge) save_quality: u8,
    /// Mark index hidden from the PREVIEW only while its text is being
    /// edited inline in QML (the TextInput overlays the real mark). -1 = none.
    pub(in crate::bridge) preview_hidden_mark: i32,
    /// ★ P0-2b1：移动 / 八向缩放 / 旋转三种手势的**唯一**进行中会话。
    ///
    /// 旧实现把 live 预览态拆成 4 个独立 Option（外加 BridgeRust 里的
    /// `drag_start_offset`），每个 begin/update/end 各清各的；只要有一处
    /// 漏了收尾，合成器就一直画「旧快照 + 旧 offset」，而 `layers_json`
    /// 已经报出新框 —— 用户看到的「框被拖走、内容钉在原地」「放手角度
    /// 复位」都出在这里。改成枚举变体后三种手势在类型层面互斥，会话
    /// 结束就是整体消失，清理点只剩一个。
    pub(in crate::bridge) transform: Option<TransformSession>,
    /// 选区缩放手柄的「当前是否已越过对边」。负宽高拖拽一帧一帧地进来，
    /// 只在符号翻转的那一帧真正镜像 mask（每帧都翻会让拖动中的内容来回抖）。
    /// `sel_resize_begin` 在按下手柄时清零。
    pub(in crate::bridge) sel_flip_sign: (bool, bool),
    /// Cached preview-scaled base/layers; invalidated by doc.edit_epoch so
    /// live drag ticks skip the per-layer resample.
    pub(in crate::bridge) composer: render::PreviewComposer,
    /// Display size of the last rendered preview. A window resize almost
    /// always shifts the fit zoom by a fraction of a pixel, which would
    /// otherwise re-render (and re-encode the BMP) for a preview identical to
    /// the one already on screen.
    pub(in crate::bridge) last_display: Size,
    /// Result of the last non-special render (see [`CachedRender`]). Pure
    /// zoom ticks above 100% clamp to the same preview target, so the whole
    /// composite + BMP encode + disk write collapses into a URL reuse.
    pub(in crate::bridge) last_render: Option<CachedRender>,
    /// GPU 三明治纹理缓存（见 [`GpuBakeCache`]）：同一层反复起手零重烘。
    pub(in crate::bridge) gpu_bake_cache: Option<GpuBakeCache>,
    /// Open "调整颜色" panel: the scope captured when it opened plus the live
    /// parameters. Document pixels are NOT touched until `adjust_commit`.
    pub(in crate::bridge) adjust: Option<AdjustLive>,
    /// Original (width, height) when downsampling-first open shrank this
    /// document. The status bar keeps a persistent hint (refreshes rebuild
    /// the status text, so a one-shot message would be wiped instantly).
    pub(in crate::bridge) downsampled_from: Option<(u32, u32)>,
    /// True only when the document was assembled from real PSD layer seeds.
    /// A composite-only PSD (stage 2 failed / skipped / flat / downsampled)
    /// must NOT be written back as PSD — that would destroy the original
    /// layer stack (§8). Plain image documents leave this false but can still
    /// be "Saved As" a new PSD (a fresh layered file from their flat pixels).
    pub(in crate::bridge) psd_layered: bool,
    /// True when the layer stack lost structure that a PSD write-back cannot
    /// represent (baked styles / adjustment layers, non-Normal blend modes,
    /// layers clipped to the canvas or skipped). Groups, masks and clipping
    /// ARE written back now, so they no longer set this flag on their own.
    /// Ctrl+S asks for confirmation once instead of baking those losses into
    /// the source file.
    pub(in crate::bridge) psd_lossy: bool,
    /// 字节级补丁保存所需的上下文（装载时抓）。`None` = 只能整份重编码：
    /// 非分层稿、降采样、非 8bit RGB，或用了「合并预览」占位。
    ///
    /// 有它的时候，保存会把**没改动过**的层整条照抄原文件（风格块、调整层、
    /// 文字描述符、画布外像素都留着），只重写真正动过的记录；结构一变
    /// （增删层 / 改组）就自动回退整份重编码。
    pub(in crate::bridge) psd_patch: Option<PsdPatch>,
    /// Decoder hint shown in the status bar (e.g. PSD flattened preview).
    pub(in crate::bridge) note: Option<String>,
    /// 分层编辑态的「原生预览校准」。None = 当前不是可校准的分层文档。
    pub(in crate::bridge) calibration: Option<Calibration>,
    /// Screen device-pixel-ratio (OS scaling, e.g. 1.25 at 125%). Kept on the
    /// session so `refit`/`from_decoded` can compute a correct fit zoom even
    /// before the first `render`. Mirrors the bridge's `dpr` (synced by
    /// `set_dpr`); used by `fit_zoom`/`display_size` to make 100% mean
    /// 1 image px = 1 *physical* px (Photos/PS convention).
    pub(in crate::bridge) dpr: f64,
    /// Quick mask (PS's Q): dim everything OUTSIDE the selection in the
    /// PREVIEW only, so the feathered soft edge becomes visible.
    pub(in crate::bridge) quick_mask: bool,
    /// Bumped by every selection mutation; QML re-pulls the outline when the
    /// published copy of it changes. Kept on the session so a plain refresh
    /// never looks like a selection change.
    pub(in crate::bridge) sel_rev: u32,
    /// 修复 / 油漆类工具的进行中手势。拖动期间像素直接写进文档（不记
    /// 历史），松手时补成一条撤销记录 —— 与选区的手势模型一致。
    pub(in crate::bridge) brush_live: Option<BrushLive>,
    pub(in crate::bridge) gradient_live: Option<GradientLive>,
    pub(in crate::bridge) patch_live: Option<PatchLive>,
    /// 修补工具圈出来的区域（画布坐标）。第二次拖动把这块区域拖到取样点。
    pub(in crate::bridge) patch_region: Option<SelectionMask>,
    /// 修复画笔的取样锚点（画布坐标），Alt + 点击设置。
    pub(in crate::bridge) heal_source: Option<(f32, f32)>,
    /// 连续旋转会话的原图锚点（见 `RotateOrigin`）。**P0-2b2 起已退场**：
    /// 累计角度和未插值原图改由 `Layer::transform` 参数层持有，本字段只是
    /// 旧合成缓存的兼容位，落定后恒为 None，不再参与任何读取。
    pub(in crate::bridge) rotate_origin: Option<RotateOrigin>,
    /// 旋转会话自增号（见 `LiveRotate::token`）。同样是跨会话的缓存版本号。
    pub(in crate::bridge) rotate_token: u64,
    // ---- P0-4 智能参考线 / P0-2b2 mods 透传 ----
    /// 起手时预生成并排序的静态候选（画布 / 其它图层 / 选区）。
    pub(in crate::bridge) snap_statics: Vec<editcore::snap::SnapCandidate>,
    /// 最近一次求解结果；随每帧 refresh 下发成 `guides_json`。
    pub(in crate::bridge) snap: editcore::snap::SnapResult,
    /// QML 透传的 `Qt::KeyboardModifiers` 位掩码，修饰键语义一律在 Rust 解释。
    pub(in crate::bridge) mods: i32,
    /// 显示像素 / 图像像素；`8 / disp_scale` 就是 8 显示像素阈值。
    pub(in crate::bridge) disp_scale: f64,
    /// 统一三件套记录的起点（图像坐标）、起手外接框与手势类型。
    pub(in crate::bridge) gesture: i32,
    pub(in crate::bridge) gesture_start: (f64, f64),
    pub(in crate::bridge) gesture_rect: (f64, f64, f64, f64),
    // ---- 拼图咬合（内容占位吸附） ----
    /// 移动图层的**内容框**（alpha 包围盒，画布坐标）。`None` = 内容全透明
    /// 或图层已旋转（投影失真，退回纯外框吸附）。
    pub(in crate::bridge) fit_content: Option<editcore::layer_transform::RectF>,
    /// 起手时记录的手势目标图层，供每帧重建占位栅格时排除自己。
    pub(in crate::bridge) gesture_index: i32,
    /// 复用的占位栅格（每帧按当前内容框重建，窗口很小）。
    pub(in crate::bridge) fit_occ: editcore::alpha_fit::Occupancy,
    /// Tier 1 拖动帧**跳过**的 CPU 全幅合成次数（计数器断言：启用快路径后
    /// 每次拖动都应递增，而实际合成次数为 0）。
    pub(in crate::bridge) full_composites: u32,
    // ---- P0-2b2 Tier 1 GPU 快路径 ----
    /// true 时 render() 直接复用上一帧 URL，QML 改用「静态层 + 活动层」两纹理。
    pub(in crate::bridge) gpu_live: bool,
    pub(in crate::bridge) gpu_static_url: String,
    pub(in crate::bridge) gpu_active_url: String,
    /// 三明治上层：活动层**之上**所有可见层的透明底合成（拖任何一层都用）。
    pub(in crate::bridge) gpu_above_url: String,
    /// 活动纹理是整幅画布（带蒙版 / 剪贴的活动层在起手时烘进画布坐标；
    /// 批量移动时是整组烘成一张）：显示矩形从 (0,0) 起，跟随手势位移。
    pub(in crate::bridge) gpu_full: bool,
    /// true = 活动纹理是「多选整组」烘出来的（矩形按批量会话的位移走）。
    pub(in crate::bridge) gpu_batch: bool,
    /// gpu_full 单层纹理的起手 offset（实时矩形按它与当前 offset 的差平移）。
    pub(in crate::bridge) gpu_start_offset: (i32, i32),
    pub(in crate::bridge) gpu_index: usize,
    /// 活动层显示矩形 + 不透明度（QML 逻辑像素）：x, y, w, h, opacity。
    pub(in crate::bridge) gpu_rect: (f64, f64, f64, f64, f64),
    /// 起手时的设备像素比：拖动帧的平移量要按**物理像素整数**落点（见
    /// `snap_phys`），所以存一份。
    pub(in crate::bridge) gpu_dpr: f64,
    /// 当前 GPU 快路径是否由**方向键 nudge** 建立（区别于鼠标拖动）。
    /// 任何其它手势起手都会走 `clear_live_gestures` 把它清掉，nudge 的
    /// 空闲落定据此判断会话是否还属于自己的，避免误提交别人的位移。
    pub(in crate::bridge) nudge_active: bool,
    // ---- 组样式影子层的跟随刷新（decode::rebake_group_styles）----
    /// 文档签名（epoch + 层表指纹）。变了才扫一遍样式组，活帧拖动零开销
    /// （活帧手势在 rebake_group_styles 里直接短路）。
    pub(in crate::bridge) fx_sig: u64,
    /// 每个带影子层的组一份输入指纹；指纹变了才真正重新烘焙。
    pub(in crate::bridge) fx_hashes: decode::RebakeHashes,
}

impl Session {
    /// 丢弃所有「手势进行中」的临时预览态。
    ///
    /// 旋转 / 缩放拖动期间合成器走 special 分支：用拖动起手的快照 + 固定
    /// 的 offset / 角度临时画一帧，文档像素不动。正常由 `*_finish` 收尾清掉；
    /// 一旦 QML 丢了 release / canceled（浮层抢焦点、切窗口、手柄在拖动中
    /// 被隐藏），这些状态会**残留**。之后拖图层时 `layers_json` 照常报新
    /// offset（框跟着鼠标走），预览却还在用旧快照和旧 offset（内容钉在原
    /// 地）—— 就是「旋转 45° 后拖选框，框被拖走、图层不动」。旋转后特别
    /// 容易撞上，因为只有旋转会设置 `live_rotate`。
    ///
    /// 不动 `rotate_origin`：它只决定下一次旋转从哪张原图起手，不参与合成。
    /// 返回清理前的状态给调用方打诊断日志。
    pub(in crate::bridge) fn clear_live_gestures(&mut self) -> (bool, bool, bool, bool) {
        // ★统一会话后只剩一个 take：不可能再出现「清了缩放却漏了旋转帧」
        // 这种半截状态。返回值仍按旧四元组报，live-stale 日志不变。
        // 任何新手势起手都意味着旧的 nudge 已被打断，落定时不得再提交它。
        self.nudge_active = false;
        match self.transform.take() {
            Some(ts) => {
                // 批量会话的实时量已经写进文档（无历史），丢弃会话前必须
                // 回滚，否则文档会停在一个「没历史、也回不去」的半截状态。
                if let TransformSession::Batch(b) = &ts {
                    rollback_batch(&mut self.doc, b);
                }
                ts.stale_flags()
            }
            None => (false, false, false, false),
        }
    }

    /// 取走批量会话（不自动回滚：调用方决定先提交还是先回滚）。
    pub(in crate::bridge) fn take_batch_state(&mut self) -> Option<BatchState> {
        match self.transform.take() {
            Some(TransformSession::Batch(b)) => Some(b),
            other => {
                self.transform = other;
                None
            }
        }
    }

    /// 放回批量会话（实时帧由调用方继续维护）。
    pub(in crate::bridge) fn put_batch_state(&mut self, b: BatchState) {
        self.transform = Some(TransformSession::Batch(b));
    }

    /// 当前是否处在某种批量会话中（移动 / 缩放 / 旋转）。
    pub(in crate::bridge) fn batch_kind(&self) -> Option<i32> {
        match self.transform.as_ref() {
            Some(TransformSession::Batch(b)) => Some(b.kind),
            _ => None,
        }
    }

    /// 取走移动会话的起点并结束会话。不是移动会话就原样放回，避免误删。
    pub(in crate::bridge) fn take_move_start(
        &mut self,
    ) -> Option<(usize, (i32, i32), Option<(f64, f64)>)> {
        match self.transform.take() {
            Some(TransformSession::Move {
                index,
                start,
                start_center,
                ..
            }) => Some((index, start, start_center)),
            other => {
                self.transform = other;
                None
            }
        }
    }

    /// 取走缩放会话（同时结束它），返回起手快照供落定使用。
    pub(in crate::bridge) fn take_scale_state(&mut self) -> Option<LiveScaleState> {
        match self.transform.take() {
            Some(TransformSession::Scale(ls)) => Some(ls),
            other => {
                self.transform = other;
                None
            }
        }
    }

    /// 取走旋转会话（连同拖动帧与预览上限一起结束）。
    pub(in crate::bridge) fn take_rotate_live(&mut self) -> Option<RotateLive> {
        match self.transform.take() {
            Some(TransformSession::Rotate { live, .. }) => Some(live),
            other => {
                self.transform = other;
                None
            }
        }
    }

    /// 旋转对话框用的「当前累计角度 + 是否扩张」。
    pub(in crate::bridge) fn rotate_state(&self) -> Option<(f32, bool)> {
        match self.transform.as_ref() {
            Some(TransformSession::Rotate { live, .. }) => {
                Some((live.base_degrees + live.last_delta, live.expand))
            }
            _ => None,
        }
    }

    /// 统一会话的诊断快照（给 `transform_state` 探针 / `--probe-session`）。
    /// A3：字段逐字保持原样，改由 serde 生成，避免手拼漏字段 / 引号错。
    pub(in crate::bridge) fn transform_state_json(&self) -> String {
        let base = TransformState {
            active: false,
            kind: None,
            index: None,
            special: None,
            cap: None,
            gpu: self.gpu_live,
            skipped: self.full_composites as u64,
            guides: self.snap.guides.len(),
            gesture: self.gesture,
            mods: self.mods,
            start: None,
            last: None,
            to: None,
            offset: None,
            flip: None,
            base: None,
            delta: None,
            frame: None,
            token: None,
            bkind: None,
            count: None,
            box_: None,
            angle: None,
            live: None,
        };
        let state = match self.transform.as_ref() {
            None => base,
            Some(ts) => {
                let mut s = TransformState {
                    active: true,
                    kind: Some(ts.kind()),
                    index: Some(ts.index()),
                    special: Some(ts.special()),
                    cap: Some(ts.cap().unwrap_or(0)),
                    ..base
                };
                match ts {
                    TransformSession::Move { start, last, .. } => {
                        s.start = Some([start.0, start.1]);
                        s.last = Some([last.0, last.1]);
                    }
                    TransformSession::Scale(ls) => {
                        s.to = Some([ls.to.width, ls.to.height]);
                        s.offset = Some([ls.offset.0, ls.offset.1]);
                        s.flip = Some([ls.flip.0, ls.flip.1]);
                    }
                    TransformSession::Rotate { live, frame, .. } => {
                        s.base = Some(live.base_degrees);
                        s.delta = Some(live.last_delta);
                        s.frame = Some(frame.is_some());
                        s.token = Some(live.token);
                    }
                    TransformSession::Batch(b) => {
                        s.bkind = Some(b.kind);
                        s.count = Some(b.items.len());
                        s.box_ = Some([b.box_.0, b.box_.1, b.box_.2, b.box_.3]);
                        s.angle = Some(b.angle);
                        s.live = Some(b.live);
                    }
                }
                s
            }
        };
        to_json(state)
    }

    /// 拉伸图层之后，把「连续旋转」的原图锚点同步到新尺寸。
    ///
    /// 旋转提交会把位图烘焙成**最小外接矩形**（四角是透明像素），锚点里
    /// 留着未插值的原图 + 累计角度，这样接着转不会一遍遍重采样。但 `rotate_
    /// origin` 的复用判据是「当前图层 image == 上次提交那一版」：用户一拖
    /// 八向手柄，位图变了，锚点立刻作废。下一次旋转只能拿这张**已经烘焙过
    /// 一次的外接矩形**当原图再转 —— 100 → 142(45°) → 拉伸 180 → 再转
    /// 45° 变成 255，框越转越大（用户反馈的「描边变得很大」）。
    ///
    /// 这里按本次缩放的同一比例把锚点里的原图也缩放一份，并把 `committed`
    /// 更新成缩放后的图层，让判据继续命中。外接矩形尺寸对原图尺寸是一次
    /// 齐次的（`bbox_w = w|cos| + h|sin|`），所以同比例缩放原图后按同角度
    /// 转回来，外接矩形仍是用户拉出来的那个尺寸；下一次旋转则从这个原图
    /// 按**累计角度**重算，不再叠加一层透明角。
    ///
    /// 不重新烘焙当前位图：拉伸的所见即所得，也不会多一条历史 / 一次插值。
    /// 镜像翻转与旋转的顺序不可交换，遇到翻转就放弃锚点（宁可退化一次）。
    pub(in crate::bridge) fn sync_rotate_origin_after_scale(
        &mut self,
        ix: usize,
        before_image: &RgbaImage,
        to: Size,
        flip: (bool, bool),
    ) {
        let (degrees, mut origin_layer) = {
            let Some(o) = self.rotate_origin.as_ref() else {
                return;
            };
            if o.index != ix || o.degrees.abs() < 0.001 || o.committed.img() != before_image {
                return;
            }
            (o.degrees, (*o.layer).clone())
        };
        if flip.0 || flip.1 {
            self.rotate_origin = None;
            return;
        }
        let sx = to.width as f64 / before_image.width().max(1) as f64;
        let sy = to.height as f64 / before_image.height().max(1) as f64;
        let ow = (origin_layer.img().width() as f64 * sx).round().max(1.0) as u32;
        let oh = (origin_layer.img().height() as f64 * sy).round().max(1.0) as u32;
        let old = (origin_layer.img().width(), origin_layer.img().height());
        // 锚点是「已缩放的原图」克隆，不再是任何 transform 的有效缓存。
        origin_layer.ensure_baked();
        *origin_layer.image_mut().unwrap() =
            render::resize_to(origin_layer.img(), Size::new(ow, oh));
        let committed = match self.doc.layers.get(ix) {
            Some(layer) => std::rc::Rc::new(layer.clone()),
            None => return,
        };
        crate::emit!(
            "{{\"phase\":\"ui\",\"event\":\"rotate-origin-scaled\",\"origin\":[{}x{}],\
             \"scaled\":[{}x{}],\"degrees\":{:.2}}}",
            old.0,
            old.1,
            ow,
            oh,
            degrees
        );
        self.rotate_origin = Some(RotateOrigin {
            index: ix,
            layer: std::rc::Rc::new(origin_layer),
            degrees,
            committed,
        });
    }

    pub(in crate::bridge) fn clear_selection(&mut self) {
        // 走文档的历史（选区是可撤销的文档状态）：Ctrl+Z 能把选区拿回来。
        let _ = self.doc.set_selection(None);
        // 快速蒙版是"看选区软边"的视图态：选区没了就自动关，否则下次
        // 新建选区时会莫名其妙处于蒙版态。
        self.quick_mask = false;
    }

    /// The mask every pixel-consuming command should use (feathered).
    pub(in crate::bridge) fn effective_selection(&self) -> Option<SelectionMask> {
        self.selection().map(|s| s.effective())
    }

    pub(in crate::bridge) fn selection(&self) -> Option<&SelectionState> {
        self.doc.selection.as_ref()
    }
}

/// Live "调整颜色" state (history-free until the panel commits).
#[derive(Debug, Clone, Copy)]
pub(in crate::bridge) struct AdjustLive {
    pub(in crate::bridge) target: AdjustTarget,
    pub(in crate::bridge) params: Adjust,
}

/// Stage-2 (PSD layer parsing) progress / result messages. The worker sends
/// one `Progress` per layer so the UI can show "已加载 k/N 层" while the
/// editing lock is held (C2-a).
pub(in crate::bridge) enum PsdLayerMsg {
    Progress {
        done: usize,
        total: usize,
    },
    Done {
        result: Result<decode::PsdLayerSet, String>,
        elapsed_ms: u64,
        /// 40px thumbnails already rendered by the worker, in the same
        /// bottom-to-top order as `PsdLayerSet::layers` (C6). Each is only
        /// 6.4 KB, and dropping a discarded job leaves no temp files behind.
        thumbs: Vec<RgbaImage>,
    },
}

/// 删除 `%TEMP%` 下本会话 id 的 `imageedit-gpu-*.bmp`，保留 `keep` 中的
/// 当前批次文件。
///
/// GPU 三纹理每批起手写 3 个全尺寸 BMP（4K ~33MB/个）。文件名里的 sid 是
/// 进程内 `SESSION_SEQ`，每个新进程都从 0 重排 —— 不清理的话历次实例留下
/// 的同名前缀文件无限堆积（实测 1938 个 / 8.9GB）。批次 tag 也不连续
/// （预览帧共用 render_count，GPU 批次 tag 是 3/6/9…），所以按 id 全清
/// 而不是猜 tag。写新文件成功后调用并保留当前 3 个，旧 URL 即将被替换。
fn clean_gpu_temp(id: u32, keep: &[PathBuf]) {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let prefix = format!("imageedit-gpu-{id}-");
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix)
            && name.ends_with(".bmp")
            && !keep.iter().any(|k| {
                k.file_name()
                    .map(|n| n.to_string_lossy() == name)
                    .unwrap_or(false)
            })
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// 会话首帧时清掉**上一次进程**用同一个 sid 残留的旧预览 BMP。
/// 预览环形清理按 `render_count - keep` 删，sid 复用后旧的高编号文件
/// （如 preview-0-42）永远落在当前 count 之前，删不到 → 历史残留堆积。
fn clean_stale_preview_temp(id: u32) {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let prefix = format!("imageedit-preview-{id}-");
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".bmp") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// 合成器输出的预乘 alpha → straight。全不透明时预乘 == 直通，直接把
/// 原缓冲还回去（省掉 `straighten_texture` 的一整份 clone，4K 33MB）；
/// 有半透明像素（GPU static/above 常在透明底合成）才走转换。
fn straighten_owned(img: RgbaImage) -> RgbaImage {
    if render::needs_straighten(&img) {
        render::straighten_texture(&img)
    } else {
        img
    }
}

/// C6: the stage-2 worker owns every full-resolution layer bitmap, so it
/// renders the panel thumbnails there. The UI thread never calls
/// `imageops::thumbnail` on a 12MP layer while the window is being laid out.
fn psd_thumb_images(set: &decode::PsdLayerSet) -> Vec<RgbaImage> {
    set.layers
        .iter()
        .map(|layer| editcore::thumbnail_image(&layer.image, 40))
        .collect()
}

/// 一次异步解码的用途：打开为新文档，还是把结果插进当前画布。
/// 外部拖图进已有画布时走后者（用户不希望当前文档被替换掉）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::bridge) enum DecodeIntent {
    Open,
    InsertAsLayer,
}

/// Message from the background decode worker (see `BridgeRust::decode_job`).
/// `layer_job` is `Some` only for interactive PSD opens; the stage-2 thread is
/// already running when this message is sent, so the first frame never waits
/// for it (C2).
pub(in crate::bridge) struct DecodeMsg {
    pub(in crate::bridge) path: PathBuf,
    pub(in crate::bridge) result: Result<(Decoded, i32), String>,
    pub(in crate::bridge) layer_job: Option<mpsc::Receiver<PsdLayerMsg>>,
    pub(in crate::bridge) intent: DecodeIntent,
}

/// Start the stage-2 PSD layer parse on its own thread. Returns `None` for
/// non-PSD files (or any file that should stay composite-only). Dropping the
/// receiver discards a superseded job's result without touching Qt state.
pub(in crate::bridge) fn spawn_psd_layer_job(
    path: &Path,
    opts: decode::DecodeOptions,
) -> Option<mpsc::Receiver<PsdLayerMsg>> {
    if !is_psd_path(path) {
        return None;
    }
    let (tx, rx) = mpsc::channel::<PsdLayerMsg>();
    let owned = path.to_path_buf();
    std::thread::spawn(move || {
        let t0 = Instant::now();
        // Automation-only hooks. They are inert unless the matching env vars
        // are set, and let probes exercise slow / failed stage-2 paths
        // without shipping a multi-hundred-MB PSD.
        //
        // The delay is injected PER LAYER, i.e. while the UI is already
        // polling, not at thread start: stage-2 is launched by prewarm before
        // the first frame lands, so a start-of-thread sleep would be spent
        // before the editing lock is even raised and would not exercise the
        // lock at all.
        let per_layer_ms = std::env::var("IMAGEEDIT_PSD_STAGE2_DELAY_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let nap = std::time::Duration::from_millis(per_layer_ms);
        let force_fail = std::env::var("IMAGEEDIT_PSD_STAGE2_FAIL").is_ok();
        let profile = std::env::var("IMAGEEDIT_PSD_PROFILE").is_ok();
        let mut read_ms = 0u64;
        let mut decode_ms = 0u64;
        let result = if force_fail {
            Err("模拟分层解析失败（自动化测试钩子）".into())
        } else {
            (|| -> Result<decode::PsdLayerSet, String> {
                let t_read = Instant::now();
                let bytes = std::fs::read(&owned).map_err(|e| e.to_string())?;
                read_ms = t_read.elapsed().as_millis() as u64;
                let t_decode = Instant::now();
                // 进度消息不能一层一条：691 层就是 691 次 QML 属性写 + 整块
                // 图层面板重绘，UI 线程被自己的进度条拖住，反而把后台线程
                // 的墙钟时间拉长（实测 193ms 的解析变成 2010ms）。按总层数
                // 摊成 ~40 条，配合首尾两条，进度条依旧连续。
                let mut step = 1usize;
                let set = decode::decode_psd_layers_with_progress(&bytes, opts, |done, total| {
                    if done == 0 {
                        step = (total / 40).max(1);
                    }
                    if done == 0 || done == total || done % step == 0 {
                        let _ = tx.send(PsdLayerMsg::Progress { done, total });
                    }
                    if !nap.is_zero() {
                        std::thread::sleep(nap);
                    }
                })
                .map_err(|e| e.to_string());
                decode_ms = t_decode.elapsed().as_millis() as u64;
                set
            })()
        };
        let t_thumb = Instant::now();
        let thumbs = match &result {
            Ok(set) => psd_thumb_images(set),
            Err(_) => Vec::new(),
        };
        if profile {
            crate::emit!(
                "{{\"phase\":\"ui\",\"event\":\"psd-stage2-split\",\"read_ms\":{read_ms},\"decode_ms\":{decode_ms},\"thumb_ms\":{}}}",
                t_thumb.elapsed().as_millis()
            );
        }
        let _ = tx.send(PsdLayerMsg::Done {
            result,
            elapsed_ms: t0.elapsed().as_millis().min(u64::MAX as u128) as u64,
            thumbs,
        });
    });
    Some(rx)
}

/// Result of one background encode job. Encoding (which can take 1~2 s for a
/// large layered PSD) never runs on the UI thread (C5); only the atomic
/// rename and the dirty/source update happen there.
pub(in crate::bridge) struct SaveMsg {
    pub(in crate::bridge) bytes: Result<Vec<u8>, String>,
    pub(in crate::bridge) encode_ms: u64,
    pub(in crate::bridge) is_psd: bool,
    /// 这次 PSD 保存是否走了字节级补丁（原结构原样保留）。
    pub(in crate::bridge) patched: bool,
}

/// Everything the UI thread needs to finish a save once the worker is done.
/// `epoch` is the document's `edit_epoch` at snapshot time: if the user kept
/// editing while the encode ran, the completion must NOT clear `dirty`.
pub(in crate::bridge) struct SaveJob {
    pub(in crate::bridge) path: PathBuf,
    pub(in crate::bridge) format: SaveFormat,
    pub(in crate::bridge) epoch: u64,
    pub(in crate::bridge) session_id: u32,
    pub(in crate::bridge) update_source: bool,
    pub(in crate::bridge) rx: mpsc::Receiver<SaveMsg>,
}

/// 字节级补丁保存的上下文：装载时抓的「原文件长什么样」。
///
/// 只存定位信息与快照，不存原文件字节 —— 保存时从磁盘重新读并重新解析，
/// 因此文件被外部改过也不会写出错位数据（记录名对不上就回退）。
#[derive(Clone)]
pub(in crate::bridge) struct PsdPatch {
    pub(in crate::bridge) src: PathBuf,
    /// 与 `doc.layers` 一一对应：该层来自源文件第几条记录。
    pub(in crate::bridge) record_of_layer: Vec<Option<u32>>,
    /// 与 `doc.layers` 一一对应的装载时状态快照。
    pub(in crate::bridge) snapshots: Vec<Option<decode::LayerSnapshot>>,
    pub(in crate::bridge) ids: Vec<u32>,
    /// 源文件每条记录的名字（按记录顺序），用于确认文件没被换过。
    pub(in crate::bridge) record_names: Vec<String>,
    /// 装载时的组签名（名字 / 显隐 / 不透明度 / 混合 / 穿透）。
    /// 组属性一变，分隔记录就不能整条照抄了 —— 保存时会退回整份重编码。
    pub(in crate::bridge) group_sig: Vec<(String, bool, u8, String, bool)>,
}

/// Encode a cloned Document snapshot on a worker thread. `catch_unwind`
/// keeps a malformed layer from taking down the app (panic=unwind is a
/// release hard constraint). Dropping the receiver cancels the job.
///
/// PSD 保存优先走「字节级补丁」：没改动的记录整条照抄，保住样式块 / 调整层 /
/// 文字 / 画布外像素；打不了补丁（结构变了、文件对不上）就自动回退整份编码。
pub(in crate::bridge) fn spawn_save_job(
    doc: &Document,
    format: SaveFormat,
    quality: u8,
    patch: Option<PsdPatch>,
) -> mpsc::Receiver<SaveMsg> {
    let snapshot = doc.clone();
    let (tx, rx) = mpsc::channel::<SaveMsg>();
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut patched = false;
        let bytes: Result<Vec<u8>, String> = match std::panic::catch_unwind(
            std::panic::AssertUnwindSafe(|| {
                if let (Some(p), SaveFormat::Psd) = (patch.as_ref(), format) {
                    if let Some(orig) = std::fs::read(&p.src).ok() {
                        let plan = decode::PatchPlan {
                            record_of_layer: &p.record_of_layer,
                            snapshots: &p.snapshots,
                            ids: &p.ids,
                            record_names: &p.record_names,
                        };
                        match decode::encode_psd_patched(&snapshot, &orig, plan) {
                            Ok(Some(v)) => {
                                patched = true;
                                crate::emit!(
                                    "{{\"phase\":\"ui\",\"event\":\"psd-save-mode\",\"mode\":\"patch\",\
                                     \"bytes\":{}}}",
                                    v.len()
                                );
                                return Ok(v);
                            }
                            Ok(None) => {
                                crate::emit!(
                                    "{{\"phase\":\"ui\",\"event\":\"psd-save-mode\",\"mode\":\"full\"}}"
                                );
                            }
                            Err(e) => {
                                crate::emit!(
                                    "{{\"phase\":\"ui\",\"event\":\"psd-save-mode\",\"mode\":\"full\",\
                                     \"why\":\"{}\"}}",
                                    e
                                );
                            }
                        }
                    }
                }
                encode_document(&snapshot, format, quality)
            }),
        ) {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(e.to_string()),
            Err(_) => Err("编码时发生内部错误，已取消保存（原文件未被修改）".into()),
        };
        let _ = tx.send(SaveMsg {
            bytes,
            encode_ms: t0.elapsed().as_millis().min(u64::MAX as u128) as u64,
            is_psd: matches!(format, SaveFormat::Psd),
            patched,
        });
    });
    rx
}

/// 装配「记录 ↔ 文档层」对应表与装载时快照（字节级补丁保存用）。
///
/// 返回 `None` 的情况一律回退整份重编码：没有记录定位信息、降采样过（画布
/// 尺寸与原文件不一致）、层数与记录数对不上。
fn build_psd_patch(
    doc: &Document,
    record_indices: &[Option<u32>],
    info: Option<decode::psd_patch::PatchInfo>,
    path: &Path,
    downsampled: bool,
) -> Option<PsdPatch> {
    let info = info?;
    if downsampled || doc.layers.len() != record_indices.len() + 1 {
        return None;
    }
    let mut record_of_layer: Vec<Option<u32>> = Vec::with_capacity(doc.layers.len());
    let mut snapshots: Vec<Option<decode::LayerSnapshot>> = Vec::with_capacity(doc.layers.len());
    record_of_layer.push(None); // 0 号位是合成背景占位，文件里没有这条记录
    snapshots.push(None);
    for (i, rec) in record_indices.iter().enumerate() {
        let layer = &doc.layers[i + 1];
        // 落点必须与写回时同一套算法：带变换（旋转/缩放）的层 `img()` 与
        // `plane()` 尺寸不同，拿 `img()` 当快照会把它误判成「改动过」。
        let place = decode::placement(layer, (doc.canvas.width, doc.canvas.height));
        let Some((pl, pt, pr, pb)) = place else {
            // 没有可写像素（整层在画布外）：记录整条照抄，不做映射。
            record_of_layer.push(None);
            snapshots.push(None);
            continue;
        };
        record_of_layer.push(*rec);
        snapshots.push(rec.map(|_| decode::LayerSnapshot {
            name: layer.name.clone(),
            offset: (pl, pt),
            size: ((pr - pl).max(0) as u32, (pb - pt).max(0) as u32),
            opacity: (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
            // 存「自身显隐」，与写回时的语义一致（组折叠不算改动）。
            visible: doc.layer_display_visible(i + 1),
            clipping: layer.clipping,
            blend: layer.blend,
            has_mask: layer.mask.is_some(),
            hash: decode::image_hash(layer.img()),
        }));
    }
    if std::env::var_os("IMAGEEDIT_PSD_PATCH_TRACE").is_some() {
        for i in 0..doc.layers.len().min(8) {
            crate::emit!(
                "{{\"phase\":\"decode\",\"event\":\"patch-map\",\"i\":{i},\"rec\":{:?},\"name\":\"{}\"}}",
                record_of_layer[i],
                doc.layers[i].name.replace('"', "'")
            );
        }
    }
    let group_sig = doc
        .groups
        .iter()
        .map(|g| {
            (
                g.name.clone(),
                g.visible,
                (g.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
                format!("{:?}", g.blend),
                g.pass_through,
            )
        })
        .collect();
    Some(PsdPatch {
        src: std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
        record_of_layer,
        snapshots,
        ids: doc.layers.iter().map(|l| l.id).collect(),
        record_names: info.records.iter().map(|r| r.name.clone()).collect(),
        group_sig,
    })
}

impl PsdPatch {
    /// 这份文档现在还能不能打补丁（层结构、顺序、组属性都没变）。
    ///
    /// UI 用它决定「覆盖会丢结构」的确认框还弹不弹 —— 只能整份重编码时
    /// （增删层、改组）才需要提醒。实际保存时还会再校验一次文件，任何一项
    /// 对不上就静默回退，不会写出错位数据。
    pub(in crate::bridge) fn matches(&self, doc: &Document) -> bool {
        if self.ids.len() != doc.layers.len() {
            return false;
        }
        if self
            .ids
            .iter()
            .zip(doc.layers.iter())
            .any(|(want, layer)| *want != layer.id)
        {
            return false;
        }
        if self.group_sig.len() != doc.groups.len() {
            return false;
        }
        doc.groups
            .iter()
            .zip(self.group_sig.iter())
            .all(|(g, sig)| {
                sig.0 == g.name
                    && sig.1 == g.visible
                    && sig.2 == (g.opacity.clamp(0.0, 1.0) * 255.0).round() as u8
                    && sig.3 == format!("{:?}", g.blend)
                    && sig.4 == g.pass_through
            })
    }
}

/// Longest-edge cap applied when the user enables downsampling-first open.
pub(in crate::bridge) const DOWNSAMPLE_EDGE: u32 = 8192;

/// P0-2b1 统一变换会话：三种手势互斥，一个字段管住全部 live 预览态。
///
/// 本阶段是**行为等价的结构收口**：变体里仍携带旧预览链路需要的数据，
/// `composite_for_preview` 仍复用三个 `composite_live_*`。P0-2b2 接上
/// `LayerTransform` params 与 GPU 快路径后，这些临时数据会整体删除，
/// 落定也统一成一条 `SetLayerTransform`。
pub(in crate::bridge) enum TransformSession {
    /// 拖动图层内容：文档 offset 实时改（不记历史），松手补一条历史。
    ///
    /// ★`start_center` 是起手时 `Layer::transform.center`（没有参数层时为
    /// `None`）。拖动期间 offset 每帧都变，参数层如果不同步，渲染仍然按
    /// 旧的 center 取样 —— 框（来自 offset）跟着鼠标走、内容钉在原地。
    /// 用户报的「第二次拖图层框和内容分家、调一下大小又好了」就是这个：
    /// 第一次拖动把图层变成参数层（center 已提交），第二次只改 offset。
    Move {
        index: usize,
        start: (i32, i32),
        start_center: Option<(f64, f64)>,
        last: (i32, i32),
    },
    /// 八向手柄缩放：文档像素不动，合成器拉伸 snapshot。
    Scale(LiveScaleState),
    /// 旋柄 / 角度对话框：文档像素不动，合成器按预览尺寸临时转。
    Rotate {
        live: RotateLive,
        frame: Option<LiveRotate>,
        cap: Option<u32>,
    },
    /// 多选批量变换（≥2 层）：移动 / 缩放 / 旋转都作用在**整组**上。
    Batch(BatchState),
}

impl TransformSession {
    pub(in crate::bridge) fn kind(&self) -> &'static str {
        match self {
            Self::Move { .. } => "move",
            Self::Scale(_) => "scale",
            Self::Rotate { .. } => "rotate",
            Self::Batch(_) => "batch",
        }
    }

    pub(in crate::bridge) fn index(&self) -> usize {
        match self {
            Self::Move { index, .. } => *index,
            Self::Scale(ls) => ls.index,
            Self::Rotate { live, .. } => live.index,
            Self::Batch(b) => b.items.first().map(|it| it.index).unwrap_or(0),
        }
    }

    pub(in crate::bridge) fn cap(&self) -> Option<u32> {
        match self {
            Self::Rotate { cap, .. } => *cap,
            _ => None,
        }
    }

    /// 该会话是否需要走「special 合成分支」（不能用上一帧的 BMP 复用）。
    ///
    /// 批量会话的实时量直接写进文档（参数 + 烘焙像素），普通合成路径就是
    /// 正确画面，不需要合成器的 live 分支。
    pub(in crate::bridge) fn special(&self) -> bool {
        match self {
            Self::Scale(_) => true,
            Self::Rotate { frame, .. } => frame.is_some(),
            Self::Move { .. } | Self::Batch(_) => false,
        }
    }

    /// 兼容旧的 `live-stale` 四元组日志：(rotate_live, live_rotate, live_scale, cap)。
    pub(in crate::bridge) fn stale_flags(&self) -> (bool, bool, bool, bool) {
        match self {
            Self::Move { .. } => (false, false, false, false),
            Self::Scale(_) => (false, false, true, false),
            Self::Rotate { frame, cap, .. } => (true, frame.is_some(), false, cap.is_some()),
            Self::Batch(b) => (false, false, false, b.live),
        }
    }
}

/// 批量手势的种类（与 `transform_begin` 的 gesture 同值）。
pub(in crate::bridge) const BATCH_MOVE: i32 = 0;
pub(in crate::bridge) const BATCH_SCALE: i32 = 1;
pub(in crate::bridge) const BATCH_ROTATE: i32 = 2;

/// 多选批量变换会话（≥2 层）：一次手势 = 一条 `Batch` 历史。
///
/// 起手快照每层原始参数与并集包围盒；拖动期间**实时写文档**（移动写
/// offset + center，缩放 / 旋转写参数层并烘一版像素 —— 渲染器只认烘焙
/// 位图），一律不记历史。落定先 `rollback_batch` 回到起手状态、再用
/// `Document::translate_layers` / `set_layer_transforms` 提交一条 Batch：
/// 撤销一次整组复位，手势中断也不会把文档留在半截。
pub(in crate::bridge) struct BatchState {
    pub(in crate::bridge) kind: i32,
    /// 起手并集包围盒（图像坐标）。
    pub(in crate::bridge) box_: (f64, f64, f64, f64),
    /// 旋转中心 / 缩放锚点 = 并集框中心（图像坐标）。
    pub(in crate::bridge) pivot: (f64, f64),
    pub(in crate::bridge) items: Vec<BatchItem>,
    /// rotate：当前增量角（度）；move：最近一次位移（供 GPU 纹理跟随）。
    pub(in crate::bridge) angle: f64,
    pub(in crate::bridge) delta: (i32, i32),
    /// 实时帧是否已经写进文档（回滚判据）。
    pub(in crate::bridge) live: bool,
}

/// 批量手势里的单个图层快照。
pub(in crate::bridge) struct BatchItem {
    pub(in crate::bridge) index: usize,
    pub(in crate::bridge) is_mark: bool,
    /// 起手参数层（无参数层时由 `from_offset` 合成，`orig` 恒有值）。
    pub(in crate::bridge) orig: Option<LayerTransform>,
    /// 起手是否本来就有参数层；false 时回滚 / 落定后要清成 None。
    pub(in crate::bridge) had_xform: bool,
    /// 起手外接框（图像坐标）。
    pub(in crate::bridge) bounds: (f64, f64, f64, f64),
    /// 实时帧最近一次算出的目标参数（缩放 / 旋转落定直接用它提交）。
    pub(in crate::bridge) last: Option<LayerTransform>,
}

impl BatchState {
    pub(in crate::bridge) fn indices(&self) -> Vec<usize> {
        self.items.iter().map(|it| it.index).collect()
    }
}

/// 把批量会话的实时写入回滚到起手状态（不记历史）。
pub(in crate::bridge) fn rollback_batch(doc: &mut Document, b: &BatchState) {
    if !b.live {
        return;
    }
    for it in &b.items {
        let Some(layer) = doc.layers.get_mut(it.index) else {
            continue;
        };
        if it.is_mark {
            layer.set_offset((it.bounds.0.round() as i32, it.bounds.1.round() as i32));
            continue;
        }
        let Some(orig) = it.orig.as_ref() else {
            continue;
        };
        // 从起手参数重算像素：确定性、不需要在会话里存整张位图。
        let (image, offset) = orig.render_compatible();
        layer.set_transform_pixels(image, offset, orig.clone());
        if !it.had_xform {
            layer.ensure_baked();
        }
    }
}

/// 批量移动的实时帧：整组按 `(dx, dy)` 平移（起点取起手快照，不累积）。
pub(in crate::bridge) fn apply_batch_move(
    doc: &mut Document,
    b: &mut BatchState,
    dx: i32,
    dy: i32,
) {
    for it in &b.items {
        let Some(layer) = doc.layers.get_mut(it.index) else {
            continue;
        };
        let (bx, by, bw, bh) = it.bounds;
        let (nx, ny) = (bx.round() as i32 + dx, by.round() as i32 + dy);
        layer.set_offset((nx, ny));
        if let Some(t) = layer.xform_mut() {
            // 参数层的 center 跟着走（渲染真值是 center，不同步就「框走内容不动」）。
            t.center = (bx + bw / 2.0 + dx as f64, by + bh / 2.0 + dy as f64);
        }
    }
    b.delta = (dx, dy);
    b.live = true;
}

/// 批量缩放的实时帧：把起手并集框映射到 `target`，逐层按同一映射解算。
///
/// 每层用 `set_bounds_rect(映射后的外接框, 0)` 反解 scale（0 = 整体摆到
/// 目标框，不做单边锚定）。非 90° 整数倍的旋转层在该函数内部退化为等比
/// 缩放 —— 与单层手柄的行为一致，不会把图压扁。
pub(in crate::bridge) fn apply_batch_scale(
    doc: &mut Document,
    b: &mut BatchState,
    target: (f64, f64, f64, f64),
) {
    let (x0, y0, w0, h0) = b.box_;
    if w0 <= 1e-6 || h0 <= 1e-6 {
        return;
    }
    let (tx, ty, tw, th) = target;
    if tw <= 1e-6 || th <= 1e-6 {
        return;
    }
    let sx = tw / w0;
    let sy = th / h0;
    for it in &mut b.items {
        let Some(orig) = it.orig.as_ref() else {
            continue;
        };
        let (bx, by, bw, bh) = it.bounds;
        let rect = editcore::RectF::new(
            tx + (bx - x0) * sx,
            ty + (by - y0) * sy,
            (bw * sx).max(1.0),
            (bh * sy).max(1.0),
        );
        let mut t = orig.clone();
        if !t.set_bounds_rect(rect, 0) {
            continue;
        }
        let (image, offset) = t.render_compatible();
        if let Some(layer) = doc.layers.get_mut(it.index) {
            layer.set_transform_pixels(image, offset, t.clone());
            it.last = Some(t);
        }
    }
    b.live = true;
}

/// 批量旋转的实时帧：每层角度加 `degrees`，中心绕并集框中心旋转。
pub(in crate::bridge) fn apply_batch_rotate(doc: &mut Document, b: &mut BatchState, degrees: f64) {
    let (px, py) = b.pivot;
    let r = degrees.to_radians();
    let (s, c) = (r.sin(), r.cos());
    for it in &mut b.items {
        let Some(orig) = it.orig.as_ref() else {
            continue;
        };
        let mut t = orig.clone();
        t.rotation += degrees;
        let dx = orig.center.0 - px;
        let dy = orig.center.1 - py;
        t.center = (px + dx * c - dy * s, py + dx * s + dy * c);
        let (image, offset) = t.render_compatible();
        if let Some(layer) = doc.layers.get_mut(it.index) {
            layer.set_transform_pixels(image, offset, t.clone());
            it.last = Some(t);
        }
    }
    b.angle = degrees;
    b.live = true;
}

/// 批量落定：先回滚实时帧，再用**一条** Batch 提交（一次撤销整组复位）。
pub(in crate::bridge) fn commit_batch(doc: &mut Document, b: &BatchState) -> Result<bool, String> {
    if !b.live {
        return Ok(false);
    }
    rollback_batch(doc, b);
    match b.kind {
        BATCH_MOVE => {
            let (dx, dy) = b.delta;
            doc.translate_layers(&b.indices(), dx, dy)
                .map(|()| true)
                .map_err(|e| e.to_string())
        }
        _ => {
            let items: Vec<(usize, Option<LayerTransform>)> = b
                .items
                .iter()
                .filter_map(|it| it.last.clone().map(|t| (it.index, Some(t))))
                .collect();
            if items.is_empty() {
                return Ok(false);
            }
            doc.set_layer_transforms(&items)
                .map(|()| true)
                .map_err(|e| e.to_string())
        }
    }
}

/// Session-side state for a live layer resize gesture.
pub(in crate::bridge) struct LiveScaleState {
    pub(in crate::bridge) index: usize,
    pub(in crate::bridge) snapshot: RgbaImage,
    pub(in crate::bridge) to: Size,
    pub(in crate::bridge) offset: (i32, i32),
    /// 手柄被拖过对边：预览也要镜像（负宽高的可视化）。
    pub(in crate::bridge) flip: (bool, bool),
    /// P1-A：Ctrl+拖边 = 斜切（source 空间剪切量），非斜切手势恒为 0。
    pub(in crate::bridge) skew: (f64, f64),
    /// 斜切的对侧锚定补偿（W/N 缘剪切绕中心会把对侧带走，平移抵消）。
    pub(in crate::bridge) center_delta: (f64, f64),
}

/// 修复画笔 / 污点修复的进行中手势。
pub(in crate::bridge) struct BrushLive {
    /// true = 从 Alt 取样点复制（修复画笔），false = 周边插值（污点修复）。
    pub(in crate::bridge) clone_from_source: bool,
    pub(in crate::bridge) target: AdjustTarget,
    /// 目标位图左上角的画布坐标（位图 = 画布 - origin）。
    pub(in crate::bridge) origin: (i32, i32),
    /// 手势开始时的整张目标位图：每次预览都从它重算，避免反复涂抹叠加。
    pub(in crate::bridge) from: RgbaImage,
    pub(in crate::bridge) points: Vec<(f32, f32)>,
    pub(in crate::bridge) source: Option<(f32, f32)>,
    pub(in crate::bridge) brush: editcore::BrushSpec,
    pub(in crate::bridge) strength: f32,
    /// 已经写进文档的区域（下一次更新前先按 `from` 还原）。
    pub(in crate::bridge) dirty: Option<Rect>,
}

/// 渐变的进行中手势。
pub(in crate::bridge) struct GradientLive {
    pub(in crate::bridge) target: AdjustTarget,
    pub(in crate::bridge) origin: (i32, i32),
    pub(in crate::bridge) from: RgbaImage,
    pub(in crate::bridge) start: (f32, f32),
    pub(in crate::bridge) end: (f32, f32),
    pub(in crate::bridge) radial: bool,
    pub(in crate::bridge) reverse: bool,
    pub(in crate::bridge) opacity: f32,
    pub(in crate::bridge) c0: [u8; 4],
    pub(in crate::bridge) c1: [u8; 4],
    pub(in crate::bridge) dirty: Option<Rect>,
}

/// 修补工具「拖到取样点」的进行中手势。
pub(in crate::bridge) struct PatchLive {
    pub(in crate::bridge) target: AdjustTarget,
    pub(in crate::bridge) origin: (i32, i32),
    pub(in crate::bridge) from: RgbaImage,
    pub(in crate::bridge) offset: (i32, i32),
    pub(in crate::bridge) feather: u32,
    pub(in crate::bridge) dirty: Option<Rect>,
}

/// 图层旋转的进行中手势。每次预览都从 `before` 重算，松手才写历史。
pub(in crate::bridge) struct RotateLive {
    pub(in crate::bridge) index: usize,
    /// 本次会话的起点位图。跨多次拖拽时会话会复用「未被重采样过的原图」，
    /// 所以这里不一定是图层当前的样子。
    pub(in crate::bridge) before: std::rc::Rc<Layer>,
    /// 会话编号（见 `LiveRotate::token`）。
    pub(in crate::bridge) token: u64,
    /// 本次**拖拽**开始时图层的样子（取消时还原到它，而不是还原到 `before`）。
    pub(in crate::bridge) start: std::rc::Rc<Layer>,
    /// ★本次拖拽开始时图层的**精确几何中心**（连续坐标，可以为小数）。
    ///
    /// 不能再用 `offset + image.size/2` 现场推：位图摆放是
    /// `round(center - w/2)`，反推回来已经被量化到 0.5px 栅格；而旋转会改
    /// 变外接框的宽高（奇/偶交替），量化误差的方向跟着翻转，于是每转一轮
    /// 中心就漂 0.5px，转两三次就肉眼可见地偏移 1px（用户 11-08 报的 bug）。
    /// `LayerTransform::center` 才是真值，这里在起手时抓一次，拖动帧与落定
    /// 都用它，反复旋转多少次都不会漂。
    pub(in crate::bridge) start_center: (f64, f64),
    /// 会话开始前已经转过的角度（`before` 就是那个状态）。
    pub(in crate::bridge) base_degrees: f32,
    /// 最后一次 update 传进来的增量角（`rotate_layer_state` 报告用）。
    pub(in crate::bridge) last_delta: f32,
    pub(in crate::bridge) expand: bool,
    /// 是否允许把原图留给下一次拖拽复用（画布手柄 = true，角度对话框 =
    /// false：对话框每次都是一个独立的一次性操作）。
    pub(in crate::bridge) keep: bool,
}

/// 旋转拖动期间喂给合成器的临时状态（文档像素不动，松手才落地）。
pub(in crate::bridge) struct LiveRotate {
    pub(in crate::bridge) index: usize,
    pub(in crate::bridge) snapshot: std::rc::Rc<Layer>,
    /// ★落定后图层内容的**中心**（画布坐标，允许 .5）。
    ///
    /// 拖动帧必须摆在这个点上，否则松手会跳：
    /// * 落定的摆放是 `round(center - AABB/2)`，内容中心 = `摆放 + AABB/2`；
    ///   外接框宽高为**奇数**时它就落在 `.5` 上（偶数时正好是 center）。
    /// * 预览若死守「源图中心」（`round(center - 源图宽/2) + 源图宽/2`），两次
    ///   旋转之后源图宽与 AABB 的奇偶不同，两边就差 0.5~1px —— 用户报的
    ///   「旋转中的画面和放手的画面不一致」正是这个。
    ///
    /// 存中心而不是 offset：offset 是整数，表达不了这半个像素。
    pub(in crate::bridge) center: (f64, f64),
    pub(in crate::bridge) degrees: f32,
    pub(in crate::bridge) expand: bool,
    /// 会话编号：合成器用它判定「缩到预览尺寸的那张快照」还能不能复用。
    /// 必须每次 begin 换一个新值，否则下一次拖拽会拿上一次的旧快照出图。
    pub(in crate::bridge) token: u64,
}

/// 连续旋转会话的「锚」：原图 + 已累计角度 + 提交当时那一版的图层内容。
///
/// 手柄拖完一次就会提交一条 `RotateLayer`，图层里的像素已经被重采样过一
/// 遍；如果下一次拖拽还从这份像素出发，来回拖几下画面就糊了。所以提交时
/// 顺手把「没被插值过的原图」留下来，下一次 begin 直接拿它出发（角度累加），
/// 一次会话来多少次单次拖拽都只插值一次。
pub(in crate::bridge) struct RotateOrigin {
    pub(in crate::bridge) index: usize,
    /// `Rc` 是为了每次起手都不必再复制一份十几 MB 的位图。
    pub(in crate::bridge) layer: std::rc::Rc<Layer>,
    pub(in crate::bridge) degrees: f32,
    /// 提交后那一版图层内容。锚点是否还能用，看的是**这个图层自己有没有被
    /// 改过**，而不是文档历史条数——以前用 history_len，结果在别的图层上
    /// 画一笔、或者随手撤销一下，锚点就废了：base 归零，框退回轴对齐的扩边
    /// 矩形，看着就像"放手角度复位"。
    pub(in crate::bridge) committed: std::rc::Rc<Layer>,
}

pub(in crate::bridge) struct Rendered {
    pub(in crate::bridge) url: String,
    pub(in crate::bridge) display: Size,
    pub(in crate::bridge) preview: Size,
    /// JSON of the preview histogram (only while the adjust panel is open).
    pub(in crate::bridge) histogram: Option<String>,
}

/// What the preview file on disk currently shows, for the zoom-only skip in
/// [`Session::render`]. `special` marks frames produced under a transient
/// visual state (live color adjust, hidden editing mark, live layer resize):
/// reusing their file would freeze or corrupt the next normal frame, so a
/// special render only becomes reusable after a fresh normal one replaced it.
pub(in crate::bridge) struct CachedRender {
    pub(in crate::bridge) target: Size,
    pub(in crate::bridge) epoch: u64,
    pub(in crate::bridge) url: String,
    pub(in crate::bridge) special: bool,
}

/// GPU 三明治纹理的烘焙缓存。三张纹理只依赖 (edit_epoch, 活动层 index,
/// target 尺寸)：拖动期间文档不变，同一层反复起手时内容逐像素一致，无需
/// 每次重烘。★这是 150%+ 下起手延迟的主因修复 —— 物理像素烘一次 static
/// 底层就要 ~280ms（1926×1109 → 2889×1664 的上采样），缓存命中后降到 0。
/// 任何编辑（edit_epoch 变）、换层、改缩放（target 变）都会 miss → 重烘。
pub(in crate::bridge) struct GpuBakeCache {
    pub(in crate::bridge) epoch: u64,
    pub(in crate::bridge) index: usize,
    pub(in crate::bridge) target: Size,
    pub(in crate::bridge) static_url: String,
    pub(in crate::bridge) active_url: String,
    pub(in crate::bridge) above_url: String,
}

/// 「原生预览校准」：分层编辑态下，文档尚未被改动时直接显示 PSD 自带的那张
/// 合并图（Photoshop 保存时的成品，逐像素一致），而不是按 617 层重建的结果。
///
/// 为什么不逐特性去追平：矢量蒙版、文字排版、样式内部混合这些东西无法在
/// 烘焙方案里精确复刻，继续堆特性只能把 MAE 往 0 逼近而永远到不了 0。
/// 合并图本来就在文件里，直接拿它当显示基准就是精确解，而且只有 1 层，
/// 预览合成比重建 617 层还快。
///
/// 一旦用户开始编辑（任何 bump `edit_epoch` 的操作、任何手势、任何实时
/// 面板），校准**永久停用**，画面切回按层重建的结果 —— 此时用户已经主动
/// 改变了画面，「与 PS 一致」不再是目标，可编辑性才是。sticky 语义避免
/// 撤销时画面在「原图」和「重建图」之间来回跳。切回保真再进分层会重新
/// 装配一次校准。
pub(in crate::bridge) struct Calibration {
    /// 保真态的 Document（layers[0] 就是合并图）。用它走同一个
    /// PreviewComposer，保证缩放路径与保真显示完全相同。
    pub(in crate::bridge) reference: Document,
    /// 独立合成器：主 composer 的缓存键是 `doc.edit_epoch`，两份 Document
    /// 的 epoch 都是 0，共用会串缓存。
    pub(in crate::bridge) composer: render::PreviewComposer,
    /// 装配时主文档的 epoch（正常为 0）。编辑会让它失配。
    pub(in crate::bridge) epoch: u64,
    /// 用户在「视图」菜单里手动关掉校准。
    pub(in crate::bridge) enabled: bool,
    /// 本次分层会话内校准是否仍然生效（sticky，失效后不再自动恢复）。
    pub(in crate::bridge) active: bool,
    /// 诊断：是否已经为第一帧打印过事件 / MAE。
    pub(in crate::bridge) reported: bool,
    pub(in crate::bridge) mae_reported: bool,
}

pub(in crate::bridge) enum Refresh {
    Ok {
        url: String,
        canvas: Size,
        display: Size,
        preview: Size,
        zoom_percent: i32,
        fit: bool,
        can_undo: bool,
        can_redo: bool,
        save_url: String,
        layer_count: i32,
        layers_json: String,
        groups_json: String,
        marks_json: String,
        dirty: bool,
        adjust_open: bool,
        adjust_target_name: String,
        adjust_values: String,
        adjust_histogram: String,
        /// 这一帧是「拖动中的降质实时预览」（见 `live_cap`）：状态栏不该
        /// 因此报「预览降质」。
        live: bool,
    },
    Err(String),
}

impl Session {
    /// Build a session from already-decoded pixels (the decode itself runs
    /// either inline for automation or on the worker thread for the UI).
    pub(in crate::bridge) fn from_decoded(
        path: &Path,
        decoded: Decoded,
        viewport: Size,
        save_quality: u8,
        dpr: f64,
    ) -> (Self, i32) {
        Self::from_decoded_with_layers(path, decoded, viewport, save_quality, dpr, None)
    }

    /// Same as `from_decoded`, but installs the real PSD layer stack when the
    /// stage-2 parse is already available (synchronous/automation path).
    pub(in crate::bridge) fn from_decoded_with_layers(
        path: &Path,
        decoded: Decoded,
        viewport: Size,
        save_quality: u8,
        dpr: f64,
        layers: Option<decode::PsdLayerSet>,
    ) -> (Self, i32) {
        let t0 = Instant::now();
        let layered = matches!(&layers, Some(set) if !set.layers.is_empty());
        let lossy =
            matches!(&layers, Some(set) if !set.layers.is_empty() && !set.degraded.is_empty());
        let (doc, note, patch) = match layers {
            Some(set) if !set.layers.is_empty() => {
                let group_count = set.groups.len();
                let mut text = format!("PSD 分层已就绪：{} 个可编辑图层", set.layer_count());
                if group_count > 0 {
                    text.push_str(&format!("、{group_count} 个图层组"));
                }
                if set.masked > 0 || set.clipped > 0 {
                    text.push_str(&format!(
                        "、{} 个图层蒙版、{} 个剪贴蒙版",
                        set.masked, set.clipped
                    ));
                }
                if !set.degraded.is_empty() {
                    text.push_str(&format!(
                        "（已降级 {} 项：{}）",
                        set.degraded.len(),
                        set.degraded.join("、")
                    ));
                }
                let group_seeds = set.group_seeds();
                let icc_profile = set.icc_profile.clone();
                // 补丁保存要「记录 ↔ 文档层」的对应关系，`into_seeds()` 会把
                // set 消费掉，先取下来。
                let record_indices: Vec<Option<u32>> =
                    set.layers.iter().map(|l| l.record_index).collect();
                let patch_info = set.patch.clone();
                let mut doc = Document::from_psd_layers_with_groups(
                    set.canvas,
                    set.into_seeds(),
                    group_seeds,
                );
                // 显示时转：图层保持文档空间，合成出口统一转 sRGB。
                doc.set_icc_profile(icc_profile.as_deref());
                let patch = build_psd_patch(
                    &doc,
                    &record_indices,
                    patch_info,
                    path,
                    decoded.downsampled_from.is_some(),
                );
                (doc, Some(text), patch)
            }
            _ => (
                Document::from_image(decoded.image),
                decoded.note.clone(),
                None,
            ),
        };
        let dpr = if dpr.is_finite() && dpr > 0.0 {
            dpr
        } else {
            1.0
        };
        let zoom = fit_zoom(doc.canvas, viewport, dpr);
        let ms = t0.elapsed().as_millis().min(i32::MAX as u128) as i32;
        // A relative CLI path ("photo.jpg") must not leak into the session: the
        // status-bar path, the "save a copy" target and the "open the same file
        // in a new window" flow all need an absolute one. `absolute` keeps the
        // normal form (no \\?\ prefix, unlike canonicalize).
        let source = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let session_id = SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
        // ★sid 每个进程都从 0 重排：上次的临时 BMP 文件名前缀与本进程一样，
        //   环形清理按 render_count 差删不到它们（旧编号 > 当前 count）。
        //   会话创建时一次性清掉同 sid 的历史残留，避免无限堆积。
        clean_gpu_temp(session_id, &[]);
        clean_stale_preview_temp(session_id);
        (
            Self {
                id: session_id,
                doc,
                source: Some(source),
                zoom,
                fit: true,
                render_count: 0,
                dirty: false,
                save_quality,
                preview_hidden_mark: -1,
                transform: None,
                sel_flip_sign: (false, false),
                composer: render::PreviewComposer::new(),
                last_display: Size::new(0, 0),
                last_render: None,
                gpu_bake_cache: None,
                adjust: None,
                downsampled_from: decoded.downsampled_from,
                psd_layered: layered,
                psd_lossy: lossy,
                psd_patch: patch,
                note,
                calibration: None,
                dpr,
                quick_mask: false,
                sel_rev: 0,
                brush_live: None,
                gradient_live: None,
                patch_live: None,
                patch_region: None,
                heal_source: None,
                rotate_origin: None,
                rotate_token: 0,
                snap_statics: Vec::new(),
                snap: editcore::snap::SnapResult::default(),
                mods: 0,
                disp_scale: 1.0,
                gesture: -1,
                gesture_start: (0.0, 0.0),
                gesture_rect: (0.0, 0.0, 0.0, 0.0),
                fit_content: None,
                gesture_index: -1,
                fit_occ: editcore::alpha_fit::Occupancy::default(),
                full_composites: 0,
                gpu_live: false,
                gpu_static_url: String::new(),
                gpu_active_url: String::new(),
                gpu_above_url: String::new(),
                gpu_full: false,
                gpu_batch: false,
                gpu_start_offset: (0, 0),
                gpu_index: 0,
                gpu_rect: (0.0, 0.0, 0.0, 0.0, 1.0),
                gpu_dpr: 1.0,
                nudge_active: false,
                // 0 = 首次 refresh 会扫一遍样式组、把加载烘焙记为基线指纹
                //（首见只记指纹不重烘焙，见 decode::rebake_group_styles）。
                fx_sig: 0,
                fx_hashes: HashMap::new(),
            },
            ms,
        )
    }

    /// Synchronous open (automation only: --selftest / --script / probes run
    /// script ops immediately after the load, so the document must exist).
    pub(in crate::bridge) fn open(
        path: &Path,
        viewport: Size,
        save_quality: u8,
        opts: DecodeOptions,
        dpr: f64,
    ) -> Result<(Self, i32), String> {
        let t0 = Instant::now();
        let decoded = decode_path(path, opts).map_err(|e| e.to_string())?;
        let decode_ms = t0.elapsed().as_millis().min(i32::MAX as u128) as i32;
        // Automation (--script / --selftest / probes) must see the FINAL
        // layered document inline. It never goes through the editing lock.
        // IMAGEEDIT_PSD_SYNC_COMPOSITE is a probe-only hook that keeps the
        // composite placeholder, so the write-back guard can be exercised
        // without an asynchronous stage-2 run.
        let force_composite = std::env::var("IMAGEEDIT_PSD_SYNC_COMPOSITE").is_ok();
        let layers = if is_psd_path(path) && decoded.downsampled_from.is_none() && !force_composite
        {
            let t_layers = Instant::now();
            let set = std::fs::read(path)
                .ok()
                .and_then(|bytes| decode::decode_psd_layers(&bytes, opts).ok())
                .filter(|set| !set.layers.is_empty());
            if std::env::var_os("IMAGEEDIT_PSD_PROFILE").is_some() {
                crate::emit!(
                    "{{\"phase\":\"ui\",\"event\":\"psd-sync-layers-ms\",\"value\":{}}}",
                    t_layers.elapsed().as_millis()
                );
            }
            set
        } else {
            None
        };
        let (session, _) =
            Self::from_decoded_with_layers(path, decoded, viewport, save_quality, dpr, layers);
        Ok((session, decode_ms))
    }

    /// 装配分层栈之后，把保真态的那份 Document 挂成显示基准。
    /// 只有「主文档仍是原始状态」时才允许激活 —— 已经编辑过的图层栈不能
    /// 被静默盖回原图。
    pub(in crate::bridge) fn install_calibration(&mut self, reference: Document) {
        if !self.psd_layered || reference.canvas != self.doc.canvas {
            self.calibration = None;
            return;
        }
        let pristine = !self.dirty && (self.doc.edit_epoch == 0 || !self.doc.can_undo());
        let epoch = self.doc.edit_epoch;
        self.calibration = Some(Calibration {
            reference,
            composer: render::PreviewComposer::new(),
            epoch,
            enabled: true,
            active: pristine,
            reported: false,
            mae_reported: false,
        });
        // 装配前后的预览帧完全不同，必须强制重画一次。
        self.last_render = None;
        self.composer = render::PreviewComposer::new();
        crate::emit!(
            "{{\"phase\":\"ui\",\"event\":\"calibration-install\",\"active\":{},\"epoch\":{}}}",
            pristine,
            epoch
        );
    }

    pub(in crate::bridge) fn clear_calibration(&mut self) {
        if self.calibration.take().is_some() {
            self.last_render = None;
        }
    }

    pub(in crate::bridge) fn calibration_active(&self) -> bool {
        self.calibration
            .as_ref()
            .is_some_and(|c| c.active && c.enabled)
    }

    /// 「视图 → PS 原合成校准」的开关。关闭是立即生效的；重新打开时只有
    /// 文档仍处于原始状态才会恢复，不会把已经改过的画面盖回原图。
    pub(in crate::bridge) fn set_calibration_enabled(&mut self, on: bool) {
        let Some(cal) = self.calibration.as_mut() else {
            return;
        };
        cal.enabled = on;
        cal.active = on && cal.epoch == self.doc.edit_epoch && !self.dirty;
        self.last_render = None;
    }

    pub(in crate::bridge) fn refit(&mut self, viewport: Size) {
        self.zoom = fit_zoom(self.doc.canvas, viewport, self.dpr);
        self.fit = true;
    }

    pub(in crate::bridge) fn refit_if_needed(&mut self, viewport: Size) {
        if self.fit {
            self.refit(viewport);
        }
    }

    pub(in crate::bridge) fn zoom_by(&mut self, factor: f64) {
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.fit = false;
    }

    /// Rebuild the preview bitmap. `zoom_only` marks a refresh triggered by a
    /// pure zoom change (wheel / slider / presets): when that zoom lands in
    /// the >100% regime the preview target is pinned to the canvas resolution,
    /// so if the previous frame already used that target and the document has
    /// not changed, the existing BMP is still exactly right — reuse its URL
    /// and let the QML Image stretch (sub-millisecond instead of seconds).
    /// Non-zoom refreshes (mark drags, layer ops, live gestures) never skip:
    /// some of them mutate the document without bumping `edit_epoch`.
    pub(in crate::bridge) fn render(
        &mut self,
        zoom_only: bool,
        dpr: f64,
    ) -> Result<Rendered, String> {
        let prof_t0 = Instant::now();
        let canvas = self.doc.canvas;
        let display = display_size(canvas, self.zoom, dpr);
        let target = preview_target(display, canvas, dpr);
        // 拖动中的实时预览可以先用小图顶上：QML 会把它拉到 display 尺寸，
        // 松手那一帧再按原分辨率重画。合成/编码/写盘的开销都随像素数线性
        // 下降，这是让旋转跟手最划算的一刀。
        let target = match self.transform.as_ref().and_then(|t| t.cap()) {
            Some(cap) => capped(target, cap),
            None => target,
        };
        if target.pixels() == 0 {
            return Err("empty canvas".into());
        }
        self.last_display = display;
        let special = self.adjust.is_some()
            || self.preview_hidden_mark >= 0
            || self.transform.as_ref().is_some_and(|t| t.special());
        // ★ 原生预览校准的失效判定必须放在 GPU 快路径的早退**之前**：
        // 拖动期间 render() 会直接返回上一帧 URL，如果失效发生在后面，
        // 旧的合并图会永久盖住画面（和历史上 gpuLive 盖旧纹理是同一类坑）。
        if self
            .calibration
            .as_ref()
            .is_some_and(|c| c.active && c.enabled)
        {
            let clean = self
                .calibration
                .as_ref()
                .is_some_and(|c| c.epoch == self.doc.edit_epoch)
                && !self.dirty
                && !special
                && self.transform.is_none()
                && !self.gpu_live
                && self.gesture < 0
                && !self.quick_mask
                && self.brush_live.is_none()
                && self.gradient_live.is_none()
                && self.patch_live.is_none();
            if !clean {
                self.calibration.as_mut().expect("checked").active = false;
                self.last_render = None;
                self.composer = render::PreviewComposer::new();
                crate::emit!("{{\"phase\":\"ui\",\"event\":\"calibration-off\"}}");
            }
        }
        let calibrated = self.calibration_active();
        // ★Tier 1：GPU 快路径期间主预览不产生新帧。三层里只有活动层在动，
        // QML 直接改它的位置/尺寸/不透明度即可，CPU 全幅合成、BMP 编码、
        // 临时文件写入、Qt 解码全部跳过（拖动帧合成次数 = 0）。
        if self.gpu_live {
            if let Some(cached) = self.last_render.as_ref() {
                self.full_composites = self.full_composites.saturating_add(1);
                let url = cached.url.clone();
                let preview = cached.target;
                crate::emit!(
                    "{{\"phase\":\"ui\",\"event\":\"gpu-skip\",\"skipped\":{}}}",
                    self.full_composites
                );
                return Ok(Rendered {
                    url,
                    display,
                    preview,
                    histogram: None,
                });
            }
        }
        if zoom_only && !special {
            let reusable = self.last_render.as_ref().is_some_and(|c| {
                !c.special && size_close(c.target, target) && c.epoch == self.doc.edit_epoch
            });
            if reusable {
                let url = self.last_render.as_ref().expect("checked").url.clone();
                crate::emit!(
                    "{{\"phase\":\"ui\",\"event\":\"render-skip\",\"target\":\"{}x{}\"}}",
                    target.width,
                    target.height
                );
                return Ok(Rendered {
                    url,
                    display,
                    preview: target,
                    histogram: None,
                });
            }
        }
        // Inline text editing: the mark being edited is hidden from the
        // preview only (restored right after the composite; never undoable).
        // An in-flight layer resize routes the composite through the
        // live-scale path (snapshot stretch, document untouched). The open
        // "调整颜色" panel applies its live parameters to the scope's
        // preview-resolution bitmap only.
        let adjust = self.adjust.map(|state| (state.target, state.params));
        let hidden_idx = self.preview_hidden_mark;
        let layer_count = self.doc.layers.len();
        // 校准生效时改用合并图合成。它和保真显示走的是同一个
        // PreviewComposer 路径，缩放 / 抗锯齿行为完全一致，所以结果是
        // 逐像素相等，而不是「误差很小」。
        let calibrated_frame = if calibrated {
            let cal = self.calibration.as_mut().expect("checked");
            let reference = &cal.reference;
            let frame = cal.composer.composite(reference, target);
            if !cal.reported {
                cal.reported = true;
                crate::emit!(
                    "{{\"phase\":\"ui\",\"event\":\"calibration-frame\",\"target\":\"{}x{}\",\"layers\":{}}}",
                    target.width, target.height, layer_count
                );
            }
            Some(frame)
        } else {
            None
        };
        // 诊断开关：额外合成一次重建帧，量化「校准究竟替换掉了多少误差」。
        // 默认关闭，只在探针里打开，避免拖慢正常首帧。
        if let Some(frame) = calibrated_frame.as_ref() {
            if std::env::var_os("IMAGEEDIT_CALIBRATION_MAE").is_some()
                && self.calibration.as_ref().is_some_and(|c| !c.mae_reported)
            {
                self.calibration.as_mut().expect("checked").mae_reported = true;
                let rebuilt = self.composite_for_preview(target, None);
                crate::emit!(
                    "{{\"phase\":\"ui\",\"event\":\"calibration-mae\",\"value\":{:.3}}}",
                    frame_mae(frame, &rebuilt)
                );
            }
        }
        let image = calibrated_frame.unwrap_or_else(|| {
            if hidden_idx >= 0 {
                // 预览时临时隐藏某个标记：可见性在图层上，绕开历史直接改。
                match self.doc.mark_layer_index(hidden_idx as usize) {
                    Some(li) => {
                        let saved = self.doc.layers[li].visible;
                        self.doc.layers[li].visible = false;
                        let img = self.composite_for_preview(target, adjust);
                        self.doc.layers[li].visible = saved;
                        img
                    }
                    None => self.composite_for_preview(target, adjust),
                }
            } else {
                self.composite_for_preview(target, adjust)
            }
        });
        let composite_ms = prof_t0.elapsed().as_millis();
        // The panel graph reflects the ADJUSTED preview (like Preview), so it
        // is computed from the composited pixels and only while it is open.
        // It must be sampled BEFORE the quick-mask overlay, which would skew
        // the histogram with the dimming.
        let histogram = if self.adjust.is_some() {
            Some(Histogram::of(&image).to_json())
        } else {
            None
        };
        // Quick mask (Q): dim everything outside the selection, preview only.
        let mut image = image;
        if self.quick_mask {
            apply_quick_mask(&mut image, self.doc.selection.as_ref(), canvas);
        }
        // BMP on purpose: uncompressed means both the encode here and Qt's
        // decode are near memcpy speed. PNG compression dominated each live
        // drag tick (tens of ms); BMP keeps the preview path real-time. The
        // URL keeps changing (forces Qt to re-read) while temp files stay
        // bounded; the session id keeps concurrent windows separate.
        //
        // ★环形文件数是 4 而不是 2：QML 侧用两张 Image 交替显示（一张解码
        // 时另一张继续显示上一帧，避免换源瞬间画面空白）。槽位按帧的奇偶
        // 轮换，若只有 2 个文件名，某个槽位下次拿到的又会是它当前持有的那个
        // URL——`Image.source` 赋同一个值时 Qt 不会重新加载，画面就卡住。
        //
        // ★11-07 晚修正：改用**每次渲染唯一**的文件名。原来 `% 4` 轮换在
        //   GPU 拖动下必然死锁：一次 GPU 拖动 = gpu_begin(+1) + 提交渲染(+1)，
        //   相邻两次提交渲染的计数步长恰为 2，mod 4 下文件名只在两个值之间
        //   振荡 —— 第三次提交的名字必然等于双缓冲「后台槽」当前持有的 URL，
        //   pumpPreview 的防重派发守卫把它拒掉：拖动提交后**画面停在旧帧**，
        //   而选框（layers_json）实时跟进 → 「图层和选框位置不一致」，直到
        //   改尺寸等连续两次非 GPU 渲染打破循环。步长随 GPU 次数可取任意
        //   值，只有唯一文件名对一切步长稳健；旧文件延迟多帧删除（见下）。
        // ★合成器输出**预乘** alpha。底图不透明时预乘与直通一致，看不出
        //   差别；但画布有透明区、或半透明图层叠在透明底上时（如 50% 层 +
        //   透明画布），落盘 RGB 已被 alpha 乘过（例：50% 洋红 = (128,0,128,
        //   128)）。BMP 交给 QML `Image` 按 **straight** 解释，于是显示成
        //   rgb=128 的暗紫。GPU 拖动纹理出口早有 straighten_texture，拖的时候
        //   是对的（(255,0,255,128)）；一放手落定帧换回未 straighten 的 CPU
        //   BMP，半透明层突然变暗/变淡 —— 用户看到的「放手瞬间图层变透明」。
        //   这里在**落盘前**统一做直通转换，不改内存里的 `image`（直方图 /
        //   quick-mask / 合成口径全部保持原样），只修 QML 看到的那一帧。
        // ★全不透明图（普通 JPEG/PNG）预乘 == 直通，straighten_texture 只会
        //   白 clone 一整份预览缓冲（100% 档 4K 图就是 33MB）。直接编码原图。
        let straight = if render::needs_straighten(&image) {
            std::borrow::Cow::Owned(render::straighten_texture(&image))
        } else {
            std::borrow::Cow::Borrowed(&image)
        };
        let bytes = encode(&straight, Format::Bmp, 90).map_err(|e| e.to_string())?;
        let encode_ms = prof_t0.elapsed().as_millis();
        self.render_count = self.render_count.wrapping_add(1);
        let path = std::env::temp_dir().join(format!(
            "imageedit-preview-{}-{}.bmp",
            self.id, self.render_count
        ));
        let frame_bytes = bytes.len();
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        // 环形保留 N 帧再删 —— 双缓冲最多引用最近两帧，但 Qt 的异步解码是
        // 「先拿 URL、稍后才打开文件」：拖动帧密集（60ms/帧）时删到 3 帧前
        // 只剩 ~180ms 余量，赶上一次慢解码就会 decode-failed，那一侧槽位
        // 从此卡死（画面停在旧帧）。
        //
        // ★11-08：原来固定 12 帧，大预览（4K 全幅 BMP 每张 30MB+）与拖动
        //   帧率一起会把「解码比删除慢」的窗口放大。改成按体积取帧数：
        //   总占用压在 ~96MB 以内，小帧（360p ≈ 450KB）能留 32 帧 ≈ 2s，
        //   大帧至少留 3 帧（够双缓冲 + 一次在途解码）。同步解码兜底
        //   （CanvasView.pulse）可能比预取更晚才去开文件，这个余量要留够。
        let keep = if frame_bytes == 0 {
            3
        } else {
            (96 * 1024 * 1024 / frame_bytes).clamp(3, 32)
        };
        if let Some(old) = self.render_count.checked_sub(keep as u32) {
            let stale =
                std::env::temp_dir().join(format!("imageedit-preview-{}-{}.bmp", self.id, old));
            let _ = std::fs::remove_file(stale);
        }
        crate::emit!(
            "{{\"phase\":\"ui\",\"event\":\"render-profile\",\"composite\":{},\"encode\":{},\"write\":{},\"target\":\"{}x{}\"}}",
            composite_ms,
            encode_ms - composite_ms,
            prof_t0.elapsed().as_millis(),
            target.width,
            target.height
        );
        // The panel graph reflects the adjusted preview (like Preview), so it
        // is computed from the composited pixels and only while it is open.
        let url = file_url(&path);
        self.last_render = Some(CachedRender {
            target,
            epoch: self.doc.edit_epoch,
            url: url.clone(),
            special,
        });
        Ok(Rendered {
            url,
            display,
            preview: Size::new(image.width(), image.height()),
            histogram,
        })
    }

    /// Composite one preview frame. ★P0-2b1：三种手势共用一个分派点。
    ///
    /// 旧实现是「先看 live_rotate、再看 live_scale」的两段式优先级；注释
    /// 写「缩放 > 旋转」、代码却是旋转先返回，谁残留谁就吞掉另一边的预览。
    /// 统一会话后变体互斥，不再存在优先级歧义。移动手势直接改文档
    /// offset，走普通合成即可。
    pub(in crate::bridge) fn composite_for_preview(
        &mut self,
        target: Size,
        adjust: Option<(AdjustTarget, Adjust)>,
    ) -> RgbaImage {
        let Some(ts) = self.transform.as_ref() else {
            return self.composer.composite_adjusted(&self.doc, target, adjust);
        };
        match ts {
            TransformSession::Rotate {
                frame: Some(lr), ..
            } => self.composer.composite_live_rotate_adjusted(
                &self.doc,
                target,
                lr.index,
                lr.snapshot.img(),
                lr.center,
                lr.degrees,
                lr.expand,
                lr.token,
                adjust,
            ),
            TransformSession::Scale(ls) if ls.skew != (0.0, 0.0) => {
                // P1-A：Ctrl+拖边的斜切帧走参数化采样（与落定同一个
                // sample_affine 采样器，双线性档），不再按 AABB 拉伸。
                self.composer.composite_live_skew_adjusted(
                    &self.doc,
                    target,
                    ls.index,
                    &ls.snapshot,
                    ls.skew,
                    ls.center_delta,
                    adjust,
                )
            }
            TransformSession::Scale(ls) => self.composer.composite_live_scale_adjusted(
                &self.doc,
                target,
                ls.index,
                &ls.snapshot,
                ls.to,
                ls.offset,
                adjust,
                ls.flip,
            ),
            // Move，或 Rotate 还没出第一帧：文档已是最新状态。
            _ => self.composer.composite_adjusted(&self.doc, target, adjust),
        }
    }

    /// Scope label for the panel title.
    pub(in crate::bridge) fn adjust_target_name(&self, target: AdjustTarget) -> String {
        match target {
            AdjustTarget::Base => "背景".to_string(),
            AdjustTarget::Layer(index) => self
                .doc
                .layers
                .get(index)
                .map(|layer| layer.name.clone())
                .unwrap_or_else(|| format!("图层 {}", index + 1)),
        }
    }

    /// Scope captured when the panel opens: the selected layer, else the base
    /// photo. Once the base has been "unlocked" into a regular layer the base
    /// bitmap is only transparent padding, so fall back to the bottom layer.
    pub(in crate::bridge) fn adjust_scope(&self, selected_layer: i32) -> AdjustTarget {
        if selected_layer >= 0 && (selected_layer as usize) < self.doc.layers.len() {
            return AdjustTarget::Layer(selected_layer as usize);
        }
        // 背景就是 layers[0]，`AdjustTarget::Base` 恒指向它，不需要迁移特判。
        AdjustTarget::Base
    }

    /// Default "Save a copy" target. A PSD source now defaults to `.psd` —
    /// the encoder exists, so `<stem>-edited.png` is no longer necessary.
    pub(in crate::bridge) fn default_save_path(&self) -> (PathBuf, SaveFormat) {
        match &self.source {
            Some(src) => {
                let stem = src
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "image".to_string());
                let format = save_format_for_source(src);
                (
                    src.with_file_name(format!("{stem}-edited.{}", extension_for_save(format))),
                    format,
                )
            }
            None => (
                std::env::temp_dir().join("imageedit-edited.png"),
                SaveFormat::Image(Format::Png),
            ),
        }
    }

    /// Validate a save target and return its EXPLICIT format. This is the
    /// single gate behind both Ctrl+S and Save-As: `.psd` can never fall
    /// through to `unwrap_or(Png)` and write image bytes into a PSD file.
    ///
    /// §8 / C8: a composite-only PSD (layers skipped / failed / flat /
    /// downsampled) or any downsampled source overwrite is rejected with an
    /// actionable hint; exporting to a DIFFERENT path stays allowed.
    pub(in crate::bridge) fn save_target(&self, target: &Path) -> Result<SaveFormat, String> {
        validate_save_target(
            target,
            self.source.as_deref(),
            self.downsampled_from.is_some(),
            self.psd_layered,
        )
    }

    /// 面板用的图层列表（显示顺序 = 顶 → 底）。
    ///
    /// 统一模型后**每一行都是真图层**：背景是 `layers[0]`，标记是
    /// `kind:"mark"` 的图层。`i` 是文档索引（可直接回传给 `select_layer`
    /// 等入口），`id` 是稳定 id（多选集合 / 缩略图缓存用）。
    /// 兼容字段：背景行仍带 `base:true` / `bd`，脚本探针不至于全废。
    pub(in crate::bridge) fn layers_json(&self) -> String {
        let base_deleted = self.doc.base_deleted();
        let mut parts: Vec<String> = Vec::new();
        for (i, layer) in self.doc.layers.iter().enumerate().rev() {
            let name = layer.name.replace('\\', "\\\\").replace('"', "\\\"");
            let bounds = layer.bounds();
            // a = 累计旋转角；sw/sh = 变换前原图尺寸（QML 画倾斜框用）。
            // 标记没有位图（`img()` 只是给旧代码兜底的 1×1 透明图），
            // 这里按它的画布外接框报，别让面板以为原图是 1×1。
            let angle = layer.xform().map(|t| t.rotation).unwrap_or(0.0);
            let swsh = layer.xform().map(|t| (t.source.width(), t.source.height()));
            let (sw, sh) = swsh.unwrap_or_else(|| match layer.raster() {
                Some(r) => (r.image.width(), r.image.height()),
                None => (bounds.width.max(0) as u32, bounds.height.max(0) as u32),
            });
            let kind = if layer.is_mark() { "mark" } else { "raster" };
            // 标记行要用种类图标；接口给的是 MarkKind 的数字（与 marks_json 一致）。
            let mk = match &layer.content {
                editcore::LayerContent::Mark(m) => format!(",\"mk\":{}", m.kind as i32),
                _ => String::new(),
            };
            let extra = if layer.background {
                format!(",\"base\":true,\"bg\":true,\"bd\":{base_deleted}")
            } else {
                mk
            };
            // 组样式影子层（synthetic）：画面里可见，但面板不显示这一行
            //（QML 按 syn 过滤）。仍出现在 layers_json 里，画布逻辑与拖放
            // 落点的「全文档索引」计算（layerList.length 等）才不受影响。
            let syn = if layer.synthetic { ",\"syn\":1" } else { "" };
            // `v` = 合成真值（隐藏组会连带写 false）；`ev` = 面板眼睛该显示的
            // 「自身意愿」。组隐藏时成员图标保持原样，只有组的眼睛变闭。
            let eye = self.doc.layer_display_visible(i);
            parts.push(format!(
                "{{\"i\":{i},\"id\":{},\"n\":\"{name}\",\"v\":{},\"ev\":{},\"o\":{},\"b\":{},\"l\":{},\"x\":{},\"y\":{},\"w\":{},\"h\":{},\"a\":{:.3},\"sw\":{},\"sh\":{},\"k\":\"{kind}\",\"g\":{}{extra}{syn}}}",
                layer.id,
                layer.visible,
                eye,
                (layer.opacity * 100.0).round() as i32,
                layer.blend.index(),
                layer.locked,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                angle,
                sw,
                sh,
                layer.group.unwrap_or(0)
            ));
        }
        format!("[{}]", parts.join(","))
    }

    /// 面板用的分组列表。组不是图层，QML 把它和 `layers_json` 合成显示行
    /// （组标题行插在其子树最上面那个成员之前，折叠时整棵子树隐藏）。
    ///
    /// 字段：`id` / `n` 名字 / `c` 折叠 / `v` **有效**眼睛（自己 & 全部祖先）/
    /// `sv` 自己的眼睛（点眼睛时按它取反）/ `l` 整组是否已锁 / `cnt` 子树
    /// 图层数 / `mids` 子树成员的稳定 id / `p` 父组（0 = 顶层）/ `d` 深度 /
    /// `b` 组混合模式索引 / `o` 组不透明度(%) / `pt` 是否穿透。
    ///
    /// 一次遍历 `layers` 按组反查再沿父子链累加，复杂度 O(组数 × 层数)，
    /// 只在图层/组变化时调用（不是每帧）。
    pub(in crate::bridge) fn groups_json(&self) -> String {
        if self.doc.groups.is_empty() {
            return "[]".to_string();
        }
        let mut parts: Vec<String> = Vec::new();
        for group in &self.doc.groups {
            let name = group.name.replace('\\', "\\\\").replace('"', "\\\"");
            // 子树成员：嵌套组的成员也算「整组」的一部分（显隐 / 锁定 / 高亮）。
            // 面板元数据要剔除影子层（面板不显示它们，锁态 / 成员数 / 高亮
            // 判定混进影子层会失真：影子层恒锁定，含它的组会永远显示已锁）。
            // 整组显隐仍走 core 的 group_subtree_layers（含影子层）。
            let members: Vec<usize> = self
                .doc
                .group_subtree_layers(group.id)
                .into_iter()
                .filter(|&i| !self.doc.layers[i].synthetic)
                .collect();
            let mut ids: Vec<String> = Vec::with_capacity(members.len());
            let mut all_locked = !members.is_empty();
            for &i in &members {
                let layer = &self.doc.layers[i];
                ids.push(layer.id.to_string());
                all_locked &= layer.locked;
            }
            // 祖先组隐藏时，子组的眼睛要跟着灰掉 —— 合成只认成员，但面板
            // 显示必须如实。点眼睛写回去用 `sv`，否则会「点了没反应」。
            let mut effective = group.visible;
            let mut next = group.parent;
            let mut guard = 0;
            while let Some(pid) = next {
                guard += 1;
                if guard > 64 {
                    break;
                }
                let Some(parent) = self.doc.find_group(pid) else {
                    break;
                };
                effective &= parent.visible;
                next = parent.parent;
            }
            parts.push(format!(
                "{{\"id\":{},\"n\":\"{name}\",\"c\":{},\"v\":{},\"sv\":{},\"l\":{},\"cnt\":{},\"mids\":[{}],\"p\":{},\"d\":{},\"b\":{},\"o\":{},\"pt\":{}}}",
                group.id,
                group.collapsed,
                effective,
                group.visible,
                all_locked,
                ids.len(),
                ids.join(","),
                group.parent.unwrap_or(0),
                self.doc.group_depth(group.id),
                group.blend.index(),
                (group.opacity * 100.0).round() as i32,
                group.pass_through
            ));
        }
        format!("[{}]", parts.join(","))
    }

    // ---- P0-2b2 Tier 1：静态层 + 活动层两纹理 ----------------------
    /// 起手一次生成两张纹理：
    ///  * static = 文档里「活动层隐藏」后的完整预览（base + 其它层）；
    ///  * active = 活动层自身位图（未插值原图，QML 拉伸到显示尺寸）。
    /// 之后每个拖动帧只改 QML 的 x/y/w/h/opacity 属性，render() 完全跳过
    /// 全幅合成 + BMP 编码 + 写盘 + 解码 —— 这正是「拖动帧 CPU 全幅合成 = 0」。
    ///
    /// 自动回退（§11.4）：调色面板、快速蒙版、文本内联编辑、可见标记 ——
    /// 这些状态要么会改 static 像素，要么绘制顺序在活动层之上，命中即
    /// 返回 false 走 CPU 路径，优先保证正确性。
    pub(in crate::bridge) fn gpu_begin(&mut self, index: usize, disp_scale: f64, dpr: f64) -> bool {
        self.gpu_end();
        // 校准期间画面是合并图，GPU 快路径的「静态底图 + QML 移动活动层」
        // 却是按重建栈生成的，两者叠在一起会重影。手势一开始校准就会失效，
        // 所以这里只是兜底。
        if self.calibration_active()
            || self.adjust.is_some()
            || self.quick_mask
            || self.preview_hidden_mark >= 0
            || self.doc.layers.iter().any(|l| l.is_mark() && l.visible)
            || !(disp_scale > 0.0)
        {
            return false;
        }
        let Some(layer) = self.doc.layers.get(index) else {
            return false;
        };
        if !layer.visible || layer.opacity <= 0.0 {
            return false;
        }
        // ★三明治（photocraft 同架构）：static = 活动层**之下**的栈（含基底），
        // active = 活动层，above = 活动层之上所有可见层的透明底合成。QML 按
        // 「下 → 活动 → 上」叠三层，z 序天然正确 —— 拖动任何一层都不再回退
        // CPU 每帧全幅合成。合成只在起手时各做一次，拖动帧零 CPU 合成。
        //
        // 唯一回退：活动层是上方剪贴链的基底 —— 剪贴层要跟着基底实时走，
        // 三明治里它们是静态纹理，拖动期间会脱节，保持 CPU 路径保证正确。
        if self
            .doc
            .layers
            .get(index + 1)
            .map(|l| l.clipping && l.visible && l.opacity > 0.0)
            == Some(true)
        {
            return false;
        }
        // 非 Normal 混合：三明治里活动纹理只能用 source-over 盖到静态层上，
        // 表达不了正片叠底 / 滤色这些语义（颜色会在起手瞬间变、松手才回来）。
        // 这种层老老实实走 CPU 每帧合成。
        if layer.blend != editcore::BlendMode::Normal {
            return false;
        }
        let canvas = self.doc.canvas;
        // ★活动层有像素落在画布外时，下面按画布网格烘焙会逐像素裁掉界外内容
        //   （cx/cy 越界 continue）→ 拖动期间整层看起来透明，松手走 CPU 落定帧
        //   才出现。这类层改用 CPU 逐帧合成：速度略慢，但所见即所得。
        let b = layer.bounds();
        if b.x < 0
            || b.y < 0
            || b.x as i64 + b.width as i64 > canvas.width as i64
            || b.y as i64 + b.height as i64 > canvas.height as i64
        {
            return false;
        }
        // ★用 QML 传来的实际显示比例（见 [`display_from_scale`]），别用 zoom 重算。
        let display = display_from_scale(canvas, disp_scale, self.zoom, dpr);
        // ★拖动纹理按 canvas 分辨率烘（不按物理像素）：高倍缩放下避免内存
        //   爆炸和起手上采样延迟。白线由 aa96240 的 alpha 硬切 + QML nearest
        //   保证，不依赖物理像素烘。
        let target = gpu_texture_target(canvas, display, dpr);
        if target.pixels() == 0 {
            return false;
        }
        // ★缓存命中：同一层、同一 epoch、同一 target 的三张纹理内容逐像素
        // 一致，直接复用 URL，跳过 ~400ms 的 composite + resize + 编码 + 写盘。
        // 只更新随手势变化的 rect / start_offset / opacity / dpr。
        let hit = self.gpu_bake_cache.as_ref().is_some_and(|c| {
            c.epoch == self.doc.edit_epoch && c.index == index && c.target == target
        });
        if hit {
            let c = self.gpu_bake_cache.as_ref().expect("checked");
            self.gpu_static_url = c.static_url.clone();
            self.gpu_active_url = c.active_url.clone();
            self.gpu_above_url = c.above_url.clone();
            self.gpu_index = index;
            self.gpu_full = true;
            self.gpu_batch = false;
            self.gpu_start_offset = layer.offset();
            self.gpu_rect = (0.0, 0.0, display.width as f64, display.height as f64, 1.0);
            self.gpu_dpr = if dpr.is_finite() && dpr > 0.0 {
                dpr
            } else {
                1.0
            };
            self.gpu_live = true;
            crate::emit!(
                "{{\"phase\":\"ui\",\"event\":\"gpu-begin-cache-hit\",\"index\":{index},\
                     \"target\":\"{}x{}\"}}",
                target.width,
                target.height
            );
            return true;
        }
        let opacity = layer.opacity;
        // ★活动层纹理一律在**画布网格**上烘成 target 分辨率，拖动期只做 1:1
        //   整像素平移 —— 拖动帧与落定帧逐像素一致。
        //
        //   以前这里是「按图层包围盒单独预缩」：低缩放档（25% 下 4 倍）要么
        //   命中 `gpu_physical` 的 too_big 闸门、把原图整张交给 Qt 双线性降采
        //   样（圆边被欠采样、糊开），要么因为偏移量取整与画布网格差半像素，
        //   用户看到的就是「拖动时画面在缩放 / 变糊，松手才还原」。
        //   交给合成器而不是手写循环还有个额外好处：图层变换、蒙版、图层样式、
        //   不透明度、混合模式全都跟着 CPU 落定帧走同一套代码。
        let dpr_sane = if dpr.is_finite() && dpr > 0.0 {
            dpr
        } else {
            1.0
        };
        let (active_img, tex_w, tex_h) = if layer.clipping {
            // 剪贴层要乘「下方基底的 alpha 覆盖率」，只留它自己合成会把基底
            // 一起藏掉 → 仍然手写烘焙，但同样落到 target 分辨率。
            let mut full = RgbaImage::new(canvas.width.max(1), canvas.height.max(1));
            let img = layer.img();
            let (ox, oy) = layer.offset();
            let mask = layer.mask.as_ref();
            for y in 0..img.height() {
                for x in 0..img.width() {
                    let cx = ox + x as i32;
                    let cy = oy + y as i32;
                    if cx < 0 || cy < 0 || cx >= canvas.width as i32 || cy >= canvas.height as i32 {
                        continue;
                    }
                    let p = img.get_pixel(x, y);
                    let mut a = p.0[3] as f32 / 255.0;
                    if let Some(m) = mask {
                        a *= m.coverage(cx, cy);
                    }
                    a *= self.doc.clip_coverage_at(index, cx, cy);
                    a *= opacity as f32;
                    if a <= 0.0 {
                        continue;
                    }
                    full.put_pixel(
                        cx as u32,
                        cy as u32,
                        image::Rgba([p.0[0], p.0[1], p.0[2], (a * 255.0).round() as u8]),
                    );
                }
            }
            let sized = Size::new(target.width.max(1), target.height.max(1));
            let img = render::resize_to(&full, sized);
            let (w, h) = (img.width(), img.height());
            (img, w, h)
        } else {
            // 只留活动层可见 → 合成器输出的就是「这一层在 target 分辨率下
            // 该长什么样」，与落定帧的 CPU 合成同源。
            let mut saved: Vec<bool> = Vec::with_capacity(self.doc.layers.len());
            for (i, l) in self.doc.layers.iter_mut().enumerate() {
                saved.push(l.visible);
                if i != index {
                    l.visible = false;
                }
            }
            let img = self.composer.composite_adjusted(&self.doc, target, None);
            for (i, v) in saved.iter().enumerate() {
                if let Some(l) = self.doc.layers.get_mut(i) {
                    l.visible = *v;
                }
            }
            // 合成器输出是预乘 alpha，BMP → QML Image 按 straight 解释。
            let img = straighten_owned(img);
            let (w, h) = (img.width(), img.height());
            (img, w, h)
        };

        // 隐藏一段区间 → 合成 → 恢复。visible 翻转不动像素、不 bump
        // epoch，composer 的缩放缓存原样可用（两次合成共享同一批缓存）。
        let flipped_below: Vec<usize> = self.doc.layers[index..]
            .iter_mut()
            .enumerate()
            .filter(|(_, l)| l.visible)
            .map(|(k, _)| index + k)
            .collect();
        for &i in &flipped_below {
            self.doc.layers[i].visible = false;
        }
        let static_img = self.composer.composite_adjusted(&self.doc, target, None);
        for &i in &flipped_below {
            self.doc.layers[i].visible = true;
        }
        let static_img = straighten_owned(static_img);

        // ★above 纹理必须**排除活动层自身**：只隐藏 [..index] 会把活动层
        // 原位置烘进上层纹理 —— 拖动时出现「两个图层」（移动中的活动层 +
        // 上层纹理里的残影）。隐藏 [..=index]（含活动层），above 只含
        // index 之上的可见层。（index < n 已由上方 layers.get 保证。）
        let flipped_above: Vec<usize> = self.doc.layers[..index + 1]
            .iter_mut()
            .enumerate()
            .filter(|(_, l)| l.visible)
            .map(|(k, _)| k)
            .collect();
        for &i in &flipped_above {
            self.doc.layers[i].visible = false;
        }
        let above_img = self.composer.composite_adjusted(&self.doc, target, None);
        for &i in &flipped_above {
            self.doc.layers[i].visible = true;
        }
        let above_img = straighten_owned(above_img);

        let (Ok(bytes_s), Ok(bytes_a), Ok(bytes_o)) = (
            encode(&static_img, Format::Bmp, 90),
            encode(&active_img, Format::Bmp, 90),
            encode(&above_img, Format::Bmp, 90),
        ) else {
            return false;
        };
        self.render_count = self.render_count.wrapping_add(1);
        let tag = self.render_count;
        let ps = std::env::temp_dir().join(format!("imageedit-gpu-{}-s-{tag}.bmp", self.id));
        let pa = std::env::temp_dir().join(format!("imageedit-gpu-{}-a-{tag}.bmp", self.id));
        let po = std::env::temp_dir().join(format!("imageedit-gpu-{}-o-{tag}.bmp", self.id));
        if std::fs::write(&ps, bytes_s).is_err()
            || std::fs::write(&pa, bytes_a).is_err()
            || std::fs::write(&po, bytes_o).is_err()
        {
            return false;
        }
        // ★新批次已落盘，删掉本会话其余旧 GPU 纹理（保留当前 3 个）。
        //   tag 不连续（预览帧共用 render_count），所以按 id 全清而非猜 tag。
        clean_gpu_temp(self.id, &[ps.clone(), pa.clone(), po.clone()]);
        self.gpu_static_url = file_url(&ps);
        self.gpu_active_url = file_url(&pa);
        self.gpu_above_url = file_url(&po);
        // 填缓存：同一层反复起手直接复用（见上方命中分支）。
        self.gpu_bake_cache = Some(GpuBakeCache {
            epoch: self.doc.edit_epoch,
            index,
            target,
            static_url: self.gpu_static_url.clone(),
            active_url: self.gpu_active_url.clone(),
            above_url: self.gpu_above_url.clone(),
        });
        self.gpu_index = index;
        self.gpu_full = true;
        self.gpu_batch = false;
        self.gpu_start_offset = self.doc.layers[index].offset();
        self.gpu_dpr = dpr_sane;
        // 烘过的纹理已经是 target 分辨率的整幅画布 → 铺满显示区就是 1:1
        // （落定帧、静态层、上层栈三者尺寸与网格完全一致）。不透明度 / 蒙版
        // / 样式都已经烘进像素，这里不再乘。
        self.gpu_rect = (0.0, 0.0, display.width as f64, display.height as f64, 1.0);
        self.gpu_live = true;
        // 诊断字段：拖动期「画面比落定后小一点点」这类问题，光看 target 不够 ——
        // 要能对比 disp（QML 用的显示比例）、display（逻辑显示尺寸）和活动层
        // 矩形，才能判断是比例错了、还是取整掉了几个像素。
        crate::emit!(
            "{{\"phase\":\"ui\",\"event\":\"gpu-begin\",\"index\":{index},\"full\":true,\
             \"target\":\"{}x{}\",\"display\":\"{}x{}\",\"disp\":{disp_scale:.6},\
             \"dpr\":{dpr_sane:.3},\"tex\":\"{tex_w}x{tex_h}\",\
             \"rect\":\"{:.2},{:.2},{:.2},{:.2}\"}}",
            target.width,
            target.height,
            display.width,
            display.height,
            self.gpu_rect.0,
            self.gpu_rect.1,
            self.gpu_rect.2,
            self.gpu_rect.3
        );
        true
    }

    /// 多选整组拖动的 GPU 快路径：把整组烘成**一张**画布尺寸纹理。
    ///
    /// 前提（任一不满足就回退 CPU，正确性优先）：
    /// * 选中集合是**连续 z 区间**（中间不能夹着不参与拖动的可见层，否则
    ///   一张纹理表达不了它们之间的遮挡关系）；
    /// * 每层都是位图、Normal 混合、满不透明、无蒙版 / 剪贴 / 样式笔迹；
    /// * 上方紧邻的层不是剪贴层（它要实时跟随整组里的基底走）。
    ///
    /// 整组一起平移 ⇒ 单张烘焙纹理就够（层间遮挡已经烘进去了），拖动帧只
    /// 平移纹理矩形，零 CPU 合成。
    pub(in crate::bridge) fn gpu_begin_set(
        &mut self,
        indices: &[usize],
        disp_scale: f64,
        dpr: f64,
    ) -> bool {
        self.gpu_end();
        if self.calibration_active()
            || self.adjust.is_some()
            || self.quick_mask
            || self.preview_hidden_mark >= 0
            || self.doc.layers.iter().any(|l| l.is_mark() && l.visible)
            || !(disp_scale > 0.0)
            || indices.len() < 2
        {
            return false;
        }
        let n = self.doc.layers.len();
        let (mut lo, mut hi) = (usize::MAX, 0usize);
        for &i in indices {
            if i >= n {
                return false;
            }
            lo = lo.min(i);
            hi = hi.max(i);
        }
        for i in lo..=hi {
            if !indices.contains(&i) {
                return false;
            }
            let l = &self.doc.layers[i];
            // ★蒙版 / 图层样式 / 不透明度都不再拒：下面改用合成器烘焙，它们
            //   和落定帧走同一套代码，结果天然一致（以前手写 overlay 只能表达
            //   「原图 + offset」，于是这几类层全被挡在快路径外面 —— PSD 图层
            //   几乎都带蒙版，整组快路径实际上等于从没生效）。
            //   仍然拒的只有「三明治表达不了」的两类：
            //   * 剪贴层：它要乘下方基底的 alpha，而基底可能在这组之外；
            //   * 非 Normal 混合：单张纹理盖不到静态层上，颜色会变。
            if !l.is_raster() || !l.visible || l.clipping {
                return false;
            }
            if l.blend != editcore::BlendMode::Normal {
                return false;
            }
            // ★同 `gpu_begin`：组内有像素在画布外的层，画布网格纹理会把界外
            //   内容裁掉（拖动期整组透明、松手才出现）→ 回退 CPU 逐帧合成。
            let b = l.bounds();
            let c = self.doc.canvas;
            if b.x < 0
                || b.y < 0
                || b.x as i64 + b.width as i64 > c.width as i64
                || b.y as i64 + b.height as i64 > c.height as i64
            {
                return false;
            }
        }
        if self
            .doc
            .layers
            .get(hi + 1)
            .map(|l| l.clipping && l.visible && l.opacity > 0.0)
            == Some(true)
        {
            return false;
        }
        let canvas = self.doc.canvas;
        // ★同 `gpu_begin`：显示尺寸取 QML 的实际比例，不用 zoom 重算。
        let display = display_from_scale(canvas, disp_scale, self.zoom, dpr);
        // ★同 `gpu_begin`：拖动纹理按 canvas 分辨率烘。
        let target = gpu_texture_target(canvas, display, dpr);
        if target.pixels() == 0 {
            return false;
        }
        // ★整组按 z 序烘成一张画布尺寸纹理 —— 走**合成器**，不要手写
        //   `imageops::overlay(layer.img(), offset)`。
        //
        //   2026-11-23 用户第 4 次反馈「拖动时画面缩小一点点，松手才还原，
        //   而且只沿一个轴缩」。手写 overlay 只看原图和 offset：
        //     * `Layer.transform`（缩放 / 旋转 / 非等比）被完全忽略 —— 组内
        //       缩放过的图层在拖动期间按**原始尺寸**画出来，松手才回到缩放后
        //       的尺寸；沿哪个轴缩过，就只在哪个轴看起来「缩了」；
        //     * 蒙版 / 图层样式 / 不透明度同样丢失（而且上面还把它们当拒绝
        //       条件，于是 PSD 分组永远走不到快路径）。
        //   只留 [lo..=hi] 可见后交给 `composite_adjusted`，输出的就正是
        //   「这一组在 target 分辨率下该长什么样」，与落定帧同源。
        let hidden_outside: Vec<usize> = (0..n)
            .filter(|&i| (i < lo || i > hi) && self.doc.layers[i].visible)
            .collect();
        for &i in &hidden_outside {
            self.doc.layers[i].visible = false;
        }
        let full = self.composer.composite_adjusted(&self.doc, target, None);
        for &i in &hidden_outside {
            self.doc.layers[i].visible = true;
        }
        let full = straighten_owned(full);

        // static = 整组之下的栈（隐藏 [lo..]），above = 整组之上的栈（隐藏 [..=hi]）。
        let flipped_below: Vec<usize> = self.doc.layers[lo..]
            .iter_mut()
            .enumerate()
            .filter(|(_, l)| l.visible)
            .map(|(k, _)| lo + k)
            .collect();
        for &i in &flipped_below {
            self.doc.layers[i].visible = false;
        }
        let static_img = self.composer.composite_adjusted(&self.doc, target, None);
        for &i in &flipped_below {
            self.doc.layers[i].visible = true;
        }
        let static_img = straighten_owned(static_img);

        let flipped_above: Vec<usize> = self.doc.layers[..=hi]
            .iter_mut()
            .enumerate()
            .filter(|(_, l)| l.visible)
            .map(|(k, _)| k)
            .collect();
        for &i in &flipped_above {
            self.doc.layers[i].visible = false;
        }
        let above_img = self.composer.composite_adjusted(&self.doc, target, None);
        for &i in &flipped_above {
            self.doc.layers[i].visible = true;
        }
        let above_img = straighten_owned(above_img);

        let (Ok(bytes_s), Ok(bytes_a), Ok(bytes_o)) = (
            encode(&static_img, Format::Bmp, 90),
            encode(&full, Format::Bmp, 90),
            encode(&above_img, Format::Bmp, 90),
        ) else {
            return false;
        };
        self.render_count = self.render_count.wrapping_add(1);
        let tag = self.render_count;
        let ps = std::env::temp_dir().join(format!("imageedit-gpu-{}-s-{tag}.bmp", self.id));
        let pa = std::env::temp_dir().join(format!("imageedit-gpu-{}-a-{tag}.bmp", self.id));
        let po = std::env::temp_dir().join(format!("imageedit-gpu-{}-o-{tag}.bmp", self.id));
        if std::fs::write(&ps, bytes_s).is_err()
            || std::fs::write(&pa, bytes_a).is_err()
            || std::fs::write(&po, bytes_o).is_err()
        {
            return false;
        }
        // ★新批次已落盘，删掉本会话其余旧 GPU 纹理（保留当前 3 个）。
        //   tag 不连续（预览帧共用 render_count），所以按 id 全清而非猜 tag。
        clean_gpu_temp(self.id, &[ps.clone(), pa.clone(), po.clone()]);
        self.gpu_static_url = file_url(&ps);
        self.gpu_active_url = file_url(&pa);
        self.gpu_above_url = file_url(&po);
        self.gpu_index = hi;
        self.gpu_full = true;
        self.gpu_batch = true;
        self.gpu_start_offset = (0, 0);
        self.gpu_dpr = if dpr.is_finite() && dpr > 0.0 {
            dpr
        } else {
            1.0
        };
        // 纹理已预缩到 target（物理像素）→ 铺满显示区即 1:1。
        self.gpu_rect = (0.0, 0.0, display.width as f64, display.height as f64, 1.0);
        self.gpu_live = true;
        crate::emit!(
            "{{\"phase\":\"ui\",\"event\":\"gpu-begin-set\",\"lo\":{lo},\"hi\":{hi},\
             \"count\":{},\"target\":\"{}x{}\"}}",
            hi - lo + 1,
            target.width,
            target.height
        );
        true
    }

    /// 每帧只重算活动层的显示矩形（纯浮点，零分配）。
    pub(in crate::bridge) fn gpu_update_rect(&mut self, disp_scale: f64) {
        if !self.gpu_live || !(disp_scale > 0.0) {
            return;
        }
        // 位置也要落到整物理像素上（理由同 `gpu_physical`）：分数位置会让
        // 四边形边界那半列被裁掉，看起来就是图层「小了一点点」。
        let dpr = if self.gpu_dpr > 0.0 {
            self.gpu_dpr
        } else {
            1.0
        };
        // ★disp_scale 是「逻辑像素/图像像素」，dx 是图像像素 → 乘积即逻辑
        //   位移，正合 QML `gpuActive.x/y`（逻辑坐标）与 snap_phys 的输入
        //   （逻辑坐标 → 吸附整物理像素 → 仍返回逻辑坐标）。
        //   以前这里写 `phys = disp_scale * dpr`，把逻辑位移提前乘成物理位移
        //   再喂给 snap_phys（内部又乘 dpr），等于多乘一次 dpr：dpr=1 看不出，
        //   125%/150% 屏上拖动帧位移被放大、松手落定帧按精确位移 → 跳变。
        //   eedb947 引入，历史版本正是 `dx as f64 * disp_scale`。
        // ★整幅烘焙的纹理（蒙版 / 剪贴 / 批量整组）以起手位置为基准，实时
        //   矩形按**位移增量**平移 —— 以前这里直接 return，带蒙版的图层
        //   拖动期间纹丝不动，松手才跳到新位置（看起来「拖不动」）。
        if self.gpu_full {
            let (dx, dy) = if self.gpu_batch {
                match self.transform.as_ref() {
                    Some(TransformSession::Batch(b)) => b.delta,
                    _ => (0, 0),
                }
            } else {
                self.doc
                    .layers
                    .get(self.gpu_index)
                    .map(|l| {
                        (
                            l.offset().0 - self.gpu_start_offset.0,
                            l.offset().1 - self.gpu_start_offset.1,
                        )
                    })
                    .unwrap_or((0, 0))
            };
            // 整组烘焙纹理：一张纹理表达不了每层各自的落点取整（group 内不同
            // offset 的 floor 差分可能是 0 或 1），维持原「相对位移取整」口径。
            if self.gpu_batch {
                self.gpu_rect.0 = snap_phys(dx as f64 * disp_scale, dpr);
                self.gpu_rect.1 = snap_phys(dy as f64 * disp_scale, dpr);
                return;
            }
            // ★★单层拖动/方向键帧的位移口径必须与 CPU 落定帧**逐像素一致**：
            //   CPU 落定帧由 render::preview_dst 把活动层放在
            //     floor(offset × sx)   （sx = target/canvas，纹理像素/图像像素）
            //   纹理是在起手 offset 烘的，起手时活动层已在
            //     floor(gpu_start_offset × sx)
            //   两者之差是纹理像素位移；QML 把 target 纹理铺到 previewImage
            //   （逻辑宽），换算因子 = display.width/target.width = disp_scale/sx。
            //
            //   旧写法 `snap_phys(dx × disp_scale, dpr)` = round(dx×disp×dpr)/dpr
            //   是「相对位移取整」，与 CPU 的「绝对位置 floor」在分数缩放下
            //   不等价：69% 下 offset 96→97，floor(96×.69)=floor(97×.69)=66
            //   （落定位移 0），而 round(1×.69)=1（GPU 动 1px）—— 按键时图层
            //   动一下、260ms 后落定帧弹回原位；某些 offset 下左右两个方向都
            //   会触发（见 geom.rs::gpu_shift_matches_cpu_landing）。
            //   sx 取烘焙时的 target/canvas（与 composer::prepare 同一口径）；
            //   preview_target 有 canvas / 边缘 cap，不能直接用 disp_scale×dpr。
            let canvas = self.doc.canvas;
            let target = gpu_texture_target(
                canvas,
                display_from_scale(canvas, disp_scale, self.zoom, dpr),
                dpr,
            );
            let (sx, sy) = (
                if canvas.width > 0 {
                    target.width as f64 / canvas.width as f64
                } else {
                    1.0
                },
                if canvas.height > 0 {
                    target.height as f64 / canvas.height as f64
                } else {
                    1.0
                },
            );
            let cur = (self.gpu_start_offset.0 + dx, self.gpu_start_offset.1 + dy);
            self.gpu_rect.0 = gpu_landing_shift(cur.0, self.gpu_start_offset.0, sx, disp_scale);
            self.gpu_rect.1 = gpu_landing_shift(cur.1, self.gpu_start_offset.1, sy, disp_scale);
            return;
        }
        if let Some(layer) = self.doc.layers.get(self.gpu_index) {
            self.gpu_rect.0 = snap_phys(layer.offset().0 as f64 * disp_scale, dpr);
            self.gpu_rect.1 = snap_phys(layer.offset().1 as f64 * disp_scale, dpr);
            self.gpu_rect.4 = layer.opacity as f64;
        }
    }

    pub(in crate::bridge) fn gpu_end(&mut self) {
        self.gpu_live = false;
        self.gpu_batch = false;
    }

    pub(in crate::bridge) fn gpu_rect_json(&self) -> String {
        let (x, y, w, h, o) = self.gpu_rect;
        to_json(GpuRect { x, y, w, h, o })
    }

    /// P0-5：选中图层的外接框参数（数值面板只读回显）。
    /// 普通位图图层用 identity 参数表达，避免面板显示两套语义。
    pub(in crate::bridge) fn transform_panel_json(&self, index: i32) -> String {
        let Some(layer) = self.doc.layers.get(index.max(0) as usize) else {
            return to_json(TransformPanel::absent());
        };
        // 不要为「读一次数值」clone 整张位图：identity 层直接由 offset/尺寸报。
        let panel = match layer.xform().as_ref() {
            Some(t) => {
                let p = t.panel_values();
                TransformPanel {
                    has: true,
                    x: Some(p.x),
                    y: Some(p.y),
                    w: Some(p.width),
                    h: Some(p.height),
                    rot: Some(p.rotation),
                    sx: Some(t.scale.0),
                    sy: Some(t.scale.1),
                    fx: Some(t.flip.0),
                    fy: Some(t.flip.1),
                    param: Some(true),
                }
            }
            None => TransformPanel {
                has: true,
                x: Some(layer.offset().0 as f64),
                y: Some(layer.offset().1 as f64),
                w: Some(layer.img().width() as f64),
                h: Some(layer.img().height() as f64),
                rot: Some(0.0),
                sx: Some(1.0),
                sy: Some(1.0),
                fx: Some(false),
                fy: Some(false),
                param: Some(false),
            },
        };
        to_json(panel)
    }

    /// JSON list of markup annotations for the QML overlay (selection box,
    /// handles, hit-testing): index, kind, bounds, stroke, colors, fill.
    pub(in crate::bridge) fn marks_json(&self) -> String {
        let hex = |c: [u8; 4]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        let escape = |s: &str| {
            let mut out = String::with_capacity(s.len());
            for ch in s.chars() {
                match ch {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out
        };
        let kind = |k: MarkKind| match k {
            MarkKind::Rect => 0,
            MarkKind::Ellipse => 1,
            MarkKind::Arrow => 2,
            MarkKind::Brush => 3,
            MarkKind::Mosaic => 4,
            MarkKind::Text => 5,
        };
        let parts: Vec<String> = self
            .doc
            .marks()
            .enumerate()
            .map(|(i, m)| {
                let (x0, y0, x1, y1) = m.rect;
                let extra = match m.kind {
                    MarkKind::Mosaic => format!(",\"cell\":{}", m.cell),
                    MarkKind::Text => format!(
                        ",\"t\":\"{}\",\"fn\":\"{}\",\"fs\":{},\"b\":{},\"it\":{},\"u\":{},\"al\":{}",
                        escape(&m.text),
                        escape(&m.font),
                        m.font_size,
                        m.bold as u8,
                        m.italic as u8,
                        m.underline as u8,
                        m.align
                    ),
                    _ => String::new(),
                };
                format!(
                    "{{\"i\":{i},\"k\":{},\"x\":{x0:.1},\"y\":{y0:.1},\"w\":{:.1},\"h\":{:.1},\"s\":{},\"c\":\"{}\",\"f\":{},\"fc\":\"{}\",\"v\":{}}}",
                    kind(m.kind),
                    x1 - x0,
                    y1 - y0,
                    m.stroke,
                    hex(m.color),
                    m.fill,
                    hex(m.fill_color),
                    self.doc
                        .mark_layer_index(i)
                        .map(|li| self.doc.layers[li].visible)
                        .unwrap_or(false)
                )
                .replace("}", &format!("{}}}", extra))
            })
            .collect();
        format!("[{}]", parts.join(","))
    }

    // ---- 组样式影子层的跟随刷新 ---------------------------------------

    /// 影子层是派生视图（decode::rebake_group_styles 的说明同样适用）：
    /// 重烘焙直接改文档像素，不进历史、不算 dirty，但要 bump `edit_epoch`
    /// 让预览合成器 / GPU 静态纹理 / 缩略图缓存全部失效重画。
    /// 返回是否有组真的被重烘焙（调用方据此决定要不要升级为整幅刷新）。
    pub(in crate::bridge) fn rebake_group_styles(&mut self) -> bool {
        // 活帧手势（移动 / 缩放 / 旋转，含 GPU 快路径失效时的 CPU 回退）
        // 绝不重烘焙：重烘焙 = 指纹扫描 + 联合 alpha 合成 + 效果烘焙，
        // 同步跑在 UI 线程会把拖动帧率拖死。落定后的 refresh 会 bump
        // epoch，届时一次性补上 —— 拖动期间影子层钉在原地，松手归位。
        if self.gpu_live || self.gesture != -1 {
            return false;
        }
        let sig = fx_signature(&self.doc);
        if sig == self.fx_sig {
            return false;
        }
        self.fx_sig = sig;
        let updated = decode::rebake_group_styles(&mut self.doc, &mut self.fx_hashes);
        if updated > 0 {
            self.doc.edit_epoch = self.doc.edit_epoch.wrapping_add(1);
            self.fx_sig = fx_signature(&self.doc);
            true
        } else {
            false
        }
    }

    pub(in crate::bridge) fn refresh(&mut self, zoom_only: bool, dpr: f64) -> Refresh {
        // 组样式影子层的跟随刷新：成员变了（移动 / 显隐 / 归组 / 撤销）就在
        // 渲染前重烘焙受影响的组。签名没变时是一次 O(层数) 的指纹比较，
        // 活帧拖动 / 纯缩放零开销。
        self.rebake_group_styles();
        // GPU 快路径：每次 refresh 只重算活动层的显示矩形（纯浮点）。
        if self.gpu_live {
            self.gpu_update_rect(self.disp_scale);
        }
        match self.render(zoom_only, dpr) {
            Ok(rendered) => {
                let adjust = self.adjust;
                let adjust_target_name = match adjust {
                    Some(state) => self.adjust_target_name(state.target),
                    None => String::new(),
                };
                Refresh::Ok {
                    url: rendered.url,
                    canvas: self.doc.canvas,
                    display: rendered.display,
                    preview: rendered.preview,
                    zoom_percent: (self.zoom * 100.0).round() as i32,
                    fit: self.fit,
                    can_undo: self.doc.can_undo(),
                    can_redo: self.doc.can_redo(),
                    save_url: file_url(&self.default_save_path().0),
                    layer_count: self.doc.layers.len() as i32,
                    layers_json: self.layers_json(),
                    groups_json: self.groups_json(),
                    marks_json: self.marks_json(),
                    dirty: self.dirty,
                    adjust_open: adjust.is_some(),
                    adjust_target_name,
                    adjust_values: adjust_json(
                        &adjust.map(|state| state.params).unwrap_or_default(),
                    ),
                    adjust_histogram: rendered.histogram.unwrap_or_default(),
                    live: self.transform.as_ref().and_then(|t| t.cap()).is_some(),
                }
            }
            Err(err) => Refresh::Err(err),
        }
    }
}

impl Session {
    /// Outline of the current selection as QML reads it: `[[[x,y],...],...]`
    /// in IMAGE coordinates. Downsampled by `step` for big canvases — the
    /// ants are one pixel wide, so tracing 60 MP at full resolution would
    /// cost hundreds of ms for no visible gain.
    pub(in crate::bridge) fn selection_outline_json(&self) -> String {
        let Some(state) = self.doc.selection.as_ref() else {
            return "[]".to_string();
        };
        let m = state.mask();
        if m.is_empty() {
            return "[]".to_string();
        }
        let c = self.doc.canvas;
        let step = ((c.width.max(c.height) as f64 / 1400.0).ceil() as u32).max(1);
        let parts: Vec<String> = m
            .outline(step)
            .iter()
            .map(|ring| {
                let pts: Vec<String> = ring
                    .iter()
                    .map(|(x, y)| format!("[{},{}]", x.round() as i32, y.round() as i32))
                    .collect();
                format!("[{}]", pts.join(","))
            })
            .collect();
        format!("[{}]", parts.join(","))
    }
}

/// 逻辑坐标 → 物理像素整数 → 逻辑坐标。整幅烘焙纹理的平移量必须落在整
/// 物理像素上：分数平移会让 Qt 对整张纹理做一次重采样（画面糊一档），
/// 而落定帧是按精确位移算的。
fn snap_phys(v: f64, dpr: f64) -> f64 {
    (v * dpr).round() / dpr
}

/// 起手烘纹理时用的**画布显示尺寸**：必须等于 QML 上那块预览正在显示的
/// 逻辑尺寸（`previewImage.width/height`），也就是用 QML 传来的
/// `disp_scale`（= previewImage.width / image_width）乘出来。
///
/// ★不能用 `display_size(canvas, self.zoom, dpr)` 重算：缩放手势刚结束、
///   fit 或拖窗口刚结束时，QML 的显示尺寸走的是**预测值**（`shownWidth`
///   的 zoomPending / viewportPending 分支），而 `self.zoom` 还停在旧值。
///   两者差一点时，三明治纹理按旧比例烘好、却被铺到新尺寸的预览上 ——
///   整层被拉伸/压缩，松手后 CPU 帧按新比例重画，就成了用户报的
///   「拖动时图层缩放，松手才还原」。
fn display_from_scale(canvas: Size, disp_scale: f64, zoom: f64, dpr: f64) -> Size {
    let s = if disp_scale.is_finite() && disp_scale > 0.0 {
        disp_scale
    } else {
        1.0
    };
    // 宽度必须用 QML 传来的比例（QML 走预测值时 self.zoom 可能还是旧的）。
    let w = ((canvas.width as f64 * s).round() as u32).max(1);
    // ★高度不能也用同一个 s 反推：`toDispScale()` 只有横向比例，宽高各自
    //   round 后的误差会被放大到另一轴 —— 750×1700 在 25% 下 QML 是
    //   188×425，但 s=188/750 反推高度是 426。GPU 纹理比 CPU 预览多一行，
    //   被铺到 425 行的 Image 上就整幅纵向拉伸（低缩放档「拖动放大」）。
    //   self.zoom 算出的宽度若与 QML 宽度一致，说明它没过时，高度按它算；
    //   不一致（预测窗口期）才退回 s，至少不会用旧 zoom 把两轴都算错。
    let z = if dpr.is_finite() && dpr > 0.0 {
        zoom / dpr
    } else {
        zoom
    };
    let z = if z.is_finite() && z > 0.0 { z } else { s };
    let h = if ((canvas.width as f64 * z).round() as u32).max(1) == w {
        ((canvas.height as f64 * z).round() as u32).max(1)
    } else {
        ((canvas.height as f64 * s).round() as u32).max(1)
    };
    Size::new(w, h)
}

/// 组样式跟随刷新的门控签名：epoch + 层表指纹（每层的 id / 位置 / 归组 /
/// 显隐 / 不透明度 / 外接框）+ 组表指纹。编辑 op 会 bump epoch；纯元数据
/// op（归组等）不 bump epoch，但层表指纹会变 —— 两路都能触发扫描。
/// 影子层自身的像素变化不进这个签名（它不是输入，是输出）。
fn fx_signature(doc: &Document) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |h: &mut u64, bytes: &[u8]| {
        for b in bytes {
            *h = (*h ^ *b as u64).wrapping_mul(0x100_0000_01b3);
        }
    };
    mix(&mut h, &doc.edit_epoch.to_le_bytes());
    mix(&mut h, &(doc.layers.len() as u64).to_le_bytes());
    for (i, l) in doc.layers.iter().enumerate() {
        mix(&mut h, &(l.id as u64).to_le_bytes());
        mix(&mut h, &(i as u64).to_le_bytes());
        mix(&mut h, &(l.group.unwrap_or(0) as u64).to_le_bytes());
        mix(&mut h, &[l.visible as u8, l.synthetic as u8]);
        mix(&mut h, &l.opacity.to_bits().to_le_bytes());
        let b = l.bounds();
        mix(&mut h, &b.x.to_le_bytes());
        mix(&mut h, &b.y.to_le_bytes());
        mix(&mut h, &b.width.to_le_bytes());
        mix(&mut h, &b.height.to_le_bytes());
    }
    for g in &doc.groups {
        mix(&mut h, &(g.id as u64).to_le_bytes());
        mix(&mut h, &(g.parent.unwrap_or(0) as u64).to_le_bytes());
        mix(&mut h, &[g.visible as u8]);
        mix(&mut h, &g.opacity.to_bits().to_le_bytes());
        mix(&mut h, &(g.blend.index() as u64).to_le_bytes());
    }
    h
}

/// Quick-mask overlay (PS's Q): multiply the pixels OUTSIDE the selection
/// toward black so the feathered edge becomes visible. Preview only — the
/// document pixels and the saved file are untouched.
/// Mean absolute per-channel difference between two preview frames (RGB only;
/// alpha is a UI concern here, both frames are opaque canvas composites).
fn frame_mae(a: &RgbaImage, b: &RgbaImage) -> f64 {
    if a.width() != b.width() || a.height() != b.height() {
        return f64::NAN;
    }
    let mut sum = 0u64;
    let mut n = 0u64;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        for i in 0..3 {
            sum += (pa.0[i] as i32 - pb.0[i] as i32).abs() as u64;
            n += 1;
        }
    }
    if n == 0 {
        0.0
    } else {
        sum as f64 / n as f64
    }
}

fn apply_quick_mask(image: &mut RgbaImage, sel: Option<&SelectionState>, canvas: Size) {
    let Some(state) = sel else {
        return;
    };
    // ★必须用 effective()（= mask + 羽化），不是 mask()：羽化只在 effective()
    // 里算，用 mask() 会让快速蒙版在羽化半径内仍是硬边，完全看不出渐变。
    let mask = state.effective();
    if mask.is_empty() || canvas.width == 0 || canvas.height == 0 {
        return;
    }
    let sw = image.width() as f64 / canvas.width as f64;
    let sh = image.height() as f64 / canvas.height as f64;
    if sw <= 0.0 || sh <= 0.0 {
        return;
    }
    for y in 0..image.height() {
        let cy = (y as f64 / sh) as i32;
        for x in 0..image.width() {
            let cx = (x as f64 / sw) as i32;
            let cov = mask.coverage_at(cx, cy);
            if cov >= 255 {
                continue;
            }
            let dim = 1.0 - 0.55 * (1.0 - cov as f64 / 255.0);
            let p = image.get_pixel_mut(x, y);
            for i in 0..3 {
                p.0[i] = (p.0[i] as f64 * dim).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}
