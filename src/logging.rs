use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::AppConfig;

static LOG_ENABLED: AtomicBool = AtomicBool::new(true);
static CONSOLE_ECHO: AtomicBool = AtomicBool::new(false);
static LOG_LOCK: Mutex<()> = Mutex::new(());

pub fn init_logging(enabled: bool, console_echo: bool) {
    LOG_ENABLED.store(enabled, Ordering::Relaxed);
    CONSOLE_ECHO.store(console_echo, Ordering::Relaxed);
}

pub fn log_info(msg: &str) {
    write_log("INFO", msg);
}

pub fn log_warn(msg: &str) {
    write_log("WARN", msg);
}

fn write_log(level: &str, msg: &str) {
    let echo = CONSOLE_ECHO.load(Ordering::Relaxed);
    let file_on = LOG_ENABLED.load(Ordering::Relaxed);
    if !echo && !file_on {
        return;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{ts}] [{level}] {msg}\n");
    if echo {
        let _ = std::io::stdout().write_all(line.as_bytes());
        let _ = std::io::stdout().flush();
    }
    if file_on {
        let _guard = LOG_LOCK.lock().ok();
        let path = AppConfig::log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > 2 * 1024 * 1024 {
                let _ = std::fs::remove_file(&path);
            }
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}
