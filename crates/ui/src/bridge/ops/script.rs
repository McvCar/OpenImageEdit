//! 探针脚本引擎：`--script=op;op;...` 自动化路径。
use super::super::*;
use super::settle::{rotate_settle_json, scale_settle_json};

impl qobject::Bridge {
    pub(in crate::bridge) fn run_script(mut self: Pin<&mut Self>, script: &str) {
        for op in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            match op {
                "rotate-cw" => self.as_mut().rotate_cw(),
                "rotate-ccw" => self.as_mut().rotate_ccw(),
                "flip-h" => self.as_mut().flip_horizontal(),
                "flip-v" => self.as_mut().flip_vertical(),
                "undo" => self.as_mut().undo(),
                "redo" => self.as_mut().redo(),
                "zoom-in" => self.as_mut().zoom_in(),
                "zoom-out" => self.as_mut().zoom_out(),
                "zoom-fit" => self.as_mut().zoom_fit(),
                "zoom-actual" => self.as_mut().zoom_actual(),
                // `zoom:31` — jump to an exact zoom percentage (headless
                // preview-sharpness checks: no wheel stepping involved).
                other if other.starts_with("zoom:") => {
                    if let Some(pct) = other
                        .strip_prefix("zoom:")
                        .and_then(|v| v.trim().parse::<f64>().ok())
                    {
                        if let Some(session) = self.session.borrow_mut().as_mut() {
                            session.zoom =
                                (pct / 100.0).clamp(MIN_ZOOM, MAX_ZOOM);
                            session.fit = false;
                        }
                        self.as_mut().refresh_preview_zoom();
                    }
                }
                // ---- 选区探针（无头验证用，拖拽手势无法脚本化） ----
                "sel-all" => self.as_mut().sel_select_all(),
                "sel-none" => self.as_mut().sel_clear(),
                "sel-invert" => self.as_mut().sel_invert(),
                "sel-quickmask" => self.as_mut().sel_toggle_quick_mask(),
                "crop-sel" => self.as_mut().crop_to_selection(),
                // 删除"当前选区"的像素（不重设选区，探针验证反选后
                // erase 的作用范围用）。
                "erase-sel" => self.as_mut().erase_selection_pixels(),
                // Ctrl+拖动选区的手势核心：把选区像素剪成独立图层（原位挖空），
                // 并选中新图层。探针里配合 toggle-visible-selected + save
                // 可以断言"原位置确实空了"。
                "cut-sel" => {
                    self.as_mut().cut_selection_to_layer();
                }
                // `cursor-dump:C:/tmp/cur` — 把三枚自定义光标渲染成 PNG。
                // PrintWindow 抓不到系统光标，只能直接导出绘制缓冲目检。
                other if other.starts_with("cursor-dump:") => {
                    super::cursor::dump_cursors(other.trim_start_matches("cursor-dump:").trim())
                }
                // `cursor:3` — 强制接管画布光标（不用按键，探针断言用）。
                other if other.starts_with("cursor:") => {
                    if let Ok(kind) = other.trim_start_matches("cursor:").trim().parse::<i32>() {
                        self.as_mut().cursor_install();
                        self.as_mut().cursor_set_kind(kind);
                    }
                }
                // `sel-dump` — 断言用：bounds / ops / rev。
                "sel-dump" => {
                    let (rect, ops, rev) = {
                        let guard = self.session.borrow();
                        let session = guard.as_ref();
                        (
                            session
                                .and_then(|s| s.doc.selection.as_ref())
                                .map(|st| st.mask().bounds)
                                .unwrap_or_default(),
                            session
                                .and_then(|s| s.doc.selection.as_ref())
                                .map(|st| (st.ops.border, st.ops.smooth, st.ops.feather))
                                .unwrap_or((0, 0, 0)),
                            session.map(|s| s.sel_rev).unwrap_or(0),
                        )
                    };
                    let active = {
                        let guard = self.session.borrow();
                        guard
                            .as_ref()
                            .and_then(|s| s.doc.selection.as_ref())
                            .map(|st| !st.is_empty())
                            .unwrap_or(false)
                    };
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"sel-dump\",\"active\":{active},\
                         \"rect\":\"{},{},{},{}\",\"border\":{},\"smooth\":{},\"feather\":{},\"rev\":{rev}}}",
                        rect.x, rect.y, rect.width, rect.height, ops.0, ops.1, ops.2
                    );
                }
                // `sel-outline` — 打印轮廓 JSON（蚂蚁线数据源）。
                "sel-outline" => {
                    let json = self.as_mut().sel_outline().to_string();
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"sel-outline\",\"len\":{},\"rings\":{}}}",
                        json.len(),
                        json.matches("],[[").count() + 1
                    );
                }
                other if other.starts_with("sel-rect:") || other.starts_with("sel-ellipse:") => {
                    let (body, mode) = split_mode(other);
                    let nums = parse_nums(body);
                    if nums.len() == 4 {
                        if other.starts_with("sel-rect:") {
                            self.as_mut().sel_set_rect(
                                nums[0], nums[1], nums[2], nums[3], mode,
                            );
                        } else {
                            self.as_mut().sel_set_ellipse(
                                nums[0], nums[1], nums[2], nums[3], mode,
                            );
                        }
                    } else {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}")
                    }
                }
                other if other.starts_with("sel-polygon:") => {
                    let (body, mode) = split_mode(other);
                    let pts = body.strip_prefix("sel-polygon:").unwrap_or("");
                    // "x,y x,y x,y"（空格分隔点，避免吃掉脚本的 `;`）
                    let norm = pts.trim().replace(' ', ",");
                    let nums: Vec<f32> = norm
                        .split(',')
                        .map(str::trim)
                        .filter_map(|s| s.parse().ok())
                        .collect();
                    if nums.len() >= 6 && nums.len() % 2 == 0 {
                        let pair: Vec<String> = nums
                            .chunks(2)
                            .map(|c| format!("{},{}", c[0], c[1]))
                            .collect();
                        self.as_mut()
                            .sel_set_polygon(&QString::from(pair.join(" ")), mode);
                    } else {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}")
                    }
                }
                // `wand:x,y[,tol[,contig[,sampleAll]]]@mode`
                // 魔术棒：默认容差 32、连续、取样全部图层。
                other if other.starts_with("wand:") => {
                    let (body, mode) = split_mode(other);
                    let nums = parse_nums(body);
                    if nums.len() >= 2 {
                        let tol = nums.get(2).copied().unwrap_or(32.0) as i32;
                        let contig = nums.get(3).copied().unwrap_or(1.0) != 0.0;
                        let all = nums.get(4).copied().unwrap_or(1.0) != 0.0;
                        self.as_mut()
                            .sel_magic_wand(nums[0], nums[1], tol, contig, all, mode);
                    } else {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}")
                    }
                }
                // `sel-tool:wand` — 切到指定选区工具。
                // QML 的 selTool 初值绑定在 selToolSaved 上，改这个属性即可
                // 让标记栏/右键菜单露出对应的参数区（截图目检用）。
                other if other.starts_with("sel-tool:") => {
                    let name = other["sel-tool:".len()..].trim();
                    self.as_mut()
                        .set_sel_tool_saved(QString::from(name));
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"sel-tool\",\"tool\":\"{}\"}}",
                        name
                    );
                }
                // `qsel:x1,y1 x2,y2 ...|radius,tol,grow@mode`
                // 快速选择：一条笔迹（空格分隔的坐标点），`|` 后面是参数，
                // 省略则用 24,40,160。整条涂抹按一次撤销提交。
                other if other.starts_with("qsel:") => {
                    let (body, mode) = split_mode(other);
                    let rest = body.trim_start_matches("qsel:");
                    let (pts_part, args_part) = match rest.split_once('|') {
                        Some((a, b)) => (a, Some(b)),
                        None => (rest, None),
                    };
                    // 注意：不能用 parse_nums —— 它只解析第一个冒号后面的内容，
                    // 而这里的参数块（"24,40,160"）没有冒号。
                    let args: Vec<f64> = args_part
                        .map(|s| {
                            s.split(',')
                                .filter_map(|t| t.trim().parse::<f64>().ok())
                                .collect()
                        })
                        .unwrap_or_default();
                    let radius = args.first().copied().unwrap_or(24.0);
                    let tol = args.get(1).copied().unwrap_or(40.0) as i32;
                    let grow = args.get(2).copied().unwrap_or(160.0) as i32;
                    let pts: Vec<(f64, f64)> = pts_part
                        .split_whitespace()
                        .filter_map(|p| {
                            let (x, y) = p.split_once(',')?;
                            Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
                        })
                        .collect();
                    if pts.is_empty() {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}");
                    } else {
                        for (px, py) in &pts {
                            self.as_mut()
                                .quick_select_brush(*px, *py, radius, tol, grow, mode);
                        }
                        self.as_mut().quick_select_commit();
                        let area = self
                            .session
                            .borrow()
                            .as_ref()
                            .and_then(|s| s.doc.selection.as_ref().map(|st| st.mask().area()))
                            .unwrap_or(0);
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"quick-select\",\"points\":{},\"radius\":{},\"tolerance\":{},\"grow\":{},\"mode\":{},\"area\":{}}}",
                            pts.len(),
                            radius,
                            tol,
                            grow,
                            mode,
                            area
                        );
                    }
                }
                // `qsel-opt:radius,tol,grow,sample_all,auto_enhance`
                // 写快速选择选项（对齐 PS 的「取样全部图层 / 自动增强」）。
                other if other.starts_with("qsel-opt:") => {
                    let spec = other.trim_start_matches("qsel-opt:");
                    self.as_mut().save_sel_quick(&QString::from(spec));
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"qsel-opt\",\"spec\":\"{}\",\"saved\":\"{}\"}}",
                        spec,
                        self.sel_quick_saved().to_string()
                    );
                }
                // `qsel-modes:x,y,mode x,y,mode ...|radius,tol,grow`
                // 逐点给模式，用来回归「一笔中途按 Alt 改减选」。
                other if other.starts_with("qsel-modes:") => {
                    let rest = other.trim_start_matches("qsel-modes:");
                    let (pts_part, args_part) = match rest.split_once('|') {
                        Some((a, b)) => (a, Some(b)),
                        None => (rest, None),
                    };
                    let args: Vec<f64> = args_part
                        .map(|s| {
                            s.split(',')
                                .filter_map(|t| t.trim().parse::<f64>().ok())
                                .collect()
                        })
                        .unwrap_or_default();
                    let radius = args.first().copied().unwrap_or(24.0);
                    let tol = args.get(1).copied().unwrap_or(40.0) as i32;
                    let grow = args.get(2).copied().unwrap_or(160.0) as i32;
                    for tok in pts_part.split_whitespace() {
                        let n: Vec<f64> = tok
                            .split(',')
                            .filter_map(|v| v.trim().parse::<f64>().ok())
                            .collect();
                        if n.len() < 3 {
                            continue;
                        }
                        self.as_mut().quick_select_brush(
                            n[0], n[1], radius, tol, grow, n[2] as i32,
                        );
                    }
                    self.as_mut().quick_select_commit();
                    let area = self
                        .session
                        .borrow()
                        .as_ref()
                        .and_then(|s| s.doc.selection.as_ref().map(|st| st.mask().area()))
                        .unwrap_or(0);
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"quick-select-modes\",\"area\":{}}}",
                        area
                    );
                }
                other if other.starts_with("sel-resize:") => {
                    let nums = parse_nums(other);
                    if nums.len() == 4 {
                        self.as_mut().sel_resize(nums[0], nums[1], nums[2], nums[3]);
                    } else {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}")
                    }
                }
                other if other.starts_with("sel-border:")
                    || other.starts_with("sel-smooth:")
                    || other.starts_with("sel-feather:") =>
                {
                    let v = other
                        .rsplit(':')
                        .next()
                        .and_then(|s| s.trim().parse::<i32>().ok());
                    match (v, other) {
                        (Some(k), o) if o.starts_with("sel-border:") => {
                            self.as_mut().sel_set_border(k)
                        }
                        (Some(k), o) if o.starts_with("sel-smooth:") => {
                            self.as_mut().sel_set_smooth(k)
                        }
                        (Some(k), _) => self.as_mut().sel_set_feather(k),
                        _ => println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        ),
                    }
                }
                "save" => self.as_mut().save_edited(),
                // `drop-insert:<path>` — 模拟「从资源管理器拖图进已有画布」：
                // 异步解码后插成新图层，不替换当前文档。poll_decode 落地后
                // 会打印 dropped-insert 事件供探针断言。
                other if other.starts_with("drop-insert:") => {
                    let raw = other.strip_prefix("drop-insert:").unwrap_or("").trim();
                    if raw.is_empty() {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}");
                    } else {
                        let url = QUrl::from(file_url(Path::new(raw)).as_str());
                        self.as_mut().insert_image_from_url(&url);
                    }
                }
                // `save-as:<path>` — automation for the Save-As dialog route
                // (used by probe_psd_roundtrip.py to verify that a plain image
                // can be exported as a fresh layered PSD).
                other if other.starts_with("save-as:") => {
                    let raw = other.strip_prefix("save-as:").unwrap_or("").trim();
                    if raw.is_empty() {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}");
                    } else {
                        let url = QUrl::from(file_url(Path::new(raw)).as_str());
                        self.as_mut().save_as(&url);
                    }
                }
                // `prefab-export:<选项 JSON>` — 把同一份 JSON 交给窗口用的
                // start_prefab_export，然后按 QML 的 50 ms 节奏轮询到结束。
                // 导出线程本身与 UI 路径完全一致，探针只替换了「点按钮」这一下。
                other if other.starts_with("prefab-export:") => {
                    let raw = other.strip_prefix("prefab-export:").unwrap_or("").trim();
                    if raw.is_empty() {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}");
                    } else {
                        self.as_mut().start_prefab_export(&QString::from(raw));
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(120);
                        while *self.prefab_export_running()
                            && std::time::Instant::now() < deadline
                        {
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            self.as_mut().poll_prefab_export();
                        }
                        if *self.prefab_export_running() {
                            println!("{{\"phase\":\"ui\",\"event\":\"prefab-export-timeout\"}}");
                        } else {
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"prefab-export-report\",\"result\":{}}}",
                                self.prefab_export_result().to_string()
                            );
                        }
                    }
                }
                "reset-crop" => self.as_mut().reset_crop(),
                "toggle-visible-selected" => self.as_mut().toggle_selected_visible(),
                // `select-layer:0` — 选中某个图层（探针：验证"选中图层后翻转
                // 只作用于该层"这类依赖选中态的路径）。
                other if other.starts_with("select-layer:") => {
                    if let Some(ix) = other
                        .strip_prefix("select-layer:")
                        .and_then(|v| v.trim().parse::<i32>().ok())
                    {
                        // 走 `select_layer_ex(…, 0)`：单选替换要同时把多选
                        // 集合收敛掉，否则随后的批量命令会作用在旧集合上。
                        self.as_mut().select_layer_ex(ix, 0);
                        self.as_mut().refresh_layers_only();
                    }
                }
                "delete-selected" => self.as_mut().delete_selected_layer(),
                "new-layer" => self.as_mut().new_layer(),
                // `groups-dump` —— 打印分组表（id / 名字 / 成员 id），探针校验
                // 「复制整组粘贴后是不是新建了一个组」用。
                "groups-dump" => {
                    let body = {
                        let guard = self.session.borrow();
                        guard.as_ref().map(|s| s.groups_json()).unwrap_or_default()
                    };
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"groups-dump\",\"groups\":{body}}}"
                    );
                }
                // `layers-group-dump` —— 每层 (下标, id, 所属组)，配合 groups-dump
                // 判断粘贴出来的层挂到了谁身上。
                "layers-group-dump" => {
                    let body = {
                        let guard = self.session.borrow();
                        guard
                            .as_ref()
                            .map(|s| {
                                s.doc
                                    .layers
                                    .iter()
                                    .enumerate()
                                    .map(|(i, l)| {
                                        format!(
                                            "{{\"i\":{i},\"id\":{},\"g\":{},\"syn\":{}}}",
                                            l.id,
                                            l.group.unwrap_or(0),
                                            l.synthetic
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join(",")
                            })
                            .unwrap_or_default()
                    };
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"layers-group-dump\",\"layers\":[{body}]}}"
                    );
                }
                "layer-up" => self.as_mut().move_selected_up(),
                "layer-down" => self.as_mut().move_selected_down(),
                "paste" => {
                    if self.as_mut().paste_clipboard() {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-paste-ok\"}}");
                    }
                }
                "next" => self.as_mut().navigate(1),
                "prev" => self.as_mut().navigate(-1),
                "copy" => self.as_mut().copy_selected_layer(),
                "cut" => self.as_mut().cut_selected_layer(),
                // ---- 尺子 / 拾色器 ----
                "ruler-bottom-up" => self.as_mut().update_ruler_bottom_up(true),
                "ruler-top-down" => self.as_mut().update_ruler_bottom_up(false),
                // 图层列表行样式（大号 / 精简），设置面板同款持久化入口。
                "layer-compact" => self.as_mut().update_layer_compact(true),
                "layer-large" => self.as_mut().update_layer_compact(false),
                "picker-open" => self.as_mut().picker_begin(),
                "picker-close" => self.as_mut().picker_close(),
                "picker-clear" => self.as_mut().picker_clear(),
                // `picker-pick:120,340` — sample one image pixel (repeatable).
                other if other.starts_with("picker-pick:") => {
                    if !*self.picker_open() {
                        self.as_mut().picker_begin();
                    }
                    let spec = other.strip_prefix("picker-pick:").unwrap_or("");
                    if let Some((x, y)) = spec.split_once(',') {
                        if let (Ok(x), Ok(y)) = (x.trim().parse::<i32>(), y.trim().parse::<i32>()) {
                            self.as_mut().picker_pick(x, y);
                        }
                    }
                }
                // Panel "unlock base" flow: converts the base into a
                // regular bottom layer (smoke-test / automation hook).
                "unlock-base" => self.as_mut().set_base_locked(false),
                // Smoke-test the markup pipeline: rect (filled) + arrow +
                // brush, restyle the rect, undo everything. Prints a mark
                // event so headless runs can assert the flow worked.
                "add-marks" => {
                    self.as_mut().add_shape_mark(
                        0, 10.0, 10.0, 60.0, 40.0, 3, &QString::from("#e24b4a"),
                        true, &QString::from("#f5e14a"),
                    );
                    self.as_mut().add_shape_mark(
                        2, 80.0, 20.0, 140.0, 60.0, 4, &QString::from("#378add"),
                        false, &QString::from("#378add"),
                    );
                    self.as_mut().add_brush_mark(
                        &QString::from("10,80 30,90 60,70 90,85"), 4,
                        &QString::from("#0f6e56"),
                    );
                    self.as_mut().select_mark(0);
                    self.as_mut().update_mark_style(
                        6, &QString::from("#111111"), true,
                        &QString::from("#ffffff"),
                    );
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"marks\",\"count\":{},\"selected\":{}}}",
                        {
                            let guard = self.session.borrow();
                            guard
                                .as_ref()
                                .map(|s| s.doc.mark_count())
                                .unwrap_or(0)
                        },
                        self.selected_mark(),
                    );
                }
                // Two ellipses (one drawn each direction) + select the second,
                // for headless selection-box alignment checks.
                "add-ellipse" => {
                    self.as_mut().add_shape_mark(
                        1, 100.0, 100.0, 260.0, 220.0, 4, &QString::from("#e24b4a"),
                        false, &QString::from("#e24b4a"),
                    );
                    self.as_mut().add_shape_mark(
                        1, 500.0, 200.0, 380.0, 320.0, 4, &QString::from("#e24b4a"),
                        false, &QString::from("#e24b4a"),
                    );
                    self.as_mut().select_mark(1);
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"marks\",\"count\":2,\"selected\":{}}}",
                        self.selected_mark(),
                    );
                }
                // Hide the first mark via the panel eye path (headless check).
                "mark-hide" => {
                    self.as_mut().set_mark_visible(0, false);
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"mark-hide\",\"count\":{}}}",
                        {
                            let guard = self.session.borrow();
                            guard
                                .as_ref()
                                .map(|s| s.doc.mark_count())
                                .unwrap_or(0)
                        },
                    );
                }
                // Batch-B smoke: one mosaic stroke + one text mark.
                "add-b2" => {
                    self.as_mut().add_mosaic_mark(
                        &QString::from("120,120 160,140 200,180 240,200"),
                        14,
                        10,
                    );
                    self.as_mut().add_text_mark(
                        300.0, 150.0, &QString::from("示例文本 Abc 123"), &QString::from("msyh"),
                        36, true, false, &QString::from("#378add"),
                    );
                    self.as_mut().add_mosaic_rect(480.0, 380.0, 660.0, 470.0, 20);
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"marks\",\"count\":{}}}",
                        {
                            let guard = self.session.borrow();
                            guard
                                .as_ref()
                                .map(|s| s.doc.mark_count())
                                .unwrap_or(0)
                        },
                    );
                }
                // Dump the flattened (marks composited) canvas to a PNG for
                // headless verification of mark rendering.
                // ---- 调整颜色 headless hooks ----
                // `adjust:exposure=40,saturation=-30` — percentages (gamma is
                // a raw ratio). Opens the panel implicitly.
                "adjust-begin" => self.as_mut().adjust_begin(),
                // Auto levels needs an open panel (it edits the live params).
                "adjust-auto" => {
                    if !*self.adjust_open() {
                        self.as_mut().adjust_begin();
                    }
                    self.as_mut().adjust_auto_levels();
                }
                "adjust-reset" => self.as_mut().adjust_reset(),
                "adjust-commit" => self.as_mut().adjust_commit(),
                "adjust-cancel" => self.as_mut().adjust_cancel(),
                other if other.starts_with("adjust:") => {
                    if !*self.adjust_open() {
                        self.as_mut().adjust_begin();
                    }
                    let spec = other.strip_prefix("adjust:").unwrap_or("");
                    for pair in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        let Some((name, value)) = pair.split_once('=') else {
                            continue;
                        };
                        let Ok(raw) = value.trim().parse::<f64>() else {
                            continue;
                        };
                        // gamma is a ratio; everything else is a percentage.
                        let value = if name.trim() == "gamma" {
                            raw
                        } else {
                            raw / 100.0
                        };
                        self.as_mut()
                            .adjust_set(&QString::from(name.trim().to_string()), value);
                    }
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"adjust-set\",\"values\":{}}}",
                        self.adjust_values(),
                    );
                }
                "dump-flat" => {
                    let guard = self.session.borrow();
                    if let Some(session) = guard.as_ref() {
                        let flat = session.doc.flatten();
                        let _ = encode(&flat, Format::Png, 92)
                            .map(|bytes| {
                                std::fs::write("tmp/flat.png", bytes).ok();
                                println!("{{\"phase\":\"ui\",\"event\":\"dump-flat\",\"size\":\"{}x{}\"}}",
                                         flat.width(), flat.height());
                            });
                    }
                }
                // `layer-list` —— 每层一行 JSON（下标 / 名字 / 尺寸 / offset），
                // 逐层保真比对时先用它把 PSD 里的层名对到本项目的下标。
                "layer-list" => {
                    let guard = self.session.borrow();
                    if let Some(session) = guard.as_ref() {
                        for (ix, layer) in session.doc.layers.iter().enumerate() {
                            let img = layer.img();
                            let name = layer.name.replace('\\', "\\\\").replace('"', "\\\"");
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"layer\",\"index\":{ix},\
                                 \"name\":\"{name}\",\"w\":{},\"h\":{},\"ox\":{},\"oy\":{},\
                                 \"visible\":{},\"opacity\":{:.3},\"blend\":\"{:?}\"}}",
                                img.width(),
                                img.height(),
                                layer.offset().0,
                                layer.offset().1,
                                layer.visible,
                                layer.opacity,
                                layer.blend
                            );
                        }
                    }
                }
                // `dump-layer:index[,path]` —— 把单个图层的位图写成 PNG，
                // 供逐层保真比对（跟 PSD 里同层的 topil() 比）。逐层比才能
                // 把「合成语义错」和「样式烘焙错」分开。
                other if other.starts_with("dump-layer:") => {
                    let rest = other.trim_start_matches("dump-layer:");
                    let mut parts = rest.splitn(2, ',');
                    let ix: i32 = parts.next().unwrap_or("0").trim().parse().unwrap_or(0);
                    let path = parts.next().unwrap_or("").trim().to_string();
                    let guard = self.session.borrow();
                    if let Some(session) = guard.as_ref() {
                        if let Some(layer) = session.doc.layers.get(ix.max(0) as usize) {
                            let img = layer.img();
                            let out = if path.is_empty() {
                                format!("tmp/layer-{ix}.png")
                            } else {
                                path
                            };
                            let _ = encode(img, Format::Png, 92).map(|bytes| {
                                std::fs::write(&out, bytes).ok();
                                println!(
                                    "{{\"phase\":\"ui\",\"event\":\"dump-layer\",\"index\":{ix},\
                                     \"path\":\"{out}\",\"w\":{},\"h\":{},\"ox\":{},\"oy\":{}}}",
                                    img.width(),
                                    img.height(),
                                    layer.offset().0,
                                    layer.offset().1
                                );
                            });
                        }
                    }
                }
                "marks-undo" => {                    self.as_mut().undo();
                    self.as_mut().undo();
                    self.as_mut().undo();
                    self.as_mut().undo();
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"marks-undo\",\"count\":{}}}",
                        {
                            let guard = self.session.borrow();
                            guard
                                .as_ref()
                                .map(|s| s.doc.mark_count())
                                .unwrap_or(0)
                        }
                    );
                }
                // Live-drag smoke test: select mark 0 and move it WITHOUT
                // committing, so a screenshot shows the live-rendered state.
                "mark-live" => {
                    // Seed one mark, then simulate a live drag (begin + update
                    // without commit) so headless runs can assert the live path.
                    self.as_mut().add_shape_mark(
                        0, 10.0, 10.0, 60.0, 40.0, 3, &QString::from("#e24b4a"),
                        false, &QString::from("#e24b4a"),
                    );
                    self.as_mut().select_mark(0);
                    self.as_mut().mark_drag_begin();
                    self.as_mut().mark_drag_update(30.0, 15.0, 50.0, 30.0);
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"mark-live\",\"rect\":{:?}}}",
                        {
                            let guard = self.session.borrow();
                            guard
                                .as_ref()
                                .and_then(|s| s.doc.marks().next())
                                .map(|m| m.rect)
                        }
                    );
                }
                other if other.starts_with("opacity:") => {
                    match other
                        .strip_prefix("opacity:")
                        .and_then(|s| s.trim().parse::<f32>().ok())
                    {
                        Some(v) => self.as_mut().set_selected_opacity(v, true),
                        None => println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        ),
                    }
                }
                // `eye:<index>,<0|1>` —— 面板眼睛点击路径：组隐藏时改成员
                // 的自身显隐意愿（不动合成真值），无头验证用。
                other if other.starts_with("eye:") => {
                    let nums: Vec<i32> = other
                        .strip_prefix("eye:")
                        .unwrap_or("")
                        .split(',')
                        .map(str::trim)
                        .filter_map(|s| s.parse().ok())
                        .collect();
                    if nums.len() == 2 {
                        self.as_mut().set_layer_eye(nums[0], nums[1] != 0);
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"eye\",\"index\":{},\"v\":{}}}",
                            nums[0], nums[1]
                        );
                    } else {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}")
                    }
                }
                other if other.starts_with("rename-at:") => {
                    // `rename-at:<index>:<name>` —— 按行下标重命名（面板入口）。
                    let body = other.strip_prefix("rename-at:").unwrap_or("");
                    if let Some((ix, name)) = body.split_once(':') {
                        if let Ok(index) = ix.trim().parse::<i32>() {
                            self.as_mut().rename_layer_at(
                                index,
                                &QString::from(name.trim().to_string()),
                            );
                        }
                    }
                }
                other if other.starts_with("rename:") => {
                    let name = other.strip_prefix("rename:").unwrap_or("").trim();
                    if !name.is_empty() {
                        self.as_mut()
                            .rename_selected_layer(&QString::from(name.to_string()))
                    } else {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}")
                    }
                }
                other if other.starts_with("scale-selected:") => {
                    let nums: Vec<i32> = other
                        .strip_prefix("scale-selected:")
                        .unwrap_or("")
                        .split(',')
                        .map(str::trim)
                        .filter_map(|s| s.parse().ok())
                        .collect();
                    if nums.len() == 2 {
                        self.as_mut()
                            .scale_selected_layer(nums[0], nums[1], false)
                    } else {
                        println!("{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}")
                    }
                }
                // ---- 修复 / 油漆 / 图层旋转探针 ----
                // `spot:x,y[,size][,strength]` — 单点污点修复（begin 即落一帧）。
                other if other.starts_with("spot:") => {
                    let n = parse_nums(other);
                    let a = |i: usize, d: f64| n.get(i).copied().unwrap_or(d);
                    self.as_mut().retouch_begin(
                        &QString::from("spot"),
                        a(0, 0.0),
                        a(1, 0.0),
                        a(2, 40.0),
                        70.0,
                        20.0,
                        a(3, 100.0),
                    );
                    self.as_mut().retouch_end();
                    println!("{{\"phase\":\"ui\",\"event\":\"spot-heal\"}}");
                }
                // `heal:size,sx,sy,x1,y1,x2,y2[,x3,y3…]` — 修复画笔：
                // 先在 (sx,sy) 取源，再沿折线涂（每段都走 move 的完整重算）。
                other if other.starts_with("heal:") => {
                    let n = parse_nums(other);
                    if n.len() >= 6 {
                        let pts: Vec<(f64, f64)> = n[3..]
                            .chunks(2)
                            .filter(|c| c.len() == 2)
                            .map(|c| (c[0], c[1]))
                            .collect();
                        if !pts.is_empty() {
                            self.as_mut().retouch_set_source(n[1], n[2]);
                            self.as_mut().retouch_begin(
                                &QString::from("heal"),
                                pts[0].0,
                                pts[0].1,
                                n[0],
                                70.0,
                                20.0,
                                100.0,
                            );
                            for p in &pts[1..] {
                                self.as_mut().retouch_move(p.0, p.1);
                            }
                            self.as_mut().retouch_end();
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"heal-clone\",\"points\":{}}}",
                                pts.len()
                            );
                        }
                    }
                }
                // `patch-fill:x,y,w,h,dx,dy,feather` — 圈一块矩形区域再拖 dx/dy。
                other if other.starts_with("patch-fill:") => {
                    let n = parse_nums(other);
                    if n.len() == 7 {
                        let (x, y, w, h) = (n[0], n[1], n[2], n[3]);
                        let poly = format!(
                            "{x},{y} {},{} {},{} {},{}",
                            x + w,
                            y,
                            x + w,
                            y + h,
                            x,
                            y + h
                        );
                        self.as_mut().patch_set_region(&QString::from(poly.as_str()));
                        self.as_mut().patch_drag_begin(x + w / 2.0, y + h / 2.0, n[6] as i32);
                        self.as_mut().patch_drag_move(n[4], n[5]);
                        let ok = self.as_mut().patch_drag_end();
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"patch-fill\",\"ok\":{ok}}}"
                        );
                    }
                }
                // `bucket:x,y[,tol][,contiguous][,R][,G][,B][,opacity]`
                other if other.starts_with("bucket:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        let a = |i: usize, d: f64| n.get(i).copied().unwrap_or(d);
                        let hex = format!(
                            "#{:02X}{:02X}{:02X}",
                            a(4, 255.0) as u8,
                            a(5, 0.0) as u8,
                            a(6, 0.0) as u8
                        );
                        self.as_mut().bucket_fill(
                            n[0],
                            n[1],
                            a(2, 32.0) as i32,
                            a(3, 1.0) > 0.5,
                            a(7, 100.0),
                            &QString::from(hex.as_str()),
                        );
                    }
                }
                // `gradient:x0,y0,x1,y1,radial,reverse,RRGGBB,RRGGBB[,opacity]`
                other if other.starts_with("gradient:") => {
                    let body = other.trim_start_matches("gradient:");
                    let parts: Vec<&str> = body.split(',').map(str::trim).collect();
                    if parts.len() == 9 {
                        let f = |i: usize, d: f64| parts[i].parse::<f64>().unwrap_or(d);
                        let c0 = format!("#{}", parts[6].trim_start_matches('#'));
                        let c1 = format!("#{}", parts[7].trim_start_matches('#'));
                        self.as_mut().gradient_begin(
                            f(0, 0.0),
                            f(1, 0.0),
                            f(4, 0.0) > 0.5,
                            f(5, 0.0) > 0.5,
                            f(8, 100.0),
                            &QString::from(c0.as_str()),
                            &QString::from(c1.as_str()),
                        );
                        self.as_mut().gradient_move(f(2, 10.0), f(3, 10.0));
                        self.as_mut().gradient_end();
                        println!("{{\"phase\":\"ui\",\"event\":\"gradient\"}}");
                    }
                }
                // `move-layer:dx,dy` —— 走画布拖动图层那条真实链路
                // （begin → update → end(true)），用来复现「框拖走了、图层没动」。
                // 配合 `layer-info:` 前后各打一次就能看出 offset 有没有落地。
                other if other.starts_with("move-layer:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        let (dx, dy) = (n[0].round() as i32, n[1].round() as i32);
                        self.as_mut().drag_translate_begin();
                        self.as_mut().drag_translate_update(dx, dy);
                        self.as_mut()
                            .transform_end(true, 0, QString::from(""));
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"move-layer\",\"dx\":{dx},\"dy\":{dy}}}"
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                // `solve-scale:sx,sy,sw,sh,role,dx,dy,mods[,disp]` —— P1-A：
                // 直接调用缩放手势语义求解器，打印解算 JSON（框 + 翻转 +
                // 斜切 + 锚定补偿）。吸附候选按当前文档现场生成。
                other if other.starts_with("solve-scale:") => {
                    let body = other.trim_start_matches("solve-scale:");
                    let parts: Vec<&str> = body.split(',').collect();
                    if parts.len() >= 8 {
                        let nums: Vec<f64> =
                            parts[..4].iter().filter_map(|p| p.parse().ok()).collect();
                        let tail: Vec<f64> = parts[5..8]
                            .iter()
                            .filter_map(|p| p.parse().ok())
                            .collect();
                        if nums.len() == 4 && tail.len() == 3 {
                            let disp = parts
                                .get(8)
                                .and_then(|p| p.parse().ok())
                                .unwrap_or(1.0_f64);
                            let out = self.as_mut().transform_solve_scale(
                                nums[0], nums[1], nums[2], nums[3],
                                QString::from(parts[4]),
                                tail[0], tail[1], tail[2] as i32, disp,
                            );
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"solve-scale\",\"out\":{}}}",
                                out.to_string()
                            );
                        } else {
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                            )
                        }
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                // `skew-layer:dx_or_dy,role` —— P1-A：走完整斜切链路（solve →
                // begin → update(skew) → end(skew)），验证落定后 skew 进
                // params、原图不烘焙。`role` 取 w/e/n/s；位移按轴自动选取。
                other if other.starts_with("skew-layer:") => {
                    let body = other.trim_start_matches("skew-layer:");
                    let parts: Vec<&str> = body.split(',').collect();
                    if parts.len() >= 2 {
                        let delta = parts[0].parse::<f64>().unwrap_or(0.0);
                        let role = parts[1];
                        let ix = (*self.selected_layer()).max(0) as usize;
                        let box0 = {
                            let guard = self.session.borrow();
                            guard
                                .as_ref()
                                .and_then(|s| s.doc.layers.get(ix))
                                .map(|l| {
                                    let b = l.bounds();
                                    (b.x as f64, b.y as f64,
                                     b.width as f64, b.height as f64)
                                })
                                .unwrap_or((0.0, 0.0, 1.0, 1.0))
                        };
                        let (dx, dy) = if role.contains("w") || role.contains("e") {
                            (0.0, delta)
                        } else {
                            (delta, 0.0)
                        };
                        let out = self.as_mut().transform_solve_scale(
                            box0.0, box0.1, box0.2, box0.3,
                            QString::from(role), dx, dy,
                            super::transform::MOD_CTRL, 1.0,
                        );
                        // solve-scale 的 JSON 结构固定（transform.rs 打印），
                        // 用一个小读取器取数，避免为脚本探针引入 serde_json。
                        let text = out.to_string();
                        let num = |key: &str| -> f64 {
                            let pat = format!("\"{}\":", key);
                            match text.find(&pat) {
                                Some(i) => {
                                    let rest = &text[i + pat.len()..];
                                    let end = rest
                                        .find([',', '}'])
                                        .unwrap_or(rest.len());
                                    rest[..end].parse().unwrap_or(0.0)
                                }
                                None => 0.0,
                            }
                        };
                        let (x, y, w, h) = (
                            num("x").round() as i32,
                            num("y").round() as i32,
                            (num("w").round() as i32).max(1),
                            (num("h").round() as i32).max(1),
                        );
                        let (kx, ky) = (num("kx"), num("ky"));
                        let (cx, cy) = (num("cx"), num("cy"));
                        let edges = if role.contains("w") {
                            1
                        } else if role.contains("e") {
                            4
                        } else if role.contains("n") {
                            8
                        } else {
                            32
                        };
                        self.as_mut().scale_layer_begin();
                        self.as_mut().scale_layer_update(
                            w, h, x, y, false, false, kx, ky, cx, cy,
                        );
                        let settle = scale_settle_json(
                            w, h, x, y, false, false, edges, kx, ky,
                        );
                        self.as_mut().transform_end(
                            true, 0, QString::from(settle.as_str()),
                        );
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"skew-layer\",\"kx\":{kx:.6},\
                             \"ky\":{ky:.6},\"box\":[{x},{y},{w},{h}]}}"
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                // `scale-solve:role,dx,dy[,mods[,disp]]` —— 直接跑一次缩放求解
                // （含锁比例 / 从中心 / 斜切 / 吸附），打印起始框与解算结果。
                // 用来回归「等比（Shift）缩放被吸附拉成非等比」：同一组参数下
                // w/h 必须恒等于起始比例，参考线最多一条轴。
                other if other.starts_with("scale-solve:") => {
                    let body = other.strip_prefix("scale-solve:").unwrap_or("");
                    let mut it = body.split(',');
                    let role = it.next().unwrap_or("").trim().to_string();
                    let nums: Vec<f64> = it.filter_map(|s| s.trim().parse().ok()).collect();
                    let ix = (*self.selected_layer()).max(0) as usize;
                    let start = {
                        let guard = self.session.borrow();
                        guard.as_ref().and_then(|s| s.doc.layers.get(ix)).map(|l| {
                            let b = l.bounds();
                            (b.x as f64, b.y as f64, b.width as f64, b.height as f64)
                        })
                    };
                    match (start, nums.len()) {
                        (Some((sx, sy, sw, sh)), n) if n >= 2 => {
                            let mods = if n >= 3 { nums[2] as i32 } else { 0 };
                            let disp = if n >= 4 { nums[3] } else { 1.0 };
                            let out = self.as_mut().transform_solve_scale(
                                sx,
                                sy,
                                sw,
                                sh,
                                QString::from(role.as_str()),
                                nums[0],
                                nums[1],
                                mods,
                                disp,
                            );
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"scale-solve\",\"role\":\"{role}\",\
                                 \"sx\":{sx},\"sy\":{sy},\"sw\":{sw},\"sh\":{sh},\"solved\":{out},\
                                 \"guides\":{}}}",
                                {
                                    let guard = self.session.borrow();
                                    match guard.as_ref() {
                                        Some(s) => editcore::snap::guides_json(&s.snap, s.disp_scale),
                                        None => "[]".to_string(),
                                    }
                                }
                            );
                        }
                        _ => println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        ),
                    }
                }
                // `scale-layer:w,h` —— 模拟拖 8 点手柄把图层缩放到 w×h
                // （保持中心不变），走真实 begin → update → end 链路。用来
                // 复现「旋转 → 拉伸 → 再旋转」时外接矩形被二次烘焙、框越来
                // 越大。配合 layer-info 前后各打一次读尺寸。
                other if other.starts_with("scale-layer:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        let w = n[0].round().max(1.0) as i32;
                        let h = n[1].round().max(1.0) as i32;
                        let ix = (*self.selected_layer()).max(0) as usize;
                        let center = {
                            let guard = self.session.borrow();
                            guard.as_ref().and_then(|s| s.doc.layers.get(ix)).map(|l| {
                                (
                                    l.offset().0 as f64 + l.img().width() as f64 / 2.0,
                                    l.offset().1 as f64 + l.img().height() as f64 / 2.0,
                                )
                            })
                        };
                        let (ox, oy) = match center {
                            Some((cx, cy)) => (
                                editcore::round_center(cx - w as f64 / 2.0) as i32,
                                editcore::round_center(cy - h as f64 / 2.0) as i32,
                            ),
                            None => (0, 0),
                        };
                        self.as_mut().scale_layer_begin();
                        self.as_mut().scale_layer_update(w, h, ox, oy, false, false, 0.0, 0.0, 0.0, 0.0);
                        let settle =
                            scale_settle_json(w, h, ox, oy, false, false, 0, 0.0, 0.0);
                        self.as_mut()
                            .transform_end(true, 0, QString::from(settle.as_str()));
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"scale-layer\",\"w\":{w},\"h\":{h},\
                             \"ox\":{ox},\"oy\":{oy}}}"
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                // `scale-hold:w,h[,ox,oy]` —— 只 begin + update、**不 end**：把
                // 拖动中的那一帧留在屏幕上（和 `rotate-hold` 同一个用途），用来
                // 核对「拖动过程中活动层是否画在自己该在的位置、且压在其他层
                // 之上」。落帧 URL 打进日志，测试直接读那张 BMP 做像素断言。
                other if other.starts_with("scale-hold:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        let w = n[0].round().max(1.0) as i32;
                        let h = n[1].round().max(1.0) as i32;
                        let ix = (*self.selected_layer()).max(0) as usize;
                        let (ox, oy) = if n.len() >= 4 {
                            (n[2].round() as i32, n[3].round() as i32)
                        } else {
                            let cur = {
                                let guard = self.session.borrow();
                                guard.as_ref().and_then(|s| s.doc.layers.get(ix)).map(|l| {
                                    (
                                        l.offset().0 as f64 + l.img().width() as f64 / 2.0,
                                        l.offset().1 as f64 + l.img().height() as f64 / 2.0,
                                    )
                                })
                            };
                            match cur {
                                Some((cx, cy)) => (
                                    editcore::round_center(cx - w as f64 / 2.0) as i32,
                                    editcore::round_center(cy - h as f64 / 2.0) as i32,
                                ),
                                None => (0, 0),
                            }
                        };
                        self.as_mut().scale_layer_begin();
                        self.as_mut().scale_layer_update(
                            w, h, ox, oy, false, false, 0.0, 0.0, 0.0, 0.0,
                        );
                        let url = {
                            let guard = self.session.borrow();
                            guard
                                .as_ref()
                                .and_then(|s| s.last_render.as_ref())
                                .map(|c| c.url.clone())
                                .unwrap_or_default()
                        };
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"scale-hold\",\"w\":{w},\"h\":{h},\
                             \"ox\":{ox},\"oy\":{oy},\"url\":\"{}\"}}",
                            url.replace('\\', "/")
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        );
                    }
                }
                // `gpu-hold:dx,dy[,disp_scale]` —— 起手 + 推进到终点但**不落定**，
                // 手势停在拖动中。探针靠它截「拖动期间」的画面（gpu-gesture
                // 一口气跑完，只能截到落定后）。
                other if other.starts_with("gpu-hold") => {
                    let n = parse_nums(other);
                    let dx = n.first().copied().unwrap_or(40.0);
                    let dy = n.get(1).copied().unwrap_or(30.0);
                    // 第三参数省略 = 用**当前真实显示比例**（和 QML 传给
                    // `transform_begin` 的 `toDispScale()` 同一套算法），否则
                    // 探针在非 100% 缩放下会把「比例不对」当成 bug / 掩掉 bug。
                    let scale = n.get(2).copied().unwrap_or(0.0);
                    let scale = if scale > 0.0 {
                        scale
                    } else {
                        let guard = self.session.borrow();
                        guard
                            .as_ref()
                            .map(|s| {
                                let canvas = s.doc.canvas;
                                if canvas.width == 0 {
                                    return 1.0;
                                }
                                let disp = display_size(canvas, s.zoom, self.dpr.get());
                                disp.width as f64 / canvas.width as f64
                            })
                            .unwrap_or(1.0)
                    };
                    let ix = (*self.selected_layer()).max(0) as i32;
                    let center = {
                        let guard = self.session.borrow();
                        guard
                            .as_ref()
                            .and_then(|s| s.doc.layers.get(ix.max(0) as usize))
                            .map(|l| {
                                (
                                    l.offset().0 as f64 + l.img().width() as f64 / 2.0,
                                    l.offset().1 as f64 + l.img().height() as f64 / 2.0,
                                )
                            })
                    };
                    match center {
                        Some((cx, cy)) => {
                            let began = self.as_mut().transform_begin(0, ix, cx, cy, 0, scale);
                            for i in 1..=5 {
                                let t = i as f64 / 5.0;
                                self.as_mut().transform_update(0, cx + dx * t, cy + dy * t, 0, scale);
                            }
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"gpu-hold\",\"began\":{began},\
                                 \"dx\":{dx},\"dy\":{dy},\"scale\":{scale}}}"
                            );
                        }
                        None => println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        ),
                    }
                }
                // `gpu-gesture[:dx,dy]` —— 走一次真实移动手势
                // （transform_begin → 5×transform_update → transform_end），
                // 用来验证 Tier 1「静态层 + 活动层」两纹理快路径：日志必须
                // 出现 gpu-begin 与多条 gpu-skip，且拖动帧没有 render-profile。
                other if other.starts_with("gpu-gesture") => {
                    let n = parse_nums(other);
                    let (dx, dy) = (
                        n.first().copied().unwrap_or(40.0),
                        n.get(1).copied().unwrap_or(30.0),
                    );
                    // 第三参数 = disp_scale（探针 A/B 用，省略仍为 1.0）
                    let dscale = n.get(2).copied().unwrap_or(1.0);
                    let ix = (*self.selected_layer()).max(0) as i32;
                    let center = {
                        let guard = self.session.borrow();
                        guard.as_ref().and_then(|s| s.doc.layers.get(ix.max(0) as usize)).map(|l| {
                            (
                                l.offset().0 as f64 + l.img().width() as f64 / 2.0,
                                l.offset().1 as f64 + l.img().height() as f64 / 2.0,
                            )
                        })
                    };
                    match center {
                        Some((cx, cy)) => {
                            let began = self.as_mut().transform_begin(0, ix, cx, cy, 0, dscale);
                            for i in 1..=5 {
                                let t = i as f64 / 5.0;
                                self.as_mut().transform_update(0, cx + dx * t, cy + dy * t, 0, dscale);
                            }
                            let landed = self
                                .as_mut()
                                .transform_end(true, 0, QString::from(""));
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"gpu-gesture\",\"began\":{began},\
                                 \"landed\":{landed},\"dx\":{dx},\"dy\":{dy}}}"
                            );
                        }
                        None => println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        ),
                    }
                }
                // `nudge-gesture:dx,dy[,step]` —— 模拟方向键连按：起手烘一次
                // GPU 纹理，step 次只改 offset（走 gpu-skip，零 CPU 合成），
                // 最后落定记一条历史。用来验证方向键快路径：日志应有
                // gpu-begin + 多条 gpu-skip，且拖动帧无 render-profile。
                other if other.starts_with("nudge-gesture") => {
                    let n = parse_nums(other);
                    let dx = n.first().copied().unwrap_or(40.0) as i32;
                    let dy = n.get(1).copied().unwrap_or(30.0) as i32;
                    let steps = n.get(2).copied().unwrap_or(6.0) as i32;
                    let scale = {
                        let guard = self.session.borrow();
                        guard.as_ref().map(|s| {
                            let canvas = s.doc.canvas;
                            if canvas.width == 0 { return 1.0; }
                            display_size(canvas, s.zoom, self.dpr.get()).width as f64
                                / canvas.width as f64
                        }).unwrap_or(1.0)
                    };
                    let began = self.as_mut().nudge_begin(scale);
                    let mut gpu_rect_last = String::from("{}");
                    for i in 1..=steps.max(1) {
                        let t = i as f64 / steps.max(1) as f64;
                        self.as_mut().nudge_step((dx as f64 * t).round() as i32,
                                                 (dy as f64 * t).round() as i32);
                        // 落定前抓 GPU 帧位移：transform_end 会 gpu_end 把 rect
                        // 归零，探针靠它验证快路径帧与 CPU 落定帧同位置（不弹回）。
                        gpu_rect_last = self.gpu_rect_json().to_string();
                    }
                    self.as_mut()
                        .transform_end(true, 0, QString::from(""));
                    let off = {
                        let guard = self.session.borrow();
                        guard.as_ref().and_then(|s| {
                            let ix = (*self.selected_layer()).max(0) as usize;
                            s.doc.layers.get(ix).map(|l| l.offset())
                        }).unwrap_or((0, 0))
                    };
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"nudge-gesture\",\"began\":{began},\
                         \"dx\":{dx},\"dy\":{dy},\"steps\":{steps},\"offset\":({},{}),\
                         \"gpuRectBeforeEnd\":{}}}",
                        off.0, off.1, gpu_rect_last
                    );
                }
                // `move-gesture:dx,dy[,mods]` —— 走完整的「移动」三件套
                //（transform_begin → 5×transform_update → transform_end），
                // 用来验证修饰键（Ctrl 临时关吸附）与二次拖动的一致性。
                other if other.starts_with("move-gesture") => {
                    let n = parse_nums(other);
                    let (dx, dy) = (
                        n.first().copied().unwrap_or(40.0),
                        n.get(1).copied().unwrap_or(30.0),
                    );
                    let mods = n.get(2).copied().unwrap_or(0.0) as i32;
                    let ix = (*self.selected_layer()).max(0) as i32;
                    let start = {
                        let guard = self.session.borrow();
                        guard.as_ref().and_then(|s| s.doc.layers.get(ix.max(0) as usize)).map(|l| {
                            (l.offset().0 as f64 + l.img().width() as f64 / 2.0,
                             l.offset().1 as f64 + l.img().height() as f64 / 2.0)
                        })
                    };
                    if let Some((cx, cy)) = start {
                        let began = self.as_mut().transform_begin(0, ix, cx, cy, mods, 1.0);
                        for i in 1..=5 {
                            let t = i as f64 / 5.0;
                            self.as_mut()
                                .transform_update(0, cx + dx * t, cy + dy * t, mods, 1.0);
                        }
                        let landed = self
                            .as_mut()
                            .transform_end(true, mods, QString::from(""));
                        let (off, guides) = {
                            let guard = self.session.borrow();
                            match guard.as_ref() {
                                Some(s) => (
                                    s.doc
                                        .layers
                                        .get(ix.max(0) as usize)
                                        .map(|l| l.offset())
                                        .unwrap_or((0, 0)),
                                    s.snap.guides.len(),
                                ),
                                None => ((0, 0), 0),
                            }
                        };
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"move-gesture\",\"began\":{began},\
                             \"landed\":{landed},\"mods\":{mods},\"ox\":{},\"oy\":{},\
                             \"guides\":{guides}}}",
                            off.0, off.1
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        );
                    }
                }
                // `batch-gesture:kind,a,b[,mods]` —— **多选批量手势**回归。
                //
                //   kind 0 = 移动（a=dx, b=dy）
                //   kind 1 = 缩放（a/b = 目标并集框宽高，原点不动）
                //   kind 2 = 旋转（a=角度，b=1 展开画布）
                //
                // 走的是画布手柄的真实入口（`transform_begin` → `scale_layer_update`
                // / `rotate_layer_*` → 落定），所以这里通过 = 画布上拖整组通过。
                // 打一行含「每层外接框」的 JSON，探针按它断言。
                other if other.starts_with("batch-gesture") => {
                    let n = parse_nums(other);
                    let kind = n.first().copied().unwrap_or(0.0) as i32;
                    let a = n.get(1).copied().unwrap_or(40.0);
                    let b = n.get(2).copied().unwrap_or(30.0);
                    let mods = n.get(3).copied().unwrap_or(0.0) as i32;
                    let primary = (*self.selected_layer()).max(0) as i32;
                    let indices = self.selection_indices();
                    // 起手并集框 + 每层外接框（与 QML selLayerBox 同一套口径）。
                    let (union, boxes0) = {
                        let guard = self.session.borrow();
                        let mut x0 = f64::MAX;
                        let mut y0 = f64::MAX;
                        let mut x1 = f64::MIN;
                        let mut y1 = f64::MIN;
                        let mut rows: Vec<String> = Vec::new();
                        if let Some(s) = guard.as_ref() {
                            for &i in &indices {
                                let Some(l) = s.doc.layers.get(i) else { continue };
                                let bb = l.bounds();
                                let (bx, by) = (bb.x as f64, bb.y as f64);
                                let (bw, bh) = (bb.width as f64, bb.height as f64);
                                if bw <= 0.0 || bh <= 0.0 {
                                    continue;
                                }
                                x0 = x0.min(bx);
                                y0 = y0.min(by);
                                x1 = x1.max(bx + bw);
                                y1 = y1.max(by + bh);
                                rows.push(format!("[{bx:.1},{by:.1},{bw:.1},{bh:.1}]"));
                            }
                        }
                        if x0 > x1 || y0 > y1 {
                            ((0.0, 0.0, 0.0, 0.0), rows)
                        } else {
                            ((x0, y0, x1 - x0, y1 - y0), rows)
                        }
                    };
                    let (ux, uy, uw, uh) = union;
                    let expand = b > 0.5;
                    let (began, landed) = match kind {
                        1 => {
                            let begun =
                                self.as_mut().transform_begin(1, primary, ux, uy, mods, 1.0);
                            if begun {
                                let (tw, th) = ((a as i32).max(1), (b as i32).max(1));
                                let (tx, ty) = (ux.round() as i32, uy.round() as i32);
                                self.as_mut().scale_layer_update(
                                    tw, th, tx, ty, false, false, 0.0, 0.0, 0.0, 0.0,
                                );
                                let settle = scale_settle_json(
                                    tw, th, tx, ty, false, false, 0, 0.0, 0.0,
                                );
                                self.as_mut().transform_end(
                                    true, mods, QString::from(settle.as_str()),
                                );
                            }
                            (begun, begun)
                        }
                        2 => {
                            self.as_mut().rotate_layer_begin(primary, expand);
                            self.as_mut().rotate_layer_update(a, expand, mods);
                            let settle = rotate_settle_json(a, expand);
                            self.as_mut().transform_end(
                                true, mods, QString::from(settle.as_str()),
                            );
                            (true, true)
                        }
                        _ => {
                            let (dx, dy) = (a, b);
                            let (cx, cy) = (ux + uw / 2.0, uy + uh / 2.0);
                            let begun =
                                self.as_mut().transform_begin(0, primary, cx, cy, mods, 1.0);
                            if begun {
                                for step in 1..=5 {
                                    let t = step as f64 / 5.0;
                                    self.as_mut().transform_update(
                                        0,
                                        cx + dx * t,
                                        cy + dy * t,
                                        mods,
                                        1.0,
                                    );
                                }
                            }
                            let landed = self
                                .as_mut()
                                .transform_end(true, mods, QString::from(""));
                            (begun, landed)
                        }
                    };
                    let boxes1 = {
                        let guard = self.session.borrow();
                        guard
                            .as_ref()
                            .map(|s| {
                                indices
                                    .iter()
                                    .filter_map(|&i| s.doc.layers.get(i))
                                    .map(|l| {
                                        let bb = l.bounds();
                                        format!(
                                            "[{:.1},{:.1},{:.1},{:.1}]",
                                            bb.x as f64,
                                            bb.y as f64,
                                            bb.width as f64,
                                            bb.height as f64
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join(",")
                            })
                            .unwrap_or_default()
                    };
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"batch-gesture\",\"kind\":{kind},\
                         \"began\":{began},\"landed\":{landed},\"count\":{},\
                         \"union\":[{ux:.1},{uy:.1},{uw:.1},{uh:.1}],\
                         \"before\":[{}],\"after\":[{boxes1}]}}",
                        indices.len(),
                        boxes0.join(",")
                    );
                }
                // `hit-probe:tool,mods,role,rotate,on_layer,inside_sel,modal` —— B3
                // 纯命中判定的端到端探针（验证 Rust cxx 桥接与 core 单测同源）。
                other if other.starts_with("hit-probe:") => {
                    let n = parse_nums(other);
                    if n.len() >= 1 {
                        // parse_nums 跳过非数字的 tool 名，所以 n[0] = mods，
                        // 之后依次 role / rotate / on_layer / inside / modal。
                        let role = n.get(1).copied().unwrap_or(0.0) as i32;
                        let rotate = n.get(2).copied().unwrap_or(0.0) > 0.5;
                        let on_layer = n.get(3).copied().unwrap_or(0.0) > 0.5;
                        let inside = n.get(4).copied().unwrap_or(0.0) > 0.5;
                        let modal = n.get(5).copied().unwrap_or(0.0) > 0.5;
                        // tool 名用字符串首段（parse_nums 会跳过非数字）。
                        let tool_name = other
                            .trim_start_matches("hit-probe:")
                            .split(',')
                            .next()
                            .unwrap_or("")
                            .trim();
                        let action = self.as_mut().resolve_hit(
                            QString::from(tool_name),
                            n[0] as i32,
                            role,
                            rotate,
                            on_layer,
                            inside,
                            modal,
                        );
                        crate::emit!(
                            "{{\"phase\":\"ui\",\"event\":\"hit-probe\",\"tool\":\"{tool_name}\",\"action\":\"{}\"}}",
                            action
                        );
                    }
                }
                // `sel-state` —— 当前选区是否还在（裁剪 / 提取 / 剪切后必须消失）。
                "sel-state" => {
                    let guard = self.session.borrow();
                    let text = match guard.as_ref().and_then(|s| s.doc.selection.as_ref()) {
                        None => to_json(SelState {
                            active: false,
                            x: None,
                            y: None,
                            w: None,
                            h: None,
                        }),
                        Some(st) => {
                            let b = st.base.bounds;
                            to_json(SelState {
                                active: true,
                                x: Some(b.x as i64),
                                y: Some(b.y as i64),
                                w: Some(b.width as i64),
                                h: Some(b.height as i64),
                            })
                        }
                    };
                    println!("{{\"phase\":\"ui\",\"event\":\"sel-state\",\"state\":{text}}}");
                }
                // `transform-state` —— P0-2b1 统一会话诊断：打印 kind / index /
                // special / cap。手势落定后必须是 active=false（无残留）。
                "transform-state" => {
                    let state = self
                        .session
                        .borrow()
                        .as_ref()
                        .map(|s| s.transform_state_json())
                        .unwrap_or_else(|| {
                            to_json(NoDocument { active: false, no_document: true })
                        });
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"transform-state\",\"state\":{state}}}"
                    );
                }
                // `transform-abort` —— 统一取消。`rotate-hold` 故意不 finish，
                // 用它验证会话能被一次 take 清干净、不留临时合成帧。
                "transform-abort" => {
                    let had = self.as_mut().transform_abort();
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"transform-abort\",\"had\":{had}}}"
                    );
                }
                // `transform-params:x,y,w,h,rot,lock,ref` —— P0-5 数值面板写入
                //（一次调用一条历史），供无 GUI 回归脚本验证外接框语义。
                other if other.starts_with("transform-params:") => {
                    let n = parse_nums(other);
                    let g = |i: usize, d: f64| n.get(i).copied().unwrap_or(d);
                    let ok = self.as_mut().transform_set_params(
                        g(0, 0.0), g(1, 0.0), g(2, 100.0), g(3, 100.0),
                        g(4, 0.0), false, false, g(5, 1.0) != 0.0,
                        g(6, 0.0) as i32,
                    );
                    let values = self
                        .session
                        .borrow()
                        .as_ref()
                        .map(|s| s.transform_panel_json(*self.selected_layer()))
                        .unwrap_or_else(|| "{}".to_string());
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"transform-params\",\"ok\":{ok},\"values\":{values}}}"
                    );
                }
                // `snap-probe:x,y,w,h,edges` —— P0-4 求解器端到端（8 显示像素）。
                other if other.starts_with("snap-probe:") => {
                    let n = parse_nums(other);
                    let g = |i: usize| n.get(i).copied().unwrap_or(0.0);
                    let text = self.as_mut().transform_snap_rect(
                        g(0), g(1), g(2), g(3), g(4) as i32, 0, 1.0,
                    );
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"snap-probe\",\"result\":{}}}",
                        text.to_string()
                    );
                }
                // `fit-probe:index,dx,dy[,disp]` —— 拼图咬合求解器端到端：
                // 用图层内容框 + 位移求空窗，输出咬合修正量与墙位置。
                other if other.starts_with("fit-probe:") => {
                    let n = parse_nums(other);
                    let g = |i: usize, d: f64| n.get(i).copied().unwrap_or(d);
                    let text =
                        self.as_mut()
                            .fit_probe(g(0, 0.0) as i32, g(1, 0.0), g(2, 0.0), g(3, 1.0));
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"fit-probe\",\"result\":{}}}",
                        text.to_string()
                    );
                }
                // `holes:index[,min_side]` —— 某个来源的「洞」列表（画布坐标），
                // index < 0 是默认背景。用来验证「透明区域当图层」的候选来源。
                other if other.starts_with("holes:") => {
                    let n = parse_nums(other);
                    let text = self
                        .as_mut()
                        .holes_probe(n.first().copied().unwrap_or(0.0) as i32,
                                     n.get(1).copied().unwrap_or(1.0));
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"holes\",\"result\":{}}}",
                        text.to_string()
                    );
                }
                // `snap-move:index,dx,dy[,disp]` —— 移动手势完整求解（外框对齐 +
                // 咬合）。元素比洞大时也应当被洞壁 / 洞中心吸住。
                other if other.starts_with("snap-move:") => {
                    let n = parse_nums(other);
                    let g = |i: usize, d: f64| n.get(i).copied().unwrap_or(d);
                    let text = self.as_mut().snap_probe(
                        g(0, 0.0) as i32,
                        g(1, 0.0),
                        g(2, 0.0),
                        g(3, 1.0),
                    );
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"snap-move\",\"result\":{}}}",
                        text.to_string()
                    );
                }
                // `layer-info:index[,tag]` —— 打印图层位图尺寸与 offset。
                // 诊断"转一圈图层变大 / 放手后位置漂移"时直接读这几项，
                // 别再从截图上量像素。
                other if other.starts_with("layer-info:") => {
                    let n = parse_nums(other);
                    let ix = n.first().copied().unwrap_or(0.0) as i32;
                    let guard = self.session.borrow();
                    if let Some(session) = guard.as_ref() {
                        if let Some(layer) = session.doc.layers.get(ix.max(0) as usize) {
                            // 没有 params 的普通位图图层也要报中心：默认取
                            // `offset + 位图尺寸/2`（此时它等价于 params 中心），
                            // 否则「旋转前 / 旋转后」的漂移回归会拿 0 当基线。
                            let (rot, cx, cy, sx, sy, sw, sh, has_t) =
                                match layer.xform().as_ref() {
                                    Some(t) => (
                                        t.rotation,
                                        t.center.0,
                                        t.center.1,
                                        t.scale.0,
                                        t.scale.1,
                                        t.source.width(),
                                        t.source.height(),
                                        true,
                                    ),
                                    None => (
                                        0.0,
                                        layer.offset().0 as f64 + layer.img().width() as f64 / 2.0,
                                        layer.offset().1 as f64 + layer.img().height() as f64 / 2.0,
                                        1.0,
                                        1.0,
                                        layer.img().width(),
                                        layer.img().height(),
                                        false,
                                    ),
                                };
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"layer-info\",\"index\":{ix},\
                                 \"w\":{},\"h\":{},\"ox\":{},\"oy\":{},\"history\":{},\
                                 \"rot\":{rot:.4},\"cx\":{cx:.3},\"cy\":{cy:.3},\
                                 \"sx\":{sx:.6},\"sy\":{sy:.6},\"sw\":{sw},\"sh\":{sh},\
                                 \"params\":{has_t}}}",
                                layer.img().width(),
                                layer.img().height(),
                                layer.offset().0,
                                layer.offset().1,
                                session.doc.history_len()
                            );
                        }
                    }
                }
                // `layer-alpha:index` —— 图层 alpha 总和 / 不透明像素数。
                // 验证「选区擦除到底挖的哪一层」：擦图层时总和会掉，擦背景
                // 时图层总和不变。
                other if other.starts_with("layer-alpha:") => {
                    let n = parse_nums(other);
                    let ix = n.first().copied().unwrap_or(0.0) as i32;
                    let guard = self.session.borrow();
                    if let Some(session) = guard.as_ref() {
                        if let Some(layer) = session.doc.layers.get(ix.max(0) as usize) {
                            let mut sum: u64 = 0;
                            let mut opaque: u64 = 0;
                            for px in layer.img().pixels() {
                                sum += px.0[3] as u64;
                                if px.0[3] > 0 {
                                    opaque += 1;
                                }
                            }
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"layer-alpha\",\"index\":{ix},\
                                 \"sum\":{sum},\"opaque\":{opaque}}}"
                            );
                        }
                    }
                }
                // ---- 图层命令（P1）---
                // 每个 op 都走 QML 按钮点下去的同一条桥方法，所以这里能跑通
                // 就说明面板上的按钮也能跑通。
                "layer-new" => self.as_mut().new_layer(),
                "layer-dup" => self.as_mut().duplicate_selected_layer(),
                "layer-merge-down" => self.as_mut().merge_selected_down(),
                // `move-group:index,group`（group=0 移到顶层）—— 拖入拖出组。
                other if other.starts_with("move-group:") => {
                    let body = other.trim_start_matches("move-group:");
                    let mut it = body.split(',');
                    let ix = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    let gid = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    self.as_mut().move_layer_to_group(ix, gid);
                }
                // `z-move:from,to` —— 模拟面板拖动的 reorder_layer 落点
                // （remove+insert，to 即最终文档索引），验证两步组合。
                other if other.starts_with("z-move:") => {
                    let body = other.trim_start_matches("z-move:");
                    let mut it = body.split(',');
                    let from = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    let to = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    self.as_mut().reorder_layer(from, to);
                }
                // `group-z:gid,anchor,0|1` —— 模拟组块拖动排序落点。
                other if other.starts_with("group-z:") => {
                    let body = other.trim_start_matches("group-z:");
                    let mut it = body.split(',');
                    let gid = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let anchor = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    let above = it.next().map(|v| v.trim() != "0").unwrap_or(false);
                    self.as_mut().move_group_z(gid, anchor, above);
                }
                // `lmove-at:index,gid,z` —— 模拟面板跨组拖层的一步式落位
                // （归组 + MoveLayer 单条历史）；z=-1 = 只归组。
                other if other.starts_with("lmove-at:") => {
                    let body = other.trim_start_matches("lmove-at:");
                    let mut it = body.split(',');
                    let ix = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    let gid = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let z = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    self.as_mut().move_layer_to_group_at(ix, gid, z);
                }
                // `gmove-at:gid,target,anchor,0|1` —— 模拟面板拖组跨容器的
                // 一步式落位（归组 + ReorderLayers 单条历史）；
                // target=-1 = 只排序，anchor<=0 = 只归组。
                other if other.starts_with("gmove-at:") => {
                    let body = other.trim_start_matches("gmove-at:");
                    let mut it = body.split(',');
                    let gid = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let target = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    let anchor = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    let above = it.next().map(|v| v.trim() != "0").unwrap_or(false);
                    self.as_mut().move_group_to_group_at(gid, target, anchor, above);
                }
                // `hit-alpha:index,x,y` —— 画布点选命中测试（含蒙版）。
                other if other.starts_with("hit-alpha:") => {
                    let body = other.trim_start_matches("hit-alpha:");
                    let mut it = body.split(',');
                    let ix = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    let x = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let y = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let a = self.as_mut().layer_hit_alpha(ix, x, y);
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"hit-alpha\",\"index\":{ix},\
                         \"x\":{x},\"y\":{y},\"alpha\":{a}}}"
                    );
                }
                // 混合模式（P0）：`blend:index,mode`；index=-1 表示主选中层。
                other if other.starts_with("blend:") => {
                    let body = other.trim_start_matches("blend:");
                    let mut it = body.split(',');
                    let ix = it.next().and_then(|v| v.parse().ok()).unwrap_or(-1);
                    let mode = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    self.as_mut().set_layer_blend_mode(ix, mode);
                }
                // `group-blend:id,mode` / `group-opacity:id,0..1` / `group-pass:id,0|1`
                other if other.starts_with("group-blend:") => {
                    let body = other.trim_start_matches("group-blend:");
                    let mut it = body.split(',');
                    let id = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let mode = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    self.as_mut().set_group_blend_mode(id, mode);
                }
                other if other.starts_with("group-opacity:") => {
                    let body = other.trim_start_matches("group-opacity:");
                    let mut it = body.split(',');
                    let id = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let v = it.next().and_then(|v| v.parse().ok()).unwrap_or(1.0);
                    self.as_mut().set_group_opacity(id, v);
                }
                other if other.starts_with("group-pass:") => {
                    let body = other.trim_start_matches("group-pass:");
                    let mut it = body.split(',');
                    let id = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    let on = it.next().map(|v| v == "1" || v == "true").unwrap_or(true);
                    self.as_mut().set_group_pass_through(id, on);
                }
                // 合并选中的多个图层（面板上的「合并图层」按钮）。
                "layer-merge" => self.as_mut().merge_selected_layers(),
                "merge-visible" => self.as_mut().merge_visible_layers(),
                "flatten" => self.as_mut().flatten_layers(),
                "rasterize" => self.as_mut().rasterize_selected_mark(),
                "layers-delete" => self.as_mut().delete_selected_layers(),
                // `multi-select:1,2,3` —— 直接摆一组下标当多选集合。
                other if other.starts_with("multi-select:") => {
                    let idx: Vec<i32> = other
                        .trim_start_matches("multi-select:")
                        .split(',')
                        .filter_map(|p| p.trim().parse().ok())
                        .collect();
                    if let Some(&primary) = idx.last() {
                        self.as_mut().select_layer(primary);
                        for &i in &idx[..idx.len() - 1] {
                            self.as_mut().select_layer_ex(i, 1);
                        }
                    }
                }
                // `select-mode:i,mode` —— 走 `select_layer_ex`（0 单选 / 1 切换
                // / 2 连选 / 3 并进多选并设为主选中层）。画布 Ctrl+点用的是
                // 3 + 松手补 1，探针要能复现这条路径。
                other if other.starts_with("select-mode:") => {
                    let body = other.trim_start_matches("select-mode:");
                    let mut it = body.split(',');
                    let ix: i32 = it.next().and_then(|p| p.trim().parse().ok()).unwrap_or(-1);
                    let mode: i32 = it.next().and_then(|p| p.trim().parse().ok()).unwrap_or(0);
                    self.as_mut().select_layer_ex(ix, mode);
                }
                // `select-all-layers` —— 全选普通图层（不含背景）。
                "select-all-layers" => self.as_mut().select_all_layers(),
                // `lock:i,0|1` —— 直接设定某层锁定（验证批量删除的跳过提示）。
                other if other.starts_with("lock:") => {
                    let body = other.trim_start_matches("lock:");
                    let mut it = body.split(',');
                    let ix: i32 = it.next().and_then(|p| p.trim().parse().ok()).unwrap_or(-1);
                    let on = it.next().map(|p| p.trim() != "0").unwrap_or(true);
                    if ix >= 0 {
                        self.as_mut().set_layer_locked(ix, on);
                    }
                }
                // `delete-group:<gid>` —— 删除分组（含子组与成员，一条历史）。
                other if other.starts_with("delete-group:") => {
                    if let Ok(gid) = other
                        .trim_start_matches("delete-group:")
                        .trim()
                        .parse::<i32>()
                    {
                        self.as_mut().delete_group(gid);
                    }
                }
                // `layers-move:<delta>` —— 选中层整体上移(+1)/下移(-1)。
                other if other.starts_with("layers-move:") => {
                    if let Ok(d) = other
                        .trim_start_matches("layers-move:")
                        .trim()
                        .parse::<i32>()
                    {
                        self.as_mut().move_selected_layers(d);
                    }
                }
                // `layers-edge:1|0` —— 选中层整体置顶 / 置底。
                other if other.starts_with("layers-edge:") => {
                    let to_top = other.trim_start_matches("layers-edge:").trim() != "0";
                    self.as_mut().move_selected_layers_to_edge(to_top);
                }
                // `align:left|hcenter|right|top|vcenter|bottom`
                other if other.starts_with("align:") => {
                    let edge = other.trim_start_matches("align:").trim().to_string();
                    self.as_mut()
                        .align_selected_layers(&QString::from(edge.as_str()));
                }
                // `distribute:h|v`
                other if other.starts_with("distribute:") => {
                    let axis = other.trim_start_matches("distribute:").trim().to_string();
                    self.as_mut()
                        .distribute_selected_layers(&QString::from(axis.as_str()));
                }
                // `layers-visible:0|1`
                other if other.starts_with("layers-visible:") => {
                    let on = other.trim_start_matches("layers-visible:").trim() != "0";
                    self.as_mut().set_selected_layers_visible(on);
                }
                // `layers-dump` —— 把 `layers_json()` 原样打出来（面板看到
                // 的就是这一份）。图层重构后验 z 序 / 背景行 / 多选缓存都
                // 靠它，别再靠截图猜。
                "layers-dump" => {
                    let json = {
                        let guard = self.session.borrow();
                        guard
                            .as_ref()
                            .map(|s| s.layers_json())
                            .unwrap_or_else(|| "[]".to_string())
                    };
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"layers-dump\",\"layers\":{json}}}"
                    );
                }
                // `state-hash:<tag>` —— 无副作用的状态指纹：图层 JSON + 分组 JSON
                // + 合成像素。撤销/重做回归用它做比特级比较（同一进程内可比）。
                other if other.starts_with("state-hash:") => {
                    let tag = other.trim_start_matches("state-hash:").trim().to_string();
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    let mut ok = false;
                    {
                        let guard = self.session.borrow();
                        if let Some(session) = guard.as_ref() {
                            session.layers_json().hash(&mut hasher);
                            session.groups_json().hash(&mut hasher);
                            let flat = session.doc.flatten();
                            flat.as_raw().hash(&mut hasher);
                            let (w, h) = flat.dimensions();
                            w.hash(&mut hasher);
                            h.hash(&mut hasher);
                            ok = true;
                        }
                    }
                    if ok {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"state-hash\",\"tag\":\"{tag}\",\"hash\":\"{:016x}\"}}",
                            hasher.finish()
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"state-hash\",\"tag\":\"{tag}\",\"hash\":\"none\"}}"
                        );
                    }
                }
                // `layer-sel-dump` —— 多选集合（稳定 id + 下标 + 主选中层）。
                // `layers-dump` 只看得到图层表，看不到「选了哪几行」。
                // ★别叫 `sel-dump`：那个名字已经被「像素选区状态」占了。
                "layer-sel-dump" => {
                    let ids = self.layer_selection_ids().to_string();
                    let primary = *self.selected_layer();
                    let count = *self.selected_layer_count();
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"layer-sel-dump\",\"ids\":{ids},\
                         \"primary\":{primary},\"count\":{count}}}"
                    );
                }
                // ---- 图层分组（普通编辑模式与 PSD 分层态共用）----
                "layer-group" => {
                    let ok = self.as_mut().group_selected_layers();
                    println!("{{\"phase\":\"ui\",\"event\":\"script-group\",\"ok\":{ok}}}");
                }
                "layer-ungroup" => {
                    let ok = self.as_mut().ungroup_selected_layers();
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"script-ungroup\",\"ok\":{ok}}}"
                    );
                }
                // `group-collapse:1,0|1`
                other if other.starts_with("group-collapse:") => {
                    let body = other.trim_start_matches("group-collapse:");
                    let mut it = body.split(',');
                    let id: i32 = it.next().and_then(|p| p.trim().parse().ok()).unwrap_or(0);
                    let on = it.next().map(|p| p.trim() != "0").unwrap_or(false);
                    self.as_mut().set_group_collapsed(id, on);
                }
                // `group-visible:1,0|1`
                other if other.starts_with("group-visible:") => {
                    let body = other.trim_start_matches("group-visible:");
                    let mut it = body.split(',');
                    let id: i32 = it.next().and_then(|p| p.trim().parse().ok()).unwrap_or(0);
                    let on = it.next().map(|p| p.trim() != "0").unwrap_or(false);
                    self.as_mut().set_group_visible(id, on);
                }
                // `group-move:1,2` —— 组 1 移进组 2；target=0 移回顶层。
                other if other.starts_with("group-move:") => {
                    let body = other.trim_start_matches("group-move:");
                    let mut it = body.split(',');
                    let id: i32 = it.next().and_then(|p| p.trim().parse().ok()).unwrap_or(0);
                    let t: i32 = it.next().and_then(|p| p.trim().parse().ok()).unwrap_or(0);
                    self.as_mut().move_group_to_group(id, t);
                }
                // `group-select:1[,add|toggle|range]` —— add / toggle = Ctrl
                // 语义（整组已在选择里则取消），range = Shift 连选。
                other if other.starts_with("group-select:") => {
                    let body = other.trim_start_matches("group-select:");
                    let mut parts = body.split(',');
                    let id: i32 = parts.next().unwrap_or("0").trim().parse().unwrap_or(0);
                    let mode: i32 = match parts.next().map(|s| s.trim()).unwrap_or("") {
                        "add" | "toggle" | "1" => super::layer_cmds::SEL_TOGGLE,
                        "range" | "2" => super::layer_cmds::SEL_RANGE,
                        _ => 0,
                    };
                    self.as_mut().select_group(id, mode);
                }
                // `group-rename:1:新名字`
                other if other.starts_with("group-rename:") => {
                    let body = other.trim_start_matches("group-rename:");
                    if let Some((id, name)) = body.split_once(':') {
                        let id: i32 = id.trim().parse().unwrap_or(0);
                        self.as_mut()
                            .rename_group(id, &QString::from(name.trim()));
                    }
                }
                // `groups-dump` —— 分组元数据（id / 折叠 / 成员 id）。
                "groups-dump" => {
                    let json = {
                        let guard = self.session.borrow();
                        guard
                            .as_ref()
                            .map(|s| s.groups_json())
                            .unwrap_or_else(|| "[]".to_string())
                    };
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"groups-dump\",\"groups\":{json}}}"
                    );
                }
                // `fx-dump` —— 组样式透传诊断：每个组的 raw_style 字节数与
                // 影子层（synthetic）数量/可见性，排查 lfxs 为什么没写回。
                "fx-dump" => {
                    let guard = self.session.borrow();
                    if let Some(s) = guard.as_ref() {
                        let mut rows = Vec::new();
                        for g in &s.doc.groups {
                            let shadows: Vec<String> = s
                                .doc
                                .layers
                                .iter()
                                .filter(|l| l.synthetic && l.group == Some(g.id))
                                .map(|l| {
                                    let n = l.name.replace('\\', "\\\\").replace('"', "");
                                    // ★Rust 里 "\\\"" 是字面量 `\"` —— 拼进外层
                                    // JSON 模板会变成非法的 `[\"...\"]`（字符串
                                    // 外的转义）。影子项就是普通 JSON 字符串，
                                    // 直接用裸引号。
                                    format!("\"{}:v={}\"", n, l.visible)
                                })
                                .collect();
                            let gname = g.name.replace('\\', "\\\\").replace('"', "");
                            rows.push(format!(
                                "{{\"gid\":{},\"n\":\"{}\",\"raw\":{},\"shadows\":[{}]}}",
                                g.id,
                                gname,
                                g.raw_style.as_ref().map(|b| b.len()).unwrap_or(0),
                                shadows.join(",")
                            ));
                        }
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"fx-dump\",\"groups\":[{}]}}",
                            rows.join(",")
                        );
                    }
                }
                // `layer-dump:index:path` —— 把图层位图原样存成 PNG。
                // 诊断「拖动帧里图层那一块是空的」时，先确认图层位图本身有
                // 没有内容（别把「合成没画」当成「位图透明」）。
                other if other.starts_with("layer-dump:") => {
                    let body = other.trim_start_matches("layer-dump:");
                    if let Some((ix, path)) = body.split_once(':') {
                        let ix: usize = ix.trim().parse().unwrap_or(0);
                        let guard = self.session.borrow();
                        if let Some(session) = guard.as_ref() {
                            if let Some(layer) = session.doc.layers.get(ix) {
                                let ok = layer.img().save(path.trim()).is_ok();
                                println!(
                                    "{{\"phase\":\"ui\",\"event\":\"layer-dump\",\"index\":{ix},\
                                     \"ok\":{ok},\"w\":{},\"h\":{}}}",
                                    layer.img().width(),
                                    layer.img().height()
                                );
                            }
                        }
                    }
                }
                // `snap-dump:path` —— 存缩放手势起手快照（live 合成用的那张）。
                other if other.starts_with("snap-dump:") => {
                    let path = other.trim_start_matches("snap-dump:").trim().to_string();
                    let guard = self.session.borrow();
                    if let Some(session) = guard.as_ref() {
                        let snap = match &session.transform {
                            Some(crate::bridge::session::TransformSession::Scale(ls)) => {
                                Some(&ls.snapshot)
                            }
                            _ => None,
                        };
                        match snap {
                            Some(img) => {
                                let ok = img.save(&path).is_ok();
                                println!(
                                    "{{\"phase\":\"ui\",\"event\":\"snap-dump\",\"ok\":{ok},\
                                     \"w\":{},\"h\":{}}}",
                                    img.width(),
                                    img.height()
                                );
                            }
                            None => println!(
                                "{{\"phase\":\"ui\",\"event\":\"snap-dump\",\"ok\":false,\
                                 \"reason\":\"no-live-scale\"}}"
                            ),
                        }
                    }
                }
                // `rotate-drag:index,deg1,deg2,...` —— **一次** begin + 多次
                // update，模拟「按住旋柄持续旋转」。每帧都会落一张预览 BMP，
                // 供 `probe_rotate_jitter.py` 逐帧比内容中心：中心必须单调
                // （不来回跳），否则就是每帧重算转轴导致的抖动。
                other if other.starts_with("rotate-drag:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        let ix = n[0] as i32;
                        self.as_mut().rotate_layer_begin(ix, true);
                        for deg in &n[1..] {
                            self.as_mut().rotate_layer_update(*deg, true, 0);
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"rotate-drag\",\"degrees\":{deg:.2}}}"
                            );
                        }
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                // `rotate-snap:index,degrees[,mods]` —— 带修饰键位跑一轮完整的
                // 旋转（begin → update → finish），打印落定后的角度。用来回归
                // 「Shift 硬吸 15°」与「交互手柄的角度磁吸（0x1000_0000）」：
                // mods 传 0 时必须原样落定（脚本 / 数值面板要能摆任意角度）。
                other if other.starts_with("rotate-snap:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        let ix = n[0] as i32;
                        let deg = n[1];
                        let mods = n.get(2).copied().unwrap_or(0.0) as i32;
                        let base = self.as_mut().rotate_layer_begin(ix, true);
                        self.as_mut().rotate_layer_update(deg, true, mods);
                        let settle = rotate_settle_json(deg, true);
                        self.as_mut().transform_end(
                            true, mods, QString::from(settle.as_str()),
                        );
                        let rot = {
                            let guard = self.session.borrow();
                            guard
                                .as_ref()
                                .and_then(|s| s.doc.layers.get(ix.max(0) as usize))
                                .and_then(|l| l.xform())
                                .map(|t| t.rotation)
                                .unwrap_or(0.0)
                        };
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"rotate-snap\",\"base\":{base:.3},\
                             \"in\":{deg:.3},\"mods\":{mods},\"rot\":{rot:.3}}}"
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                // `rotate-hold:index,degrees[,expand]` —— 只 begin + update，
                // **不 finish**：把拖动中的那一帧留在屏幕上，用来截图核对
                // 「拖动中的内容位置」和松手后是否一致（以前预览用的是锚点的
                // offset，拖动时内容停在旧位置，松手才跳进框里）。
                other if other.starts_with("rotate-hold:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        let (ix, deg) = (n[0] as i32, n[1]);
                        let expand = n.get(2).copied().unwrap_or(1.0) > 0.5;
                        let base = self.as_mut().rotate_layer_begin(ix, true);
                        self.as_mut().rotate_layer_update(deg, expand, 0);
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"rotate-hold\",\"base\":{base:.2},\
                             \"degrees\":{deg:.2}}}"
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                // `rotate-handle:index,degrees[,expand]` —— 模拟拖一次画布旋柄
                // （begin keep_session → update → finish apply）。连写两条就等于
                // 用户来回拖两次，用来验证「不会越拖越糊」。
                other if other.starts_with("rotate-handle:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        let (ix, deg) = (n[0] as i32, n[1]);
                        let expand = n.get(2).copied().unwrap_or(1.0) > 0.5;
                        // P1-A：第 4 参 = 修饰键位掩码（Shift 15° 吸角）。
                        let mods = n.get(3).copied().unwrap_or(0.0) as i32;
                        self.as_mut().rotate_layer_begin(ix, true);
                        self.as_mut().rotate_layer_update(deg, expand, mods);
                        let settle = rotate_settle_json(deg, expand);
                        self.as_mut().transform_end(
                            true, mods, QString::from(settle.as_str()),
                        );
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"rotate-handle\",\"degrees\":{deg:.2}}}"
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                // `rotate-layer:index,degrees[,expand]`
                other if other.starts_with("rotate-layer:") => {
                    let n = parse_nums(other);
                    if n.len() >= 2 {
                        self.as_mut().rotate_layer_angle(
                            n[0] as i32,
                            n[1],
                            n.get(2).copied().unwrap_or(1.0) > 0.5,
                        );
                    } else {
                        println!(
                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                        )
                    }
                }
                other => match other
                    .strip_prefix("copy:")
                    .or_else(|| other.strip_prefix("cut:"))
                    .or_else(|| other.strip_prefix("erase:"))
                {
                    Some(spec) => {
                        let nums: Vec<i32> = spec
                            .split(',')
                            .map(str::trim)
                            .filter_map(|s| s.parse().ok())
                            .collect();
                        if nums.len() != 4 {
                            println!(
                                "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                            );
                        } else {
                            // 旧脚本形式把矩形当选区：先落一个矩形选区再执行。
                            self.as_mut().sel_set_rect(
                                nums[0] as f64,
                                nums[1] as f64,
                                (nums[0] + nums[2]) as f64,
                                (nums[1] + nums[3]) as f64,
                                0,
                            );
                            if other.starts_with("copy:") {
                                self.as_mut().copy_selection_pixels();
                            } else if other.starts_with("cut:") {
                                self.as_mut().cut_selection_pixels();
                            } else {
                                self.as_mut().erase_selection_pixels();
                            }
                        }
                    }
                    None => match other.strip_prefix("extract:") {
                        Some(spec) => {
                            let nums: Vec<i32> = spec
                                .split(',')
                                .map(str::trim)
                                .filter_map(|s| s.parse().ok())
                                .collect();
                            if nums.len() == 4 {
                                self.as_mut().sel_set_rect(
                                    nums[0] as f64,
                                    nums[1] as f64,
                                    (nums[0] + nums[2]) as f64,
                                    (nums[1] + nums[3]) as f64,
                                    0,
                                );
                                self.as_mut().extract_selection()
                            } else {
                                println!(
                                    "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                                )
                            }
                        }
                        None => match other.strip_prefix("select-layer:") {
                            Some(spec) => match spec.trim().parse::<i32>() {
                                Ok(n) => self.as_mut().select_layer(n),
                                Err(_) => println!(
                                    "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                                ),
                            },
                            None => match other.strip_prefix("translate-selected:") {
                                Some(spec) => {
                                    let nums: Vec<i32> = spec
                                        .split(',')
                                        .map(str::trim)
                                        .filter_map(|s| s.parse().ok())
                                        .collect();
                                    if nums.len() == 2 {
                                        self.as_mut().translate_selected(nums[0], nums[1])
                                    } else {
                                        println!(
                                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                                        )
                                    }
                                }
                                None => match other.strip_prefix("crop:") {
                                    Some(spec) => {
                                        let nums: Vec<i32> = spec
                                            .split(',')
                                            .map(str::trim)
                                            .filter_map(|s| s.parse().ok())
                                            .collect();
                                        if nums.len() == 4 {
                                            self.as_mut()
                                                .crop_to(nums[0], nums[1], nums[2], nums[3])
                                        } else {
                                            println!(
                                                "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                                            )
                                        }
                                    }
                                    _ => match other.strip_prefix("resize:") {
                                        Some(spec) => {
                                            let nums: Vec<i32> = spec
                                                .split(',')
                                                .map(str::trim)
                                                .filter_map(|s| s.parse().ok())
                                                .collect();
                                            if nums.len() == 2 {
                                                self.as_mut().resize_to(nums[0], nums[1])
                                            } else {
                                                println!(
                                                    "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                                                )
                                            }
                                        }
                                        None => println!(
                                            "{{\"phase\":\"ui\",\"event\":\"script-unknown\",\"op\":\"{other}\"}}"
                                        ),
                                    },
                                },
                            },
                        },
                    },
                },
            }
        }
        println!(
                "{{\"phase\":\"ui\",\"event\":\"script-done\",\"width\":{},\"height\":{},\"display\":\"{}x{}\",\"zoom\":{},\"undo\":{},\"redo\":{},\"layers\":{},\"selected_layer\":{},\"status\":\"{}\"}}",
                self.image_width(),
                self.image_height(),
                self.display_width(),
                self.display_height(),
                self.zoom_percent(),
                self.can_undo(),
                self.can_redo(),
                self.layer_count(),
                self.selected_layer(),
                self.status(),
            );
    }
}

/// `"sel-rect:1,2,3,4@2"` → `("sel-rect:1,2,3,4", 2)`. The `@mode` suffix
/// carries the PS-style combine mode (0 replace / 1 add / 2 subtract /
/// 3 intersect) without colliding with the `,`-separated coordinates.
fn split_mode(op: &str) -> (&str, i32) {
    match op.split_once('@') {
        Some((body, mode)) => (body, mode.trim().parse().unwrap_or(0)),
        None => (op, 0),
    }
}

/// Numbers after the first `:` of a script op.
fn parse_nums(op: &str) -> Vec<f64> {
    op.split_once(':')
        .map(|(_, rest)| {
            rest.split(',')
                .map(str::trim)
                .filter_map(|s| s.parse::<f64>().ok())
                .collect()
        })
        .unwrap_or_default()
}
