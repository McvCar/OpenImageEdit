//! C6：环境变量开关集中登记与查询。
//!
//! 历史上 46 个 `IMAGEEDIT_*` 开关以 `std::env::var(...).is_ok()` 的形式散在
//! 20 个文件里，新增一个开关无需在任何地方登记，AI 很难判断某个开关是
//! 「用户功能」「诊断」还是「测试注入」。这里把全部开关登记为常量 + 分类，
//! 并提供统一查询 API：
//!
//! - [`flag`] / [`value`]：读取开关（UI 层逐步从散落的 `env::var` 迁过来）；
//! - [`describe_all`]：导出全部开关及分类，供 `--dump-env` 诊断；
//! - 测试注入类（`INJECT` 列表）在发行构建中由 automation feature 控制。
//!
//! 注意：core / decode / render crate 里的开关（PSD 诊断、FX 渲染开关等）
//! 属于内部诊断，不依赖 ui 的 automation feature，暂保留原地读取；本模块
//! 负责**登记与可见性**，逐步收敛读取点。scripts/check_env_budget.py 守卫
//! 禁止新增未登记的 IMAGEEDIT_* 开关。

/// 用户/兼容类：影响正常功能，发行构建也可能需要读取。
pub(crate) const USER: &[&str] = &[
    "IMAGEEDIT_AUTO_LAYERED",
    "IMAGEEDIT_PSD_FIDELITY",
    "IMAGEEDIT_FIDELITY_PSD",
];

/// 诊断类：打印日志 / 导出中间结果，默认关闭。
pub(crate) const DIAG: &[&str] = &[
    "IMAGEEDIT_MEM",
    "IMAGEEDIT_KEY_LOG",
    "IMAGEEDIT_MARK_TRACE",
    "IMAGEEDIT_ROTATE_TRACE",
    "IMAGEEDIT_FLAT_TRACE",
    "IMAGEEDIT_PSD_PROFILE",
    "IMAGEEDIT_PSD_PATCH_TRACE",
    "IMAGEEDIT_PSD_SYNC_COMPOSITE",
    "IMAGEEDIT_PSD_DUMP_LAYER",
    "IMAGEEDIT_PSD_DUMP_FX",
    "IMAGEEDIT_PSD_DUMP_STYLE",
    "IMAGEEDIT_PSD_TRACE_ADJUST",
    "IMAGEEDIT_PSD_TRACE_AT",
    "IMAGEEDIT_PSD_MASK_TRACE",
    "IMAGEEDIT_PSD_VECTOR_TRACE",
    "IMAGEEDIT_PSD_VSTROKE_TRACE",
    "IMAGEEDIT_FX_TRACE",
    "IMAGEEDIT_INSPECT_PSD",
    "IMAGEEDIT_PROFILE_PSD",
    "IMAGEEDIT_CALIBRATION_MAE",
    "IMAGEEDIT_CALIBRATION_PROBE",
    "IMAGEEDIT_FIDELITY_PROBE",
];

/// 测试注入类：让探针模拟慢速 / 失败 / 强制路径。发行版默认不应读取。
#[cfg(feature = "automation")]
pub(crate) const INJECT: &[&str] = &[
    "IMAGEEDIT_PSD_STAGE2_DELAY_MS",
    "IMAGEEDIT_PSD_STAGE2_FAIL",
    "IMAGEEDIT_PSD_AUTO_SKIP",
    "IMAGEEDIT_PSD_COMPOSITE",
    "IMAGEEDIT_PSD_NO_STYLES",
    "IMAGEEDIT_PSD_NO_MASKS",
    "IMAGEEDIT_PSD_NO_CLIP",
    "IMAGEEDIT_PSD_NO_ADJUST",
    "IMAGEEDIT_PSD_NO_VECTOR",
    "IMAGEEDIT_PSD_NO_VSTROKE",
    "IMAGEEDIT_PSD_NO_VCLIP",
    "IMAGEEDIT_PSD_NO_GROUP_FX",
    "IMAGEEDIT_FX_SKIP",
    "IMAGEEDIT_FX_LEGACY",
];

/// 开关是否已设置（值非空即视为设置，与旧 `env::var(...).is_ok()` 等价）。
pub(crate) fn flag(name: &str) -> bool {
    std::env::var_os(name).is_some()
}

/// 开关的字符串值（未设置或非法 Unicode 返回 None）。
pub(crate) fn value(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// 导出全部登记开关及当前状态：`NAME=category=set|unset`。
pub(crate) fn describe_all() -> Vec<String> {
    let mut out: Vec<String> = USER
        .iter()
        .map(|n| format!("{n}=user={}", flag(n)))
        .collect();
    out.extend(DIAG.iter().map(|n| format!("{n}=diag={}", flag(n))));
    #[cfg(feature = "automation")]
    out.extend(INJECT.iter().map(|n| format!("{n}=inject={}", flag(n))));
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::{describe_all, flag, DIAG, INJECT, USER};

    #[test]
    fn no_duplicated_names_across_categories() {
        let mut seen = std::collections::HashSet::new();
        for n in USER.iter().chain(DIAG.iter()) {
            assert!(seen.insert(*n), "重复登记的开关: {n}");
        }
        #[cfg(feature = "automation")]
        for n in INJECT {
            assert!(seen.insert(*n), "重复登记的开关: {n}");
        }
    }

    #[test]
    fn describe_all_sorted_and_nonempty() {
        let lines = describe_all();
        assert!(!lines.is_empty());
        assert!(lines.windows(2).all(|w| w[0] <= w[1]), "导出未排序");
    }
}
