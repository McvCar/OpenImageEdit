// End-user release builds (packaged with --no-default-features) are GUI
// subsystem: no console window flashes next to the app. Debug/CI builds keep
// the "console" feature so the JSON event stream stays visible.
#![cfg_attr(all(windows, not(feature = "console")), windows_subsystem = "windows")]

pub mod bridge;
pub mod cli;
pub mod instance;
pub mod launch_mode;
pub mod launch_options;
pub mod logging;
pub mod rename;

use std::time::Duration;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QUrl};

fn elapsed_ms() -> i64 {
    bridge::PROCESS_START
        .get()
        .map(|t| t.elapsed().as_millis() as i64)
        .unwrap_or(-1)
}

/// Best-effort Per-Monitor V2 DPI awareness, called before any window exists.
///
/// The embedded manifest (assets/app.manifest) is what normally pins this, and
/// it does work — an external probe reports PER_MONITOR_AWARE for the running
/// process. This call is only a fallback for the rare case where the manifest
/// is ignored; when the manifest already applied, Windows refuses the change
/// and it returns 0, which is expected and harmless.
///
/// Per-Monitor V2 = -4, in user32.dll (Win10 1703+). Only the setter is called,
/// never a getter: a previous shcore getter diagnostic raised an access
/// violation at startup.
#[cfg(windows)]
fn force_per_monitor_v2() {
    #[link(name = "user32")]
    extern "system" {
        fn SetProcessDpiAwarenessContext(value: *const std::ffi::c_void) -> i32;
    }
    const PER_MONITOR_AWARE_V2: i32 = -4;
    // `false` here means "already aware via the manifest", not "DPI broken".
    let forced =
        unsafe { SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2 as *const std::ffi::c_void) }
            != 0;
    println!(
        "{{\"phase\":\"ui\",\"event\":\"dpi-awareness\",\"forced-by-api\":{}}}",
        forced
    );
}

