//! B3 · 工具类型与命中判定（P0-5 / P1-7 根因）。
//!
//! 背景（评估 P0-5）：QML 把工具当字符串（84 处 `selTool === "..."`），
//! 优先级靠 `onPressed` 里的代码顺序，快捷键/工具互斥的历史 bug 反复出现。
//!
//! 本模块定义类型化的 `Tool` / `Modifiers` / `HitAction`，并把「按下画布时
//! 该做什么」写成**纯函数** `resolve_hit(ctx)`：输入位置、修饰键、当前工具、
//! 选区/图层命中结果，输出唯一动作。这样历史工具 bug 可以逐条固化成单测，
//! QML 只需「收集输入 → 调 resolve_hit → 按动作分发」（渐进接入，本步先建
//! 纯函数与测试，不改现有 QML 分发，避免一次性重写 84 处带来的回归风险）。

/// 所有工具身份。与 QML 字符串一一对应（`Tool::from_qml` / `as_qml`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    None,
    Rect,
    Ellipse,
    Lasso,
    Polygon,
    Wand,
    Quick,
    Move,
    Spot,
    Heal,
    Patch,
    Bucket,
    Gradient,
    Brush,
}

impl Tool {
    pub fn from_qml(s: &str) -> Self {
        match s {
            "rect" => Self::Rect,
            "ellipse" => Self::Ellipse,
            "lasso" => Self::Lasso,
            "polygon" => Self::Polygon,
            "wand" => Self::Wand,
            "quick" => Self::Quick,
            "move" => Self::Move,
            "spot" => Self::Spot,
            "heal" => Self::Heal,
            "patch" => Self::Patch,
            "bucket" => Self::Bucket,
            "gradient" => Self::Gradient,
            "brush" => Self::Brush,
            _ => Self::None,
        }
    }

    pub fn as_qml(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Rect => "rect",
            Self::Ellipse => "ellipse",
            Self::Lasso => "lasso",
            Self::Polygon => "polygon",
            Self::Wand => "wand",
            Self::Quick => "quick",
            Self::Move => "move",
            Self::Spot => "spot",
            Self::Heal => "heal",
            Self::Patch => "patch",
            Self::Bucket => "bucket",
            Self::Gradient => "gradient",
            Self::Brush => "brush",
        }
    }

    /// 选区工具（按下拖拽产生选区）。
    pub fn is_selection(self) -> bool {
        matches!(
            self,
            Self::Rect | Self::Ellipse | Self::Lasso | Self::Polygon
        )
    }

    /// 按住即涂的工具（面积涂抹，手柄要让位）。
    pub fn is_brush_like(self) -> bool {
        matches!(self, Self::Wand | Self::Quick)
    }

    /// 修图工具（画笔类，按下开始绘制）。
    pub fn is_paint(self) -> bool {
        matches!(
            self,
            Self::Spot | Self::Heal | Self::Patch | Self::Bucket | Self::Gradient | Self::Brush
        )
    }
}

/// Qt 修饰键位掩码（与 `bridge/ops/transform.rs` 的 QT_* 常量一致）。
pub const MOD_SHIFT: i32 = 0x0200_0000;
pub const MOD_CTRL: i32 = 0x0400_0000;
pub const MOD_ALT: i32 = 0x0800_0000;

/// 纯数据修饰键状态。从位掩码解析一次，后续判定不再碰位运算。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Modifiers {
    pub fn from_bits(bits: i32) -> Self {
        Self {
            shift: bits & MOD_SHIFT != 0,
            ctrl: bits & MOD_CTRL != 0,
            alt: bits & MOD_ALT != 0,
        }
    }
}

/// 按下位置命中了什么。由 QML 的 hit-test 结果填入，resolve_hit 不自己做几何。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HitTarget {
    /// 按在选中图层的缩放手柄上（0=无，1..8 = 八向 role）。
    pub resize_handle: u8,
    /// 按在旋转手柄上。
    pub rotate_handle: bool,
    /// 按在某个图层的内容上（含背景）。
    pub on_layer: bool,
    /// 当前有选区。
    pub has_selection: bool,
    /// 按在选区内部（可拖动选区像素）。
    pub inside_selection: bool,
}

/// 命中后应执行的唯一动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitAction {
    /// 拖动图层（含多选用 Ctrl 切换选中）。
    DragLayer,
    /// 缩放图层手柄（值 = role 1..8）。
    ResizeLayer(u8),
    /// 旋转图层手柄。
    RotateLayer,
    /// 拖动选区内容。
    MoveSelection,
    /// 开始画矩形/椭圆/套索/多边形选区。
    StartSelection,
    /// 按住涂抹（魔棒 / 快速选择）。
    StartBrushSelection,
    /// 开始修图工具。
    StartPaint,
    /// 点空白（清选区 / 取消图层选中）。
    ClickEmpty,
    /// 工具接管（拾色器等模态面板打开时画布点击另作处理）。
    Defer,
}

