use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const RENAME_ACK: &str = "imageedit-rename-ok";
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);

pub fn rename_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(|root| PathBuf::from(root).join("ImageEdit"))
        .unwrap_or_else(|| std::env::temp_dir().join("ImageEdit"))
}

pub fn rename_port_file() -> PathBuf {
    rename_dir().join("rename_port")
}

pub fn rename_lock_file() -> PathBuf {
    rename_dir().join("rename.lock")
}

static PENDING_FILES: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
static INITIAL_MODE: OnceLock<Mutex<String>> = OnceLock::new();
static SERVER_RUNNING: AtomicBool = AtomicBool::new(false);

pub fn pending_files() -> &'static Mutex<Vec<PathBuf>> {
    PENDING_FILES.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn initial_mode() -> &'static Mutex<String> {
    INITIAL_MODE.get_or_init(|| Mutex::new("sort".to_string()))
}

/// Try to hand off files to an already-running Batch Rename instance.
/// Returns true if the other instance accepted the files, so this process can exit.
pub fn try_handoff(mode: &str, paths: &[PathBuf]) -> bool {
    let port_file = rename_port_file();
    let Ok(content) = std::fs::read_to_string(&port_file) else {
        return false;
    };
    let Some(port) = content
        .lines()
        .next()
        .and_then(|l| l.trim().parse::<u16>().ok())
    else {
        return false;
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
    let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));

    let _ = stream.write_all(format!("MODE\t{mode}\n").as_bytes());
    for path in paths {
        let line = format!("FILE\t{}\n", path.to_string_lossy());
        if stream.write_all(line.as_bytes()).is_err() {
            return false;
        }
    }
    let _ = stream.write_all(b"DONE\n");

    let mut ack = String::new();
    if BufReader::new(&stream).read_line(&mut ack).is_err() {
        return false;
    }
    ack.trim() == RENAME_ACK
}

/// Starts the batch rename server in this process.
/// Listens on an ephemeral localhost port and queues incoming files.
pub fn start_server() -> Option<u16> {
    if SERVER_RUNNING.swap(true, Ordering::SeqCst) {
        return None;
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
    let port = listener.local_addr().ok()?.port();

    let _ = std::fs::create_dir_all(rename_dir());
    let _ = std::fs::write(
        rename_port_file(),
        format!("{port}\n{}\n", std::process::id()),
    );

    std::thread::Builder::new()
        .name("imageedit-rename-ipc".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let Ok(stream_clone) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(stream_clone);
                let mut received_paths = Vec::new();
                let mut mode_to_set = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line.is_empty() {
                        break;
                    }
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if trimmed == "DONE" {
                        break;
                    }
                    if let Some(m) = trimmed.strip_prefix("MODE\t") {
                        if !m.is_empty() {
                            mode_to_set = Some(m.to_string());
                        }
                    } else if let Some(p) = trimmed.strip_prefix("FILE\t") {
                        let path = PathBuf::from(p);
                        if path.exists() {
                            received_paths.push(path);
                        }
                    } else if !trimmed.is_empty() {
                        let path = PathBuf::from(trimmed);
                        if path.exists() {
                            received_paths.push(path);
                        }
                    }
                }
                if let Some(mode) = mode_to_set {
                    if let Ok(mut m) = initial_mode().lock() {
                        *m = mode;
                    }
                }
                if !received_paths.is_empty() {
                    if let Ok(mut q) = pending_files().lock() {
                        for p in received_paths {
                            if !q.contains(&p) {
                                q.push(p);
                            }
                        }
                    }
                }
                let _ = stream.write_all(format!("{RENAME_ACK}\n").as_bytes());
            }
        })
        .ok();

    Some(port)
}

pub fn stop_server() {
    SERVER_RUNNING.store(false, Ordering::SeqCst);
    let _ = std::fs::remove_file(rename_port_file());
    let _ = std::fs::remove_file(rename_lock_file());
}

/// Drains all currently queued pending paths.
pub fn drain_pending_files() -> Vec<PathBuf> {
    if let Ok(mut q) = pending_files().lock() {
        std::mem::take(&mut *q)
    } else {
        Vec::new()
    }
}
