pub mod ipc;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileInfo {
    pub path: String,
    pub dir: String,
    pub name: String,
    pub stem: String,
    pub ext: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RenamePair {
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RenameResult {
    pub success: usize,
    pub failed: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UndoBatch {
    // List of (current_path, original_path)
    pub pairs: Vec<(PathBuf, PathBuf)>,
}

static UNDO_STACK: OnceLock<Mutex<Vec<UndoBatch>>> = OnceLock::new();
static COLLECTED_FILES: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();

pub fn undo_stack() -> &'static Mutex<Vec<UndoBatch>> {
    UNDO_STACK.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn collected_files() -> &'static Mutex<Vec<PathBuf>> {
    COLLECTED_FILES.get_or_init(|| Mutex::new(Vec::new()))
}

/// Convert a PathBuf into FileInfo struct.
pub fn inspect_file(path: &Path) -> Option<FileInfo> {
    let meta = fs::metadata(path).ok()?;
    let is_dir = meta.is_dir();
    let name = path.file_name()?.to_string_lossy().to_string();
    let dir = path
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    let stem = if is_dir {
        name.clone()
    } else {
        path.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| name.clone())
    };
    let ext = if is_dir {
        String::new()
    } else {
        path.extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default()
    };
    let size = if is_dir { 0 } else { meta.len() };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    Some(FileInfo {
        path: path.to_string_lossy().to_string(),
        dir,
        name,
        stem,
        ext,
        is_dir,
        size,
        modified,
    })
}

/// Expand directory to its direct child files if a directory is added.
pub fn expand_path(path: &Path) -> Vec<PathBuf> {
    if path.is_dir() {
        let mut list = Vec::new();
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                list.push(entry.path());
            }
        }
        list.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        list
    } else {
        vec![path.to_path_buf()]
    }
}

/// Add paths to the collected file list.
pub fn add_paths(paths: &[PathBuf]) {
    if let Ok(mut files) = collected_files().lock() {
        for p in paths {
            let expanded = expand_path(p);
            for ep in expanded {
                if !files.contains(&ep) {
                    files.push(ep);
                }
            }
        }
    }
}

/// Get all collected files as JSON string.
pub fn get_files_json() -> String {
    let mut infos = Vec::new();
    if let Ok(files) = collected_files().lock() {
        for p in files.iter() {
            if let Some(info) = inspect_file(p) {
                infos.push(info);
            }
        }
    }
    serde_json::to_string(&infos).unwrap_or_else(|_| "[]".to_string())
}

/// Clear collected files.
pub fn clear_files() {
    if let Ok(mut files) = collected_files().lock() {
        files.clear();
    }
}