/// 命中判定的输入上下文。
#[derive(Clone, Copy, Debug)]
pub struct HitContext {
    pub tool: Tool,
    pub mods: Modifiers,
    /// 画布上是否有激活的模态（拾色器 / 文本编辑 / 编辑锁）。
    pub modal: bool,
    pub target: HitTarget,
}

/// 纯函数：把「当前工具 + 修饰键 + 命中结果」解成唯一动作。
///
/// 优先级（固化历史手感）：
/// 1. 模态优先：模态打开时画布点击一律 Defer（避免误触发编辑）。
/// 2. 手柄优先于工具：无论当前选的是什么工具，按到缩放/旋转手柄就变换。
/// 3. Alt 是「从取样点」语义（修图工具），不改变命中，只由工具解析。
/// 4. 选区移动工具（或 Move 工具 + 在选区内）优先于图层拖动。
/// 5. 选区工具 → StartSelection；涂抹工具 → StartBrushSelection；
///    修图工具 → StartPaint。
/// 6. 按住图层 → DragLayer（Ctrl 多选由 QML 在 DragLayer 里处理）。
/// 7. 点空白 → ClickEmpty。
pub fn resolve_hit(ctx: HitContext) -> HitAction {
    if ctx.modal {
        return HitAction::Defer;
    }
    // 手柄优先：变换框压在其它工具之上（历史 bug：切到魔棒后手柄消失，
    // 但按住手柄仍应能缩放/旋转）。
    if ctx.target.resize_handle != 0 {
        return HitAction::ResizeLayer(ctx.target.resize_handle);
    }
    if ctx.target.rotate_handle {
        return HitAction::RotateLayer;
    }
    match ctx.tool {
        Tool::Rect | Tool::Ellipse | Tool::Lasso | Tool::Polygon => HitAction::StartSelection,
        Tool::Wand | Tool::Quick => HitAction::StartBrushSelection,
        Tool::Spot | Tool::Heal | Tool::Patch | Tool::Bucket | Tool::Gradient | Tool::Brush => {
            HitAction::StartPaint
        }
        Tool::Move => {
            if ctx.target.inside_selection {
                HitAction::MoveSelection
            } else if ctx.target.on_layer {
                HitAction::DragLayer
            } else {
                HitAction::ClickEmpty
            }
        }
        Tool::None => {
            if ctx.mods.ctrl && ctx.target.on_layer {
                // Ctrl 多选图层（QML 的 select_layer_ex 两段式）。
                HitAction::DragLayer
            } else if ctx.target.inside_selection {
                HitAction::MoveSelection
            } else if ctx.target.on_layer {
                HitAction::DragLayer
            } else {
                HitAction::ClickEmpty
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(tool: Tool) -> HitContext {
        HitContext {
            tool,
            mods: Modifiers::default(),
            modal: false,
            target: HitTarget::default(),
        }
    }

    // ---- Tool 身份与分类（14 条）-------------------------------------
    #[test]
    fn tool_from_qml_all_values() {
        for s in [
            "rect", "ellipse", "lasso", "polygon", "wand", "quick", "move", "spot", "heal",
            "patch", "bucket", "gradient", "brush",
        ] {
            assert_ne!(Tool::from_qml(s), Tool::None, "{s}");
        }
        assert_eq!(Tool::from_qml("unknown"), Tool::None);
    }

    #[test]
    fn tool_roundtrip_qml() {
        for t in [
            Tool::None,
            Tool::Rect,
            Tool::Ellipse,
            Tool::Lasso,
            Tool::Polygon,
            Tool::Wand,
            Tool::Quick,
            Tool::Move,
            Tool::Spot,
            Tool::Heal,
            Tool::Patch,
            Tool::Bucket,
            Tool::Gradient,
            Tool::Brush,
        ] {
            assert_eq!(Tool::from_qml(t.as_qml()), t);
        }
    }

    #[test]
    fn selection_tools_classified() {
        assert!(Tool::Rect.is_selection());
        assert!(Tool::Ellipse.is_selection());
        assert!(Tool::Lasso.is_selection());
        assert!(Tool::Polygon.is_selection());
        assert!(!Tool::Wand.is_selection());
    }

    #[test]
    fn brush_like_tools_do_not_show_handles() {
        assert!(Tool::Wand.is_brush_like());
        assert!(Tool::Quick.is_brush_like());
        assert!(!Tool::Rect.is_brush_like());
    }

    #[test]
    fn paint_tools_classified() {
        for t in [
            Tool::Spot,
            Tool::Heal,
            Tool::Patch,
            Tool::Bucket,
            Tool::Gradient,
            Tool::Brush,
        ] {
            assert!(t.is_paint(), "{t:?}");
        }
        assert!(!Tool::Move.is_paint());
    }

    #[test]
    fn modifiers_parse_bits() {
        let m = Modifiers::from_bits(MOD_SHIFT | MOD_CTRL | MOD_ALT);
        assert_eq!(
            m,
            Modifiers {
                shift: true,
                ctrl: true,
                alt: true
            }
        );
        assert_eq!(Modifiers::from_bits(0), Modifiers::default());
    }

    // ---- resolve_hit 优先级（16 条）----------------------------------
    #[test]
    fn modal_defers_everything() {
        for tool in [Tool::Rect, Tool::Wand, Tool::Move, Tool::Spot] {
            let mut c = ctx(tool);
            c.modal = true;
            c.target.resize_handle = 5;
            assert_eq!(resolve_hit(c), HitAction::Defer);
        }
    }

    #[test]
    fn resize_handle_wins_over_tool() {
        for tool in [Tool::Rect, Tool::Wand, Tool::Quick, Tool::Spot, Tool::None] {
            let mut c = ctx(tool);
            c.target.resize_handle = 3;
            assert_eq!(resolve_hit(c), HitAction::ResizeLayer(3), "{tool:?}");
        }
    }

    #[test]
    fn rotate_handle_wins_over_tool() {
        for tool in [Tool::Rect, Tool::Lasso, Tool::Move, Tool::Heal] {
            let mut c = ctx(tool);
            c.target.rotate_handle = true;
            assert_eq!(resolve_hit(c), HitAction::RotateLayer, "{tool:?}");
        }
    }

    #[test]
    fn resize_wins_over_rotate() {
        let mut c = ctx(Tool::Rect);
        c.target.resize_handle = 8;
        c.target.rotate_handle = true;
        assert_eq!(resolve_hit(c), HitAction::ResizeLayer(8));
    }

    #[test]
    fn selection_tools_start_selection_even_on_layer() {
        for tool in [Tool::Rect, Tool::Ellipse, Tool::Lasso, Tool::Polygon] {
            let mut c = ctx(tool);
            c.target.on_layer = true;
            assert_eq!(resolve_hit(c), HitAction::StartSelection, "{tool:?}");
        }
    }

    #[test]
    fn brush_selection_tools_ignore_layer_hit() {
        for tool in [Tool::Wand, Tool::Quick] {
            let mut c = ctx(tool);
            c.target.on_layer = true;
            assert_eq!(resolve_hit(c), HitAction::StartBrushSelection, "{tool:?}");
        }
    }

    #[test]
    fn paint_tools_ignore_selection() {
        for tool in [
            Tool::Spot,
            Tool::Heal,
            Tool::Patch,
            Tool::Bucket,
            Tool::Gradient,
            Tool::Brush,
        ] {
            let mut c = ctx(tool);
            c.target.has_selection = true;
            c.target.inside_selection = true;
            assert_eq!(resolve_hit(c), HitAction::StartPaint, "{tool:?}");
        }
    }

    #[test]
    fn move_tool_prefers_selection_over_layer() {
        let mut c = ctx(Tool::Move);
        c.target.on_layer = true;
        c.target.inside_selection = true;
        assert_eq!(resolve_hit(c), HitAction::MoveSelection);
    }

    #[test]
    fn move_tool_drags_layer_when_outside_selection() {
        let mut c = ctx(Tool::Move);
        c.target.on_layer = true;
        assert_eq!(resolve_hit(c), HitAction::DragLayer);
    }

    #[test]
    fn move_tool_empty_canvas_clears() {
        assert_eq!(resolve_hit(ctx(Tool::Move)), HitAction::ClickEmpty);
    }

    #[test]
    fn none_tool_inside_selection_moves_selection() {
        let mut c = ctx(Tool::None);
        c.target.inside_selection = true;
        assert_eq!(resolve_hit(c), HitAction::MoveSelection);
    }

    #[test]
    fn none_tool_ctrl_on_layer_multi_select() {
        let mut c = ctx(Tool::None);
        c.mods.ctrl = true;
        c.target.on_layer = true;
        assert_eq!(resolve_hit(c), HitAction::DragLayer);
    }

    #[test]
    fn none_tool_on_layer_drags() {
        let mut c = ctx(Tool::None);
        c.target.on_layer = true;
        assert_eq!(resolve_hit(c), HitAction::DragLayer);
    }

    #[test]
    fn none_tool_empty_clears() {
        assert_eq!(resolve_hit(ctx(Tool::None)), HitAction::ClickEmpty);
    }

    #[test]
    fn shift_alt_do_not_change_layer_drag() {
        // 历史 bug：Alt 被误当成工具键吞掉拖动。这里固化 Shift/Alt 不改变命中。
        for bits in [MOD_SHIFT, MOD_ALT, MOD_SHIFT | MOD_ALT] {
            let mut c = ctx(Tool::Move);
            c.mods = Modifiers::from_bits(bits);
            c.target.on_layer = true;
            assert_eq!(resolve_hit(c), HitAction::DragLayer);
        }
    }

    #[test]
    fn click_empty_selection_tool_with_no_hit_is_still_selection() {
        // 选区工具在空白处按下也应开始选区（不是 ClickEmpty），这是历史手感。
        assert_eq!(resolve_hit(ctx(Tool::Rect)), HitAction::StartSelection);
        assert_eq!(resolve_hit(ctx(Tool::Lasso)), HitAction::StartSelection);
    }
}
