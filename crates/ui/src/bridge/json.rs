//! A3 · 桥接层 JSON 统一出口。
//!
//! 背景（评估文档 P1-1）：桥接层 8 个 JSON 属性全部手拼字符串，字段名打错
//! 没有任何编译期/运行期报错；热路径上的求解器 JSON 也是 `format!` 手拼。
//! 本模块把所有**对象型** JSON 收进 `#[derive(Serialize)]` 结构并统一加
//! `v` 版本号；数组型（layers/groups/marks/outline）字段多、QML 消费面大，
//! 保留字段名不变（零回归），但生成集中在本模块并附版本常量。
//!
//! 规则：所有 `serde_json::to_string` 只允许出现在本文件；其它 bridge 文件
//! 若要产 JSON，必须在这里定义结构并调用 `to_json`。`scripts/ci_gate.py`
//! 的 json 检查项据此守卫。

use serde::Serialize;

/// 所有桥接 JSON 共用的 schema 版本。QML `parseTyped` 据此拒绝未来版本。
pub(in crate::bridge) const SCHEMA_VERSION: u32 = 1;

#[derive(Serialize)]
pub(in crate::bridge) struct Envelope<T: Serialize> {
    #[serde(flatten)]
    pub data: T,
    // ★v 放在**末尾**：历史探针用正则匹配 `{"x":...`（假定首字段是 x），
    //   v 在前会打断这些正则（如 probe_zoom69_rebound 读 gpuRectBeforeEnd.x）。
    //   放末尾既是合法 JSON，也零回归。
    pub v: u32,
}

/// 把任意结构包上 `v` 后序列化。字段顺序：数据字段在前、`v` 在末尾。
pub(in crate::bridge) fn to_json<T: Serialize>(data: T) -> String {
    serde_json::to_string(&Envelope {
        data,
        v: SCHEMA_VERSION,
    })
    .unwrap_or_else(|e| {
        // 序列化失败只可能是数据类型问题（例如 NaN/Inf），不能静默给空串。
        println!(
            "{{\"phase\":\"ui\",\"event\":\"json-serialize-failed\",\"why\":\"{}\"}}",
            e.to_string().replace('"', "'")
        );
        format!(r#"{{"v":{},"error":"serialize"}}"#, SCHEMA_VERSION)
    })
}

/// GPU 活动纹理显示矩形。
#[derive(Serialize)]
pub(in crate::bridge) struct GpuRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub o: f64,
}

/// 数值面板的回显参数。
#[derive(Serialize)]
pub(in crate::bridge) struct TransformPanel {
    pub has: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub w: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub h: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rot: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sx: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sy: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fx: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub param: Option<bool>,
}

impl TransformPanel {
    pub(in crate::bridge) fn absent() -> Self {
        Self {
            has: false,
            x: None,
            y: None,
            w: None,
            h: None,
            rot: None,
            sx: None,
            sy: None,
            fx: None,
            fy: None,
            param: None,
        }
    }
}

/// 吸附求解的 dx/dy 修正量。
#[derive(Serialize)]
pub(in crate::bridge) struct SnapDelta {
    pub dx: f64,
    pub dy: f64,
}

/// 缩放求解器的结果（`transform_solve_scale` 的返回值）。
#[derive(Serialize)]
pub(in crate::bridge) struct ScaleSolve {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub fx: bool,
    pub fy: bool,
    pub kx: f64,
    pub ky: f64,
    pub cx: f64,
    pub cy: f64,
}

/// 拼图咬合探针。
#[derive(Serialize)]
pub(in crate::bridge) struct FitProbe {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dx: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dy: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sx: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub walls: Option<Vec<(String, f64)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
}

/// 洞探针。
#[derive(Serialize)]
pub(in crate::bridge) struct HolesProbe {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rects: Option<Vec<[f64; 4]>>,
}

/// 统一变换会话的诊断快照字段（QML 探针 / --probe-session 读取）。
/// 字段名与原手拼版本逐字一致，保证探针断言不回归。
#[derive(Serialize)]
pub(in crate::bridge) struct TransformState {
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub special: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cap: Option<u32>,
    pub gpu: bool,
    pub skipped: u64,
    pub guides: usize,
    pub gesture: i32,
    pub mods: i32,
    // Move
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<[i32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<[i32; 2]>,
    // Scale
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<[u32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<[i32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flip: Option<[bool; 2]>,
    // Rotate
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<u64>,
    // Batch
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bkind: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    #[serde(rename = "box", skip_serializing_if = "Option::is_none")]
    pub box_: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<bool>,
}

/// 移动吸附探针。
#[derive(Serialize)]
pub(in crate::bridge) struct SnapMoveProbe {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<&'static str>,
    #[serde(rename = "box", skip_serializing_if = "Option::is_none")]
    pub box_: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dx: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dy: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guides: Option<Vec<(String, f64)>>,
}

/// 错误返回 `{"error":"..."}`。
#[derive(Serialize)]
pub(in crate::bridge) struct ErrorJson<'a> {
    pub error: &'a str,
}

/// 探针的 `{"ok":false,"why":"..."}`。
#[derive(Serialize)]
pub(in crate::bridge) struct ProbeFail<'a> {
    pub ok: bool,
    pub why: &'a str,
}

/// 无会话 / 无文档诊断 `{"active":false,"no_document":true}`。
#[derive(Serialize)]
pub(in crate::bridge) struct NoDocument {
    pub active: bool,
    pub no_document: bool,
}

/// 选区状态（`sel-state` 脚本事件）。
#[derive(Serialize)]
pub(in crate::bridge) struct SelState {
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub w: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub h: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_has_version() {
        let s = to_json(SnapDelta { dx: 1.5, dy: -2.25 });
        assert!(s.contains("\"v\":1"), "{s}");
        assert!(s.contains("\"dx\":1.5"), "{s}");
        assert!(s.contains("\"dy\":-2.25"), "{s}");
    }

    #[test]
    fn transform_panel_absent_has_no_numeric_fields() {
        let s = to_json(TransformPanel::absent());
        assert!(s.contains("\"has\":false"), "{s}");
        assert!(!s.contains("\"x\":"), "{s}");
    }
}
