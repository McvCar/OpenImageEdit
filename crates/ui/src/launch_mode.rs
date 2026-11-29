//! C2：启动模式集中判定。
//!
//! 历史上「这是不是自动化运行」在 main.rs / shell.rs / document.rs 各处用
//! `args.iter().any(|a| a.starts_with("--"))` 手写，口径一致但散落，容易在
//! 某处漏判（例如新加一个 `--` 参数却忘了它会让单实例交接失效）。这里把判据
//! 收成一个纯函数 + 枚举，所有分叉共用同一份语义。

/// 启动模式。`Automation` = 带任意 `--` 参数（探针 / 脚本 / selftest），
/// 完全绕开单实例交接；`Normal` = 用户双击 / 命令行直接给图片路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaunchMode {
    Automation,
    Normal,
}

impl LaunchMode {
    /// 唯一判据：任意一个参数以 `--` 开头即为自动化运行。
    pub(crate) fn from_args<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        if args.into_iter().any(|a| a.as_ref().starts_with("--")) {
            Self::Automation
        } else {
            Self::Normal
        }
    }

    pub(crate) fn is_automation(self) -> bool {
        matches!(self, Self::Automation)
    }
}

/// 从进程实际命令行判定（供 shell.rs 用，避免它再手写一遍）。
pub(crate) fn current() -> LaunchMode {
    LaunchMode::from_args(std::env::args().skip(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_args_is_normal() {
        assert_eq!(
            LaunchMode::from_args(Vec::<String>::new()),
            LaunchMode::Normal
        );
    }

    #[test]
    fn plain_file_is_normal() {
        assert_eq!(LaunchMode::from_args(["C:\\a.png"]), LaunchMode::Normal);
    }

    #[test]
    fn any_dash_flag_is_automation() {
        assert_eq!(
            LaunchMode::from_args(["C:\\a.png", "--auto-quit"]),
            LaunchMode::Automation
        );
        assert_eq!(
            LaunchMode::from_args(["--script=x"]),
            LaunchMode::Automation
        );
        assert_eq!(LaunchMode::from_args(["--log-dir"]), LaunchMode::Automation);
    }

    #[test]
    fn double_dash_alone_counts() {
        // 与旧判据逐字一致：`--` 自身也算自动化。
        assert_eq!(LaunchMode::from_args(["--"]), LaunchMode::Automation);
    }

    #[test]
    fn is_automation_helper() {
        assert!(LaunchMode::Automation.is_automation());
        assert!(!LaunchMode::Normal.is_automation());
    }
}