/// Execute a batch of renames on disk.
/// Handles cycle resolution using a temporary intermediate naming step.
pub fn execute_rename_batch(pairs_json: &str) -> RenameResult {
    let pairs: Vec<RenamePair> = match serde_json::from_str(pairs_json) {
        Ok(p) => p,
        Err(e) => {
            return RenameResult {
                success: 0,
                failed: 1,
                errors: vec![format!("解析重命名数据失败: {e}")],
            };
        }
    };

    if pairs.is_empty() {
        return RenameResult {
            success: 0,
            failed: 0,
            errors: Vec::new(),
        };
    }

    // Step 1: Pre-validate all pairs
    let mut plan = Vec::new();
    let mut errors = Vec::new();

    for pair in pairs {
        let old_p = PathBuf::from(&pair.old);
        if !old_p.exists() {
            errors.push(format!("文件不存在: {}", pair.old));
            continue;
        }
        let Some(parent) = old_p.parent() else {
            errors.push(format!("无法获取父目录: {}", pair.old));
            continue;
        };
        let new_name = pair.new.trim();
        if new_name.is_empty() {
            errors.push(format!("新文件名不能为空: {}", pair.old));
            continue;
        }
        let new_p = parent.join(new_name);
        if old_p == new_p {
            // No-op
            continue;
        }
        plan.push((old_p, new_p));
    }

    if plan.is_empty() {
        return RenameResult {
            success: 0,
            failed: errors.len(),
            errors,
        };
    }

    // Step 2: Two-phase renaming to prevent collision/overwrites if A -> B and B -> C
    // Phase A: rename to temporary unique files:
    // old -> tmp
    let temp_tag = format!("imageedit_tmp_{}_", std::process::id());
    let mut temp_map = Vec::new();
    let mut executed_undo = Vec::new();
    let mut success_count = 0;

    for (idx, (old_p, target_p)) in plan.iter().enumerate() {
        let parent = old_p.parent().unwrap();
        let tmp_name = format!("{temp_tag}{idx}");
        let tmp_p = parent.join(tmp_name);

        match fs::rename(old_p, &tmp_p) {
            Ok(_) => {
                temp_map.push((tmp_p, target_p.clone(), old_p.clone()));
            }
            Err(e) => {
                errors.push(format!(
                    "重命名阶段1失败「{}」: {e}",
                    old_p.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }

    // Phase B: tmp -> target
    for (tmp_p, target_p, original_p) in temp_map {
        // Every batch source was parked on a temp name in phase A, so an
        // existing target here belongs to a file OUTSIDE this batch. Windows
        // rename would silently overwrite it; refuse instead.
        if target_p.exists() {
            let _ = fs::rename(&tmp_p, &original_p);
            errors.push(format!(
                "目标已存在，跳过「{}」",
                target_p.file_name().unwrap_or_default().to_string_lossy()
            ));
            continue;
        }
        match fs::rename(&tmp_p, &target_p) {
            Ok(_) => {
                success_count += 1;
                executed_undo.push((target_p, original_p));
            }
            Err(e) => {
                // If phase 2 failed, try restoring from tmp back to original
                let _ = fs::rename(&tmp_p, &original_p);
                errors.push(format!(
                    "重命名阶段2失败「{}」: {e}",
                    target_p.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }

    // Update collected_files to reflect the new paths
    if let Ok(mut files) = collected_files().lock() {
        for (target_p, original_p) in &executed_undo {
            if let Some(pos) = files.iter().position(|f| f == original_p) {
                files[pos] = target_p.clone();
            }
        }
    }

    // Record to undo stack
    if !executed_undo.is_empty() {
        if let Ok(mut stack) = undo_stack().lock() {
            stack.push(UndoBatch {
                pairs: executed_undo,
            });
        }
    }

    RenameResult {
        success: success_count,
        failed: errors.len(),
        errors,
    }
}

/// Undo the last rename batch.
pub fn undo_last_rename() -> RenameResult {
    let last_batch = if let Ok(mut stack) = undo_stack().lock() {
        stack.pop()
    } else {
        None
    };

    let Some(batch) = last_batch else {
        return RenameResult {
            success: 0,
            failed: 0,
            errors: vec!["没有可撤销的重命名操作".to_string()],
        };
    };

    let mut errors = Vec::new();

    // Same two-phase strategy as execute_rename_batch: Windows fs::rename
    // silently replaces an existing file, so a naive sequential undo of a
    // swap cycle (A->B, B->A) would move A onto B and then move the WRONG
    // file back, losing data. Phase A parks every current file on a temp
    // name first; phase B then places each temp onto its original name.
    let temp_tag = format!("imageedit_undo_tmp_{}_", std::process::id());
    let mut temp_map = Vec::new();
    for (idx, (current_p, original_p)) in batch.pairs.into_iter().rev().enumerate() {
        if !current_p.exists() {
            errors.push(format!(
                "撤销失败，文件已被移动或删除: {}",
                current_p.to_string_lossy()
            ));
            continue;
        }
        let Some(parent) = current_p.parent() else {
            errors.push(format!("无法获取父目录: {}", current_p.to_string_lossy()));
            continue;
        };
        let tmp_p = parent.join(format!("{temp_tag}{idx}"));
        match fs::rename(&current_p, &tmp_p) {
            Ok(_) => temp_map.push((tmp_p, original_p, current_p)),
            Err(e) => errors.push(format!(
                "撤销阶段1失败「{}」: {e}",
                current_p.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }

    let mut success_count = 0;
    let mut restored: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (tmp_p, original_p, current_p) in temp_map {
        // Original name taken by a file outside the batch: do not overwrite.
        if original_p.exists() {
            let _ = fs::rename(&tmp_p, &current_p);
            errors.push(format!(
                "原名称已被占用，跳过「{}」",
                original_p.file_name().unwrap_or_default().to_string_lossy()
            ));
            continue;
        }
        match fs::rename(&tmp_p, &original_p) {
            Ok(_) => {
                success_count += 1;
                restored.push((original_p, current_p));
            }
            Err(e) => {
                // Put the file back where it was if undoing failed.
                let _ = fs::rename(&tmp_p, &current_p);
                errors.push(format!(
                    "撤销阶段2失败「{}」: {e}",
                    original_p.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }

    if !restored.is_empty() {
        if let Ok(mut files) = collected_files().lock() {
            for (original_p, current_p) in &restored {
                if let Some(pos) = files.iter().position(|f| f == current_p) {
                    files[pos] = original_p.clone();
                }
            }
        }
    }

    RenameResult {
        success: success_count,
        failed: errors.len(),
        errors,
    }
}

pub fn can_undo() -> bool {
    undo_stack().lock().map(|s| !s.is_empty()).unwrap_or(false)
}

/// Reveals a file in Windows Explorer.
pub fn reveal_in_explorer(path_str: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,\"{}\"", path_str.replace('/', "\\")))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

/// CLSID of the `ImageEdit.BatchRenameMenu` COM handler shipped in
/// `imageedit_thumb.dll`. Keep in sync with `crates/thumbnail/src/ctxmenu.rs`
/// and `installer/imageedit.nsi` (CTX_CLSID).
///
/// Windows 11's new context menu only renders `IExplorerCommand` handlers;
/// `*\shell` registry verbs (and their `SubCommands` cascades, which render
/// empty on Win11) are confined to "Show more options". So registration puts
/// the CLSID in a `shellex\ContextMenuHandlers` slot instead.
#[cfg(windows)]
const CTX_CLSID_STR: &str = "{9F3D2A7C-5B1E-4C8A-A6D0-7E2F4B9C1D58}";
#[cfg(windows)]
const LEGACY_VERB: &str = "ImageEdit.BatchRename";

/// Dynamic registration/unregistration of Explorer context menu for Batch Rename.
///
/// Handler slot key (7-Zip style): `...\shellex\ContextMenuHandlers\<slot>`
/// with a REG_SZ CLSID value. The shell ignores the singular MULTI_SZ form.
pub fn register_context_menu(enable: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let run_reg = |args: &[&str]| -> bool {
            std::process::Command::new("reg")
                .args(args)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map(|out| out.status.success())
                .unwrap_or(false)
        };

        // The pre-0.1.4 registry-verb scheme is superseded; drop it either way.
        let _ = run_reg(&[
            "delete",
            &format!(r"HKCU\Software\Classes\*\shell\{LEGACY_VERB}"),
            "/f",
        ]);
        let _ = run_reg(&[
            "delete",
            &format!(r"HKCU\Software\Classes\Directory\shell\{LEGACY_VERB}"),
            "/f",
        ]);
        // Same for the wrong singular MULTI_SZ key from the first 0.1.4 builds.
        let _ = run_reg(&[
            "delete",
            r"HKCU\Software\Classes\*\ShellEx\ContextMenuHandler",
            "/f",
        ]);
        let _ = run_reg(&[
            "delete",
            r"HKCU\Software\Classes\Directory\ShellEx\ContextMenuHandler",
            "/f",
        ]);

        if !enable {
            let _ = run_reg(&[
                "delete",
                &format!(r"HKCU\Software\Classes\CLSID\{CTX_CLSID_STR}"),
                "/f",
            ]);
            for slot in [
                r"HKCU\Software\Classes\*\shellex\ContextMenuHandlers\ImageEditBatchRename",
                r"HKCU\Software\Classes\Directory\shellex\ContextMenuHandlers\ImageEditBatchRename",
            ] {
                let _ = run_reg(&["delete", slot, "/f"]);
            }
            let _ = run_reg(&[
                "delete",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Approved",
                "/v",
                CTX_CLSID_STR,
                "/f",
            ]);
            notify_shell();
            return true;
        }

        let exe_dir = match std::env::current_exe() {
            Ok(p) => p.parent().map(|d| d.to_path_buf()).unwrap_or_default(),
            Err(_) => return false,
        };
        let dll = exe_dir.join("imageedit_thumb.dll");
        if !dll.exists() {
            return false;
        }
        let dll = dll.to_string_lossy().to_string();

        let mut ok = true;
        ok &= run_reg(&[
            "add",
            &format!(r"HKCU\Software\Classes\CLSID\{CTX_CLSID_STR}"),
            "/ve",
            "/d",
            "ImageEdit Batch Rename Menu",
            "/f",
        ]);
        ok &= run_reg(&[
            "add",
            &format!(r"HKCU\Software\Classes\CLSID\{CTX_CLSID_STR}\InprocServer32"),
            "/ve",
            "/d",
            &dll,
            "/f",
        ]);
        ok &= run_reg(&[
            "add",
            &format!(r"HKCU\Software\Classes\CLSID\{CTX_CLSID_STR}\InprocServer32"),
            "/v",
            "ThreadingModel",
            "/d",
            "Apartment",
            "/f",
        ]);
        for base in [
            r"HKCU\Software\Classes\*",
            r"HKCU\Software\Classes\Directory",
        ] {
            ok &= run_reg(&[
                "add",
                &format!(r"{base}\shellex\ContextMenuHandlers\ImageEditBatchRename"),
                "/ve",
                "/d",
                CTX_CLSID_STR,
                "/f",
            ]);
        }
        ok &= run_reg(&[
            "add",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Approved",
            "/v",
            CTX_CLSID_STR,
            "/d",
            "ImageEdit Batch Rename Menu",
            "/f",
        ]);

        notify_shell();
        ok
    }
    #[cfg(not(windows))]
    {
        let _ = enable;
        false
    }
}

pub fn is_context_menu_registered() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Classes\*\shellex\ContextMenuHandlers\ImageEditBatchRename",
                "/ve",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        out.map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_uppercase()
                .contains(&CTX_CLSID_STR.to_ascii_uppercase())
        })
        .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn notify_shell() {
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn SHChangeNotify(wEventId: i32, uFlags: u32, dwItem1: usize, dwItem2: usize);
        }
        unsafe {
            SHChangeNotify(0x0800_0000, 0, 0, 0); // SHCNE_ASSOCCHANGED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_batch_rename_and_undo_cycle() {
        let temp_dir = std::env::temp_dir().join("imageedit_test_rename");
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let file_a = temp_dir.join("alpha.png");
        let file_b = temp_dir.join("beta.png");
        fs::write(&file_a, b"AAA").unwrap();
        fs::write(&file_b, b"BBB").unwrap();

        let info_a = inspect_file(&file_a).unwrap();
        assert_eq!(info_a.stem, "alpha");
        assert_eq!(info_a.ext, ".png");

        // Swap cycle: alpha.png -> beta.png AND beta.png -> alpha.png
        let pairs = vec![
            RenamePair {
                old: file_a.to_string_lossy().to_string(),
                new: "beta.png".to_string(),
            },
            RenamePair {
                old: file_b.to_string_lossy().to_string(),
                new: "alpha.png".to_string(),
            },
        ];
        let json = serde_json::to_string(&pairs).unwrap();
        let res = execute_rename_batch(&json);
        assert_eq!(res.success, 2, "Both files should be swapped");
        assert_eq!(res.failed, 0);

        // Verify contents swapped
        assert_eq!(fs::read(&file_a).unwrap(), b"BBB");
        assert_eq!(fs::read(&file_b).unwrap(), b"AAA");
        assert!(can_undo());

        // Undo
        let undo_res = undo_last_rename();
        assert_eq!(undo_res.success, 2);
        assert_eq!(fs::read(&file_a).unwrap(), b"AAA");
        assert_eq!(fs::read(&file_b).unwrap(), b"BBB");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_rename_refuses_to_overwrite_foreign_target() {
        let temp_dir = std::env::temp_dir().join("imageedit_test_rename_guard");
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let src = temp_dir.join("src.png");
        let occupied = temp_dir.join("occupied.png");
        fs::write(&src, b"NEW").unwrap();
        fs::write(&occupied, b"KEEP").unwrap();

        // Rename src.png -> occupied.png while occupied.png is NOT in the batch.
        let pairs = vec![RenamePair {
            old: src.to_string_lossy().to_string(),
            new: "occupied.png".to_string(),
        }];
        let res = execute_rename_batch(&serde_json::to_string(&pairs).unwrap());
        assert_eq!(res.success, 0, "must not overwrite a foreign file");
        assert_eq!(res.failed, 1);
        // Nothing lost: source restored under its own name, foreign file intact.
        assert_eq!(fs::read(&src).unwrap(), b"NEW");
        assert_eq!(fs::read(&occupied).unwrap(), b"KEEP");

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