#[cfg(not(windows))]
fn force_per_monitor_v2() {}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Headless CLI (`--export-prefab` / `--help`): run before DPI setup and Qt
    // so external tools get a pure stdout JSON protocol and no window.
    if let Some(code) = cli::run_if_requested(&args) {
        std::process::exit(code);
    }

    logging::init();
    force_per_monitor_v2();
    bridge::mark_process_start();
    // 双击到窗口真正摆位之间有 ~1s，先钉住此刻的光标，免得用户挪了鼠标
    // 窗口就跟着跑到新位置（"没对准我双击的地方"）。
    bridge::remember_cursor_start();

    let selftest = args.iter().any(|a| a == "--selftest");
    println!(
        "{{\"phase\":\"ui\",\"event\":\"main-enter\",\"ms\":{}}}",
        elapsed_ms()
    );

    // A6：导出日志入口（命令行 + 设置面板共用）。打印路径后立即退出。
    if args.iter().any(|a| a == "--log-dir") {
        let dir = logging::export_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        println!(
            "{{\"phase\":\"ui\",\"event\":\"log-dir\",\"path\":\"{}\"}}",
            dir.replace('\\', "/")
        );
        return;
    }

    // C6：导出全部 IMAGEEDIT_* 开关及分类/当前状态（诊断用，退出即返回）。
    if args.iter().any(|a| a == "--dump-env") {
        for line in launch_options::describe_all() {
            println!("{line}");
        }
        return;
    }

    // P0-0 基线探针：纯数学自检，打印完立即退出，不加载 QML、不占用单实例。
    // 与 `cargo run -p imageedit-core --example transform_probe` 输出逐字一致，
    // 供 P0-1 接线前后比对几何期望值。
    if args.iter().any(|a| a == "--probe-transform") {
        for line in editcore::transform_probe_lines() {
            println!("{line}");
        }
        return;
    }

    // 批量重命名独立入口（支持资源管理器右键级联菜单）
    let rename_arg = args
        .iter()
        .find(|a| a.starts_with("--batch-rename") || *a == "--rename");
    let is_batch_rename = rename_arg.is_some();
    if is_batch_rename {
        let mode = if let Some(arg) = rename_arg {
            if let Some(m) = arg.strip_prefix("--batch-rename=") {
                m.to_string()
            } else {
                "sort".to_string()
            }
        } else {
            "sort".to_string()
        };
        let files: Vec<std::path::PathBuf> = args
            .iter()
            .filter(|a| !a.starts_with("--"))
            .map(std::path::PathBuf::from)
            .collect();

        // 1. 若已有重命名窗口在运行，直接把文件交给它并退出当前进程
        if rename::ipc::try_handoff(&mode, &files) {
            println!("{{\"phase\":\"ui\",\"event\":\"rename-handoff-ok\"}}");
            return;
        }

        // 2. 尝试抢占锁成为 Host 实例（协调资源管理器多选同时拉起的 N 个进程）
        let lock_file = rename::ipc::rename_lock_file();
        let mut acquired = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_file)
            .is_ok();

        if !acquired {
            // 稍等可能正在起服的 Host 并重试交接
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(20));
                if rename::ipc::try_handoff(&mode, &files) {
                    println!("{{\"phase\":\"ui\",\"event\":\"rename-handoff-retry-ok\"}}");
                    return;
                }
            }
            let _ = std::fs::remove_file(&lock_file);
            acquired = true;
        }

        if acquired {
            rename::ipc::start_server();
            if let Ok(mut m) = rename::ipc::initial_mode().lock() {
                *m = mode;
            }
            if !files.is_empty() {
                rename::add_paths(&files);
            }
            // 稍等 120ms 收集多选同时拉起的其它进程交接过来的路径
            std::thread::sleep(Duration::from_millis(120));
            let pending = rename::ipc::drain_pending_files();
            if !pending.is_empty() {
                rename::add_paths(&pending);
            }
        }
    }

    // Single instance: a plain `imageedit.exe <image>` run (what Explorer's
    // double-click produces) hands the path to the running instance and exits,
    // so every document window shares one process — and therefore one layer
    // clipboard. Runs with any `--` flag (probes, scripts, selftest) opt out
    // completely, so automation can run beside the user's session.
    let launch_mode = launch_mode::LaunchMode::from_args(args.iter());
    if !launch_mode.is_automation() {
        // Explorer multi-select passes every file to ONE process launch; hand
        // each of them off independently (a partial handoff still lets the
        // leftovers open here). Files that survive beyond the first are
        // queued for the primary window's external-open timer.
        let mut leftovers: Vec<std::path::PathBuf> = Vec::new();
        for file in args.iter().filter(|a| !a.starts_with("--")) {
            if instance::try_handoff(std::path::Path::new(file)) {
                println!(
                    "{{\"phase\":\"ui\",\"event\":\"handoff-ok\",\"file\":\"{}\"}}",
                    file.replace('\\', "/")
                );
            } else {
                leftovers.push(std::path::PathBuf::from(file));
            }
        }
        // At least one non-`--` arg is guaranteed here, so an empty leftover
        // list means every file was handed off — exit. A plain no-arg launch
        // (empty window) still becomes the primary.
        if leftovers.is_empty() && !args.is_empty() {
            return;
        }
        for extra in leftovers.iter().skip(1) {
            instance::queue_pending(extra.clone());
        }
        instance::acquire();
        // Decode the first document NOW, before Qt/QML start-up (~0.9 s to the
        // point where `start()` gets called): the two costs overlap instead of
        // stacking, which is most of the difference on a 50 MP image.
        if let Some(first) = leftovers.first() {
            bridge::prewarm_open(first);
        }
    }

    if selftest {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(20));
            eprintln!("{{\"phase\":\"ui\",\"error\":\"watchdog-timeout\"}}");
            std::process::exit(3);
        });
    }

    let mut app = QGuiApplication::new();
    println!(
        "{{\"phase\":\"ui\",\"event\":\"qapp-ready\",\"ms\":{}}}",
        elapsed_ms()
    );
    let mut engine = QQmlApplicationEngine::new();
    println!(
        "{{\"phase\":\"ui\",\"event\":\"engine-ready\",\"ms\":{}}}",
        elapsed_ms()
    );

    if let Some(engine) = engine.as_mut() {
        engine
            .on_object_creation_failed(|_, error_message| {
                let mut s = String::new();
                for c in error_message.to_string().chars() {
                    match c {
                        '"' => s.push_str("\\\""),
                        '\\' => s.push_str("\\\\"),
                        '\n' | '\r' => s.push(' '),
                        _ => s.push(c),
                    }
                }
                eprintln!(
                    "{{\"phase\":\"ui\",\"error\":\"qml-load-failed\",\"detail\":\"{}\"}}",
                    s
                );
                std::process::exit(2);
            })
            .release();
    }

    if let Some(engine) = engine.as_mut() {
        if is_batch_rename {
            engine.load(&QUrl::from(
                "qrc:/qt/qml/com/imageedit/qml/RenameWindow.qml",
            ));
        } else {
            engine.load(&QUrl::from("qrc:/qt/qml/com/imageedit/qml/main.qml"));
        }
    }
    println!(
        "{{\"phase\":\"ui\",\"event\":\"qml-loaded\",\"ms\":{}}}",
        elapsed_ms()
    );

    if let Some(app) = app.as_mut() {
        app.exec();
    }

    if is_batch_rename {
        rename::ipc::stop_server();
    }
}
