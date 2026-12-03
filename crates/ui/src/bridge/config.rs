// config 相关项。所有项标 pub(in crate::bridge)，mod.rs 再导出。
use super::*;

/// User preferences persisted across runs (plain key=value file under
/// %APPDATA%/ImageEdit so no extra dependency is needed).
pub(in crate::bridge) struct AppConfig {
    /// B6：配置格式版本。当前只写不读（旧文件没有该键 → load 用默认值 1），
    /// 为将来格式迁移留显式锚点；磁盘仍是 key=value，兼容旧文件。
    pub(in crate::bridge) config_version: u32,
    pub(in crate::bridge) checker_light: String,
    pub(in crate::bridge) checker_dark: String,
    pub(in crate::bridge) open_in_new_window: bool,
    /// Save quality (1-100). Lossy formats (JPEG/WebP) use it directly;
    /// lossless PNG maps it to the compression effort (< 50 = max
    /// compression / smallest file).
    pub(in crate::bridge) save_quality: u8,
    /// Ruler Y direction: `false` = origin top-left (screen order),
    /// `true` = origin bottom-left (Y grows upward).
    pub(in crate::bridge) ruler_bottom_up: bool,
    /// Downsampling-first open cap for the longest edge. `0` disables it and
    /// keeps the original resolution (files above 300 MP are still rejected).
    pub(in crate::bridge) max_dimension: i32,
    /// Last used selection parameters (border / smooth / feather). A newly
    /// drawn selection inherits them, so the user does not have to retype the
    /// same numbers on every fresh marquee.
    pub(in crate::bridge) sel_border: u32,
    pub(in crate::bridge) sel_smooth: u32,
    pub(in crate::bridge) sel_feather: u32,
    /// Last used selection tool: "rect" / "ellipse" / "lasso" / "polygon" /
    /// "wand".
    pub(in crate::bridge) sel_tool: String,
    /// 魔术棒参数，原样存 `容差,连续,取样全部图层`（如 "32,1,0"）。
    pub(in crate::bridge) sel_wand: String,
    /// 快速选择参数，原样存 `笔刷半径,容差,扩散,取样全部图层,自动增强`
    /// （如 "24,40,160,1,1"）。对齐 PS 选项栏的两项开关。
    pub(in crate::bridge) sel_quick: String,
    /// 修复 / 油漆工具的参数，`|` 分隔：
    /// `工具|笔刷|硬度|间距|强度|扩散|容差|连续|不透明|径向|反向|渐变不透明`
    /// （如 "none|40|70|20|100|2|32|1|100|0|0|100"）。
    pub(in crate::bridge) paint_spec: String,
    // ---- P0-4 智能参考线 / P0-5 数值面板（settings.ini 跨启动记忆）----
    /// D7/D13：数值面板首次默认隐藏，按钮切换后记住上次显示状态。
    pub(in crate::bridge) transform_panel_visible: bool,
    /// D16：只控制提示线绘制，不影响吸附求解。
    pub(in crate::bridge) show_guides: bool,
    /// D16：关闭时求解直接短路，不吸附也不画线。
    pub(in crate::bridge) snap_enabled: bool,
    /// 图层面板鼠标滚轮速度倍率（默认 2.0 = 原速两倍）。
    pub(in crate::bridge) layer_scroll_speed: f32,
    /// 图层列表行样式：`false` = 大号版（44px，缩略图 + 副信息，默认）、
    /// `true` = 精简版（22px 窄行，PS 风格）。
    pub(in crate::bridge) layer_compact: bool,
}

impl AppConfig {
    pub(in crate::bridge) fn path() -> Option<PathBuf> {
        std::env::var_os("APPDATA")
            .map(|root| PathBuf::from(root).join("ImageEdit").join("settings.ini"))
    }

