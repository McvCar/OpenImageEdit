//! 「导出游戏引擎 Prefab」的 Bridge 编排：选项解析、后台任务、50ms 轮询。
//!
//! 实现体按功能拆分（同 `session.rs` 的 SaveJob 范式）：UI 线程只做范围
//! 解析与快照，重活全在工作线程；`poll_prefab_export` 每次排空消息队列。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use serde_json::{json, Value};

use super::super::*;
use crate::bridge::prefab::collect::summarize;
use crate::bridge::prefab::{self, ExportError, ExportOptions, ExportRequest, ExportScope,
    FileLayout, NamingOptions};

pub(in crate::bridge) enum PrefabMsg {
    Progress { done: u32, total: u32 },
    Done { result: prefab::ExportResult },
    Failed { message: String },
}

pub(in crate::bridge) struct PrefabJob {
    pub(in crate::bridge) session_id: u32,
    pub(in crate::bridge) rx: mpsc::Receiver<PrefabMsg>,
    pub(in crate::bridge) cancel: Arc<AtomicBool>,
    pub(in crate::bridge) output_dir: PathBuf,
}

impl qobject::Bridge {
    /// 打开导出窗口时取默认目录、画布、三种范围计数与阻塞原因。
    pub fn prefab_export_info(mut self: Pin<&mut Self>) -> QString {
        // 窗口每次打开都是一次新的导出：清掉上一次的完成/失败文案。
        if !*self.prefab_export_running() {
            self.as_mut()
                .set_prefab_export_message(QString::default());
            self.as_mut()
                .set_prefab_export_result(QString::default());
            self.as_mut().set_prefab_export_progress(0);
        }
        let selected = self.selection_indices();
        let selected_group = if *self.selected_group_id() > 0 {
            Some(*self.selected_group_id() as u32)
        } else {
            None
        };

        let blocked = if self.session.borrow().is_none() {
            "no-document"
        } else if *self.editing_locked() {
            "editing-locked"
        } else if *self.psd_layers_pending() {
            "psd-pending"
        } else if *self.fidelity_mode() {
            "fidelity-mode"
        } else {
            ""
        };

        let mut payload = json!({
            "sourcePath": self.source_path().to_string(),
            "baseName": "untitled",
            "defaultDir": "",
            "canvas": { "width": *self.image_width(), "height": *self.image_height() },
            "layerCount": *self.layer_count(),
            "groupCount": 0,
            "counts": { "all": 0, "visible": 0, "selected": 0 },
            "groupCounts": { "all": 0, "visible": 0, "selected": 0 },
            "blocked": blocked,
            "blockedReason": blocked,
            "engines": [
                { "id": "cocos-creator", "name": "Cocos Creator", "versions": ["2.4.x"] }
            ]
        });

        if let Some(session) = self.session.borrow().as_ref() {
            let doc = &session.doc;
            let all = summarize(doc, ExportScope::All, &selected, selected_group);
            let visible = summarize(doc, ExportScope::Visible, &selected, selected_group);
            let chosen = summarize(doc, ExportScope::Selected, &selected, selected_group);
            let base_name = session
                .source
                .as_ref()
                .and_then(|p| p.file_stem())
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "untitled".to_string());
            payload = json!({
                "sourcePath": session
                    .source
                    .as_ref()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default(),
                "baseName": base_name,
                "defaultDir": default_export_dir(session).to_string_lossy().replace('\\', "/"),
                "canvas": { "width": doc.canvas.width, "height": doc.canvas.height },
                "layerCount": doc.layers.len(),
                "groupCount": doc.groups.len(),
                "counts": {
                    "all": all.layers,
                    "visible": visible.layers,
                    "selected": chosen.layers,
                },
                "groupCounts": {
                    "all": all.groups,
                    "visible": visible.groups,
                    "selected": chosen.groups,
                },
                "blocked": blocked,
                "blockedReason": blocked,
                "engines": [
                    { "id": "cocos-creator", "name": "Cocos Creator", "versions": ["2.4.x"] }
                ]
            });
        }
        QString::from(payload.to_string().as_str())
    }

    pub fn start_prefab_export(mut self: Pin<&mut Self>, options_json: &QString) {
        if *self.prefab_export_running() {
            self.as_mut()
                .set_prefab_export_message(QString::from("上一次导出尚未完成"));
            return;
        }
        if self.session.borrow().is_none() {
            self.as_mut()
                .set_prefab_export_message(QString::from("没有可导出的文档"));
            return;
        }
        if *self.editing_locked() || *self.psd_layers_pending() || *self.fidelity_mode() {
            self.as_mut().set_prefab_export_message(QString::from(
                "请先进入分层编辑并等待图层加载完成",
            ));
            return;
        }

        let parsed: Value =
            serde_json::from_str(&options_json.to_string()).unwrap_or(Value::Null);
        if !parsed.is_object() {
            self.as_mut()
                .set_prefab_export_message(QString::from("导出选项格式错误"));
            return;
        }
        let engine = text(&parsed, "engine").unwrap_or_else(|| "cocos-creator".into());
        let version = text(&parsed, "version").unwrap_or_else(|| "2.4.x".into());
        if let Err(err) = prefab::EngineTarget::parse(&engine, &version) {
            self.as_mut()
                .set_prefab_export_message(QString::from(err.message().as_str()));
            return;
        }
        let output_dir = PathBuf::from(text(&parsed, "outputDir").unwrap_or_default());
        if output_dir.as_os_str().is_empty() {
            self.as_mut()
                .set_prefab_export_message(QString::from("请选择导出位置"));
            return;
        }
        let replacement = text(&parsed, "spaceReplacement").unwrap_or_else(|| "-".into());
        if let Err(message) = validate_replacement(&replacement) {
            self.as_mut()
                .set_prefab_export_message(QString::from(message.as_str()));
            return;
        }
        let scope = ExportScope::parse(&text(&parsed, "scope").unwrap_or_default());
        let selected = self.selection_indices();
        let selected_group = if *self.selected_group_id() > 0 {
            Some(*self.selected_group_id() as u32)
        } else {
            None
        };
        let counts = {
            let guard = self.session.borrow();
            let Some(session) = guard.as_ref() else {
                return;
            };
            summarize(&session.doc, scope, &selected, selected_group)
        };
        if counts.layers == 0 {
            self.as_mut()
                .set_prefab_export_message(QString::from("当前选择没有可导出的图层"));
            return;
        }

        let options = ExportOptions {
            engine,
            version,
            scope,
            output_dir: output_dir.clone(),
            file_layout: FileLayout::parse(&text(&parsed, "fileLayout").unwrap_or_default()),
            naming: NamingOptions {
                pinyin: parsed.get("pinyin").and_then(Value::as_bool).unwrap_or(false),
                replace_spaces: parsed
                    .get("replaceSpaces")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                space_replacement: replacement,
            },
            bake_groups: parsed
                .get("bakeGroups")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            json_only: false,
        };

        let (mut doc, session_id, quality, source) = {
            let guard = self.session.borrow();
            let Some(session) = guard.as_ref() else {
                return;
            };
            (
                session.doc.clone(),
                session.id,
                session.save_quality,
                session.source.clone(),
            )
        };
        // 命名 / 资源 uuid 的源标识来自 `doc.source`，而文档本身不带打开路径
        //（只有会话有），不补这一步导出会退化成 `untitled`。
        doc.source = source;
        let request = ExportRequest {
            doc,
            options,
            selected_indices: selected,
            selected_group,
            quality,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel::<PrefabMsg>();
        let tx_progress = tx.clone();
        std::thread::spawn(move || {
            let mut progress = move |done: u32, total: u32| {
                let _ = tx_progress.send(PrefabMsg::Progress { done, total });
            };
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                prefab::run_export(&request, &thread_cancel, &mut progress)
            }));
            let message = match outcome {
                Ok(Ok(result)) => PrefabMsg::Done { result },
                Ok(Err(ExportError::Cancelled)) => PrefabMsg::Failed {
                    message: "导出已取消".to_string(),
                },
                Ok(Err(err)) => PrefabMsg::Failed {
                    message: err.message(),
                },
                Err(_) => PrefabMsg::Failed {
                    message: "导出时发生内部错误".to_string(),
                },
            };
            let _ = tx.send(message);
        });

        *self.prefab_job.borrow_mut() = Some(PrefabJob {
            session_id,
            rx,
            cancel,
            output_dir,
        });
        self.as_mut().set_prefab_export_running(true);
        self.as_mut().set_prefab_export_progress(0);
        self.as_mut()
            .set_prefab_export_message(QString::from("正在导出…"));
        self.as_mut().set_prefab_export_result(QString::default());
    }

    pub fn poll_prefab_export(mut self: Pin<&mut Self>) {
        let mut messages = Vec::new();
        let mut disconnected = false;
        {
            let job = self.prefab_job.borrow();
            let Some(job) = job.as_ref() else {
                return;
            };
            loop {
                match job.rx.try_recv() {
                    Ok(message) => messages.push(message),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if messages.is_empty() && !disconnected {
            return;
        }

        let mut terminal = false;
        for message in messages {
            match message {
                PrefabMsg::Progress { done, total } => {
                    let percent = if total == 0 {
                        0
                    } else {
                        (done.saturating_mul(100) / total).min(99) as i32
                    };
                    self.as_mut().set_prefab_export_progress(percent);
                    self.as_mut().set_prefab_export_message(QString::from(
                        format!("正在导出 {done}/{total}…").as_str(),
                    ));
                }
                PrefabMsg::Done { result } => {
                    terminal = true;
                    let payload = json!({
                        "outputDir": result.output_dir.to_string_lossy().replace('\\', "/"),
                        "pngCount": result.png_count,
                        "bakedGroupCount": result.baked_group_count,
                        "prefabPath": result.prefab_path.to_string_lossy().replace('\\', "/"),
                        "warnings": result.warnings,
                        "elapsedMs": result.elapsed_ms,
                    });
                    self.as_mut().set_prefab_export_running(false);
                    self.as_mut().set_prefab_export_progress(100);
                    self.as_mut().set_prefab_export_message(QString::from("导出完成"));
                    self.as_mut().set_prefab_export_result(QString::from(
                        payload.to_string().as_str(),
                    ));
                    println!(
                        "{{\"phase\":\"ui\",\"event\":\"prefab-export-done\",\"png\":{},\"baked\":{},\"ms\":{}}}",
                        result.png_count, result.baked_group_count, result.elapsed_ms
                    );
                }
                PrefabMsg::Failed { message } => {
                    terminal = true;
                    self.as_mut().set_prefab_export_running(false);
                    self.as_mut().set_prefab_export_progress(0);
                    self.as_mut()
                        .set_prefab_export_message(QString::from(message.as_str()));
                    self.as_mut().set_prefab_export_result(QString::default());
                }
            }
        }

        if terminal || disconnected {
            let _ = self.prefab_job.borrow_mut().take();
        }
        if disconnected && !terminal && *self.prefab_export_running() {
            self.as_mut().set_prefab_export_running(false);
            self.as_mut().set_prefab_export_progress(0);
            self.as_mut()
                .set_prefab_export_message(QString::from("导出线程意外结束"));
        }
    }

    pub fn cancel_prefab_export(mut self: Pin<&mut Self>) {
        // 取走任务并 drop 接收端：线程在下一个图层边界看到 cancel 后退出。
        // 同时立即复位 running，否则「关窗取消 → 再打开」会永远看到
        // 「上一次导出尚未完成」（窗口关闭后没人再轮询）。
        let job = self.prefab_job.borrow_mut().take();
        let Some(job) = job else {
            return;
        };
        job.cancel.store(true, Ordering::Relaxed);
        self.as_mut().set_prefab_export_running(false);
        self.as_mut().set_prefab_export_progress(0);
        self.as_mut()
            .set_prefab_export_message(QString::from("导出已取消"));
        self.as_mut()
            .set_prefab_export_result(QString::default());
    }

    pub fn reveal_prefab_export_dir(mut self: Pin<&mut Self>) {
        let mut dir: Option<PathBuf> = self
            .prefab_job
            .borrow()
            .as_ref()
            .map(|job| job.output_dir.clone());
        if dir.is_none() {
            if let Ok(value) =
                serde_json::from_str::<Value>(&self.prefab_export_result().to_string())
            {
                if let Some(path) = value.get("outputDir").and_then(Value::as_str) {
                    dir = Some(PathBuf::from(path));
                }
            }
        }
        let Some(dir) = dir else {
            self.as_mut()
                .set_status(QString::from("还没有导出目录，先导出一次"));
            return;
        };
        if !dir.exists() {
            self.as_mut()
                .set_status(QString::from("导出目录已被移动或删除"));
            return;
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let line = format!("\"{}\"", dir.display());
            match std::process::Command::new("explorer.exe")
                .raw_arg(line)
                .spawn()
            {
                Ok(_) => self
                    .as_mut()
                    .set_status(QString::from("已打开导出目录")),
                Err(err) => self.as_mut().set_status(QString::from(
                    format!("打开导出目录失败：{err}").as_str(),
                )),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = &dir;
            self.as_mut()
                .set_status(QString::from("当前平台不支持打开目录"));
        }
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string())
}

fn validate_replacement(value: &str) -> Result<(), String> {
    if value.chars().count() > 3 {
        return Err("替代符最多 3 个字符".to_string());
    }
    if value
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control())
    {
        return Err("替代符不能包含 Windows 文件名非法字符".to_string());
    }
    Ok(())
}

fn default_export_dir(session: &Session) -> PathBuf {
    let stem = session
        .source
        .as_ref()
        .and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "untitled".to_string());
    let base: PathBuf = match &session.source {
        Some(src) => src
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
        None => session
            .default_save_path()
            .0
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir),
    };
    base.join(format!("{stem}_prefab"))
}
