// crates/ui/src/bridge/ops/rename.rs
use super::super::*;
use std::path::PathBuf;

impl qobject::Bridge {
    pub fn rename_get_initial_mode(self: Pin<&mut Self>) -> QString {
        let mode = crate::rename::ipc::initial_mode()
            .lock()
            .map(|m| m.clone())
            .unwrap_or_else(|_| "sort".to_string());
        QString::from(&mode)
    }

    pub fn rename_fetch_files(self: Pin<&mut Self>) -> QString {
        // Also drain any pending files from IPC into collected_files
        let pending = crate::rename::ipc::drain_pending_files();
        if !pending.is_empty() {
            crate::rename::add_paths(&pending);
        }
        QString::from(&crate::rename::get_files_json())
    }

    pub fn rename_poll_incoming(self: Pin<&mut Self>) -> QString {
        let pending = crate::rename::ipc::drain_pending_files();
        if !pending.is_empty() {
            crate::rename::add_paths(&pending);
            QString::from(&crate::rename::get_files_json())
        } else {
            QString::from("")
        }
    }

    pub fn rename_add_paths(self: Pin<&mut Self>, json_paths: &QString) -> QString {
        let s = json_paths.to_string();
        let paths: Vec<String> = serde_json::from_str(&s).unwrap_or_default();
        let path_bufs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        crate::rename::add_paths(&path_bufs);
        QString::from(&crate::rename::get_files_json())
    }

    pub fn rename_clear_files(self: Pin<&mut Self>) {
        crate::rename::clear_files();
    }

    pub fn rename_execute(self: Pin<&mut Self>, json_pairs: &QString) -> QString {
        let res = crate::rename::execute_rename_batch(&json_pairs.to_string());
        let out = serde_json::to_string(&res).unwrap_or_else(|_| "{}".to_string());
        QString::from(&out)
    }

    pub fn rename_undo(self: Pin<&mut Self>) -> QString {
        let res = crate::rename::undo_last_rename();
        let out = serde_json::to_string(&res).unwrap_or_else(|_| "{}".to_string());
        QString::from(&out)
    }

    pub fn rename_can_undo(self: Pin<&mut Self>) -> bool {
        crate::rename::can_undo()
    }

    pub fn rename_reveal_file(self: Pin<&mut Self>, path: &QString) {
        crate::rename::reveal_in_explorer(&path.to_string());
    }

    pub fn rename_register_context_menu(self: Pin<&mut Self>, enable: bool) -> bool {
        crate::rename::register_context_menu(enable)
    }

    pub fn rename_is_context_menu_registered(self: Pin<&mut Self>) -> bool {
        crate::rename::is_context_menu_registered()
    }

    pub fn open_batch_rename_tool(self: Pin<&mut Self>) {
        if let Ok(exe) = std::env::current_exe() {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let _ = std::process::Command::new(exe)
                    .arg("--batch-rename=sort")
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
            }
        }
    }

    /// 用户自定义正则模板持久化文件: %APPDATA%/ImageEdit/rename_templates.json
    fn templates_path() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|root| {
            PathBuf::from(root)
                .join("ImageEdit")
                .join("rename_templates.json")
        })
    }

    pub fn rename_templates_load(self: Pin<&mut Self>) -> QString {
        let text = Self::templates_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_else(|| "[]".to_string());
        // 文件损坏时回退空数组, 避免 QML 解析异常
        let ok = serde_json::from_str::<serde_json::Value>(&text)
            .map(|v| v.is_array())
            .unwrap_or(false);
        QString::from(if ok { &text } else { "[]" })
    }

    pub fn rename_templates_save(self: Pin<&mut Self>, json: &QString) -> bool {
        let s = json.to_string();
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) else {
            return false;
        };
        if !v.is_array() {
            return false;
        }
        let Some(p) = Self::templates_path() else {
            return false;
        };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(&p, s).is_ok()
    }
}