    pub(in crate::bridge) fn load() -> Self {
        let mut cfg = Self::default();
        if let Some(path) = Self::path() {
            if let Ok(text) = std::fs::read_to_string(path) {
                for line in text.lines() {
                    let (key, value) = match line.split_once('=') {
                        Some((k, v)) => (k.trim(), v.trim()),
                        None => continue,
                    };
                    match key {
                        "checker_light" if !value.is_empty() => {
                            cfg.checker_light = value.to_string()
                        }
                        "checker_dark" if !value.is_empty() => cfg.checker_dark = value.to_string(),
                        "open_in_new_window" => cfg.open_in_new_window = value == "true",
                        "ruler_bottom_up" => cfg.ruler_bottom_up = value == "true",
                        "save_quality" => {
                            if let Ok(q) = value.parse::<u8>() {
                                cfg.save_quality = q.clamp(1, 100);
                            }
                        }
                        "max_dimension" => {
                            if let Ok(d) = value.parse::<i32>() {
                                cfg.max_dimension = d.max(0);
                            }
                        }
                        "sel_border" => {
                            if let Ok(v) = value.parse::<u32>() {
                                cfg.sel_border = v.min(400);
                            }
                        }
                        "sel_smooth" => {
                            if let Ok(v) = value.parse::<u32>() {
                                cfg.sel_smooth = v.min(400);
                            }
                        }
                        "sel_feather" => {
                            if let Ok(v) = value.parse::<u32>() {
                                cfg.sel_feather = v.min(250);
                            }
                        }
                        "sel_tool" => match value {
                            "rect" | "ellipse" | "lasso" | "polygon" | "wand" | "quick" => {
                                cfg.sel_tool = value.to_string()
                            }
                            _ => {}
                        },
                        "sel_wand" => {
                            if let Some(v) = normalize_wand(value) {
                                cfg.sel_wand = v;
                            }
                        }
                        "sel_quick" => {
                            if let Some(v) = normalize_quick(value) {
                                cfg.sel_quick = v;
                            }
                        }
                        "paint_spec" if !value.is_empty() => cfg.paint_spec = value.to_string(),
                        "transform_panel_visible" => cfg.transform_panel_visible = value == "true",
                        "show_guides" => cfg.show_guides = value != "false",
                        "snap_enabled" => cfg.snap_enabled = value != "false",
                        "layer_scroll_speed" => {
                            if let Ok(v) = value.parse::<f32>() {
                                if v.is_finite() {
                                    cfg.layer_scroll_speed = v.clamp(0.25, 8.0);
                                }
                            }
                        }
                        "layer_compact" => cfg.layer_compact = value == "true",
                        _ => {}
                    }
                }
            }
        }
        cfg
    }

    pub(in crate::bridge) fn save(&self) {
        if let Some(path) = Self::path() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let text = format!(
                "checker_light={}\nchecker_dark={}\nopen_in_new_window={}\nsave_quality={}\nruler_bottom_up={}\nmax_dimension={}\nsel_border={}\nsel_smooth={}\nsel_feather={}\nsel_tool={}\nsel_wand={}\nsel_quick={}\npaint_spec={}\ntransform_panel_visible={}\nshow_guides={}\nsnap_enabled={}\nlayer_scroll_speed={}\nlayer_compact={}\nconfig_version={}\n",
                self.checker_light,
                self.checker_dark,
                self.open_in_new_window,
                self.save_quality,
                self.ruler_bottom_up,
                self.max_dimension,
                self.sel_border,
                self.sel_smooth,
                self.sel_feather,
                self.sel_tool,
                self.sel_wand,
                self.sel_quick,
                self.paint_spec,
                self.transform_panel_visible,
                self.show_guides,
                self.snap_enabled,
                self.layer_scroll_speed,
                self.layer_compact,
                self.config_version
            );
            let _ = std::fs::write(path, text);
        }
    }
}

/// B6：把配置里的逗号分隔参数收进类型化结构。磁盘格式与字段顺序保持逐字
/// 不变（QML 直接解析这些字符串），这里只替代散落的 `split(',').nth(i)`。
fn parse_flag(s: &str) -> bool {
    s == "1" || s.eq_ignore_ascii_case("true")
}

fn flag_num(v: bool) -> i32 {
    if v {
        1
    } else {
        0
    }
}

/// 魔术棒参数：`容差,连续,取样全部图层`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::bridge) struct WandParams {
    pub(in crate::bridge) tolerance: i32,
    pub(in crate::bridge) contiguous: bool,
    pub(in crate::bridge) sample_all: bool,
}

