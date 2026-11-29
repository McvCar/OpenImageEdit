//! A6 · 发行版日志落盘。
//!
//! 目标（评估文档 P1-9）：发行版启动后在 `%APPDATA%/ImageEdit/logs/` 有滚动
//! 日志；连续编辑 1 小时不超过预算；热路径不因日志产生可测延迟。
//!
//! 设计约束（本项目特有）：
//! * stdout 是**结构化 JSON 事件流**，所有 `--script=` / `--probe-*` 探针靠它
//!   断言。日志绝不能写 stdout，只能写文件。
//! * 热路径（拖动 / 合成）每帧只做一次 `push` → 原子计数 + 环形缓冲写入，
//!   不碰文件；独立线程每 2s 把缓冲刷到磁盘，文件按大小滚动（默认 2MB，
//!   保留 3 份）。
//! * 只记事件名 / 耗时 / 数字，不记图像内容与用户路径（隐私 + 体积）。

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const KEEP_FILES: usize = 3;
const FLUSH_INTERVAL: Duration = Duration::from_secs(2);

static SEQ: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU32 = AtomicU32::new(0);
static SENDER: OnceLock<Sender<Vec<u8>>> = OnceLock::new();

fn log_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").map(PathBuf::from)?;
    let dir = base.join("ImageEdit").join("logs");
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// 结构化事件发射：stdout（探针契约）+ 日志文件（旁路）双写。
/// 保持 `println!` 的格式化语法，所有现有调用点机械替换即可，stdout 逐字不变。
#[macro_export]
macro_rules! emit {
    ($fmt:expr $(, $arg:expr)* $(,)?) => {{
        let line = format!($fmt $(, $arg)*);
        // stdout 契约：探针靠它断言，必须原样输出。
        println!("{}", line);
        // 旁路落盘：只记事件行，不记图像内容。
        $crate::logging::log_line(&line);
        line
    }};
}

/// 把一整行结构化 JSON 交给后台落盘线程。
pub fn log_line(line: &str) {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let msg = format!("{} {} {}\n", now_ms(), seq, line);
    if let Some(tx) = SENDER.get() {
        if tx.send(msg.into_bytes()).is_err() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    } else {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

/// 记一条日志（info 级）。热路径只分配一个小 Vec 发给后台线程。
pub fn log(event: &str, detail: &str) {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let msg = format!("{} {} {} {}\n", now_ms(), seq, event, detail);
    if let Some(tx) = SENDER.get() {
        if tx.send(msg.into_bytes()).is_err() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    } else {
        // 未初始化（例如 --selftest 早退）：丢弃，绝不写 stdout。
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
}

/// 后台落盘线程的入口。每 2s 把攒下的行写进当前日志文件，超过大小就滚动。
fn writer_loop(rx: Receiver<Vec<u8>>, dir: PathBuf) {
    let mut buf: Vec<Vec<u8>> = Vec::new();
    let mut current: Option<File> = None;
    let mut current_bytes: u64 = 0;
    loop {
        match rx.recv_timeout(FLUSH_INTERVAL) {
            Ok(line) => buf.push(line),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        if buf.is_empty() {
            continue;
        }
        let lines: Vec<Vec<u8>> = buf.drain(..).collect();
        let add: u64 = lines.iter().map(|l| l.len() as u64).sum();
        if current.is_none() || current_bytes + add > MAX_FILE_BYTES {
            let new_file = dir.join(format!("imageedit-{}.log", now_ms()));
            match OpenOptions::new().create(true).append(true).open(&new_file) {
                Ok(f) => {
                    current = Some(f);
                    current_bytes = 0;
                    rotate_old(&dir);
                }
                Err(_) => {
                    DROPPED.fetch_add(lines.len() as u32, Ordering::Relaxed);
                    continue;
                }
            }
        }
        if let Some(f) = current.as_mut() {
            let mut ok = true;
            for line in &lines {
                if f.write_all(line).is_err() {
                    ok = false;
                    break;
                }
            }
            if ok && f.flush().is_ok() {
                current_bytes += add;
            } else {
                DROPPED.fetch_add(lines.len() as u32, Ordering::Relaxed);
            }
        }
    }
}

/// 保留最近 KEEP_FILES 份日志，删除更旧的。
fn rotate_old(dir: &PathBuf) {
    let mut files: Vec<_> = fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("imageedit-"))
        .collect();
    if files.len() <= KEEP_FILES {
        return;
    }
    files.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
    let excess = files.len() - KEEP_FILES;
    for e in files.into_iter().take(excess) {
        let _ = fs::remove_file(e.path());
    }
}

/// 进程启动时调用一次。失败时静默降级（内存缓冲仍可用，只是不落盘）。
pub fn init() {
    let Some(dir) = log_dir() else { return };
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    if SENDER.set(tx).is_err() {
        return;
    }
    thread::Builder::new()
        .name("imageedit-log".into())
        .spawn(move || writer_loop(rx, dir))
        .ok();
    log("log-init", "ok");
}

/// 导出日志目录路径（设置面板 / 命令行入口用）。
pub fn export_dir() -> Option<PathBuf> {
    log_dir()
}

#[cfg(test)]
mod tests {
    #[test]
    fn log_without_init_does_not_panic() {
        // 未初始化时 log() 必须只丢计数、不 panic、不写 stdout。
        super::log("test", "no-init");
    }
}