impl WandParams {
    pub(in crate::bridge) fn parse(spec: &str) -> Option<Self> {
        let mut it = spec.split(',');
        let tolerance: i32 = it.next()?.trim().parse().ok()?;
        let contiguous = parse_flag(it.next().unwrap_or("1").trim());
        let sample_all = parse_flag(it.next().unwrap_or("1").trim());
        Some(Self {
            tolerance: tolerance.clamp(0, 255),
            contiguous,
            sample_all,
        })
    }

    pub(in crate::bridge) fn to_spec(self) -> String {
        format!(
            "{},{},{}",
            self.tolerance,
            flag_num(self.contiguous),
            flag_num(self.sample_all)
        )
    }
}

/// 快速选择参数：`笔刷半径,容差,扩散,取样全部图层,自动增强`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::bridge) struct QuickParams {
    pub(in crate::bridge) radius: i32,
    pub(in crate::bridge) tolerance: i32,
    pub(in crate::bridge) grow: i32,
    pub(in crate::bridge) sample_all: bool,
    pub(in crate::bridge) auto_enhance: bool,
}

impl QuickParams {
    pub(in crate::bridge) fn parse(spec: &str) -> Option<Self> {
        let mut it = spec.split(',');
        let radius: i32 = it.next()?.trim().parse().ok()?;
        let tolerance: i32 = it.next().unwrap_or("40").trim().parse().ok()?;
        let grow: i32 = it.next().unwrap_or("160").trim().parse().ok()?;
        let sample_all = parse_flag(it.next().unwrap_or("1").trim());
        let auto_enhance = parse_flag(it.next().unwrap_or("1").trim());
        Some(Self {
            radius: radius.clamp(2, 200),
            tolerance: tolerance.clamp(0, 255),
            grow: grow.clamp(0, 1000),
            sample_all,
            auto_enhance,
        })
    }

    pub(in crate::bridge) fn to_spec(self) -> String {
        format!(
            "{},{},{},{},{}",
            self.radius,
            self.tolerance,
            self.grow,
            flag_num(self.sample_all),
            flag_num(self.auto_enhance)
        )
    }
}

/// 旧调用点薄壳：规范化字符串，磁盘格式逐字不变。
pub(in crate::bridge) fn normalize_wand(spec: &str) -> Option<String> {
    WandParams::parse(spec).map(|p| p.to_spec())
}

/// 旧调用点薄壳：规范化字符串，磁盘格式逐字不变。
pub(in crate::bridge) fn normalize_quick(spec: &str) -> Option<String> {
    QuickParams::parse(spec).map(|p| p.to_spec())
}

pub(in crate::bridge) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod typed_param_tests {
    use super::*;

    #[test]
    fn wand_parse_normalizes_flags_and_clamps() {
        // 布尔 flag 接受 1/true，其余为 0；容差钳到 0..255。
        let p = WandParams::parse("999,true,0").unwrap();
        assert_eq!(p.tolerance, 255);
        assert!(p.contiguous);
        assert!(!p.sample_all);
        assert_eq!(p.to_spec(), "255,1,0");
    }

    #[test]
    fn wand_parse_rejects_bad_tolerance() {
        assert!(WandParams::parse("x,1,1").is_none());
        assert!(WandParams::parse("").is_none());
    }

    #[test]
    fn wand_defaults_missing_flags_to_true() {
        let p = WandParams::parse("32").unwrap();
        assert_eq!(p.to_spec(), "32,1,1");
    }

    #[test]
    fn quick_parse_defaults_and_clamps() {
        // 缺项取默认值（40/160/1/1），半径钳到 2..200、扩散钳到 0..1000。
        let p = QuickParams::parse("24").unwrap();
        assert_eq!(p.to_spec(), "24,40,160,1,1");
        let p = QuickParams::parse("999,-5,5000,true,false").unwrap();
        assert_eq!(p.to_spec(), "200,0,1000,1,0");
    }

    #[test]
    fn quick_parse_rejects_bad_radius() {
        assert!(QuickParams::parse("bad,40,160").is_none());
    }

    #[test]
    fn wrappers_preserve_legacy_normalized_format() {
        assert_eq!(normalize_wand("32,1,1").as_deref(), Some("32,1,1"));
        assert_eq!(
            normalize_quick("24,40,160,1,1").as_deref(),
            Some("24,40,160,1,1")
        );
        // 与旧实现逐字一致：true → 1。
        assert_eq!(normalize_wand("10,true,true").as_deref(), Some("10,1,1"));
    }
}
