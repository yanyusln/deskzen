//! A logger that appends to `%APPDATA%\DeskZen\logs\deskzen.log` and to stderr.
//!
//! The desktop-layer behaviour (z-order, Show desktop, Explorer restarts) can only be judged
//! from what happened over time on a real desktop, so every state change goes here.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use log::{LevelFilter, Log, Metadata, Record};

struct FileLogger {
    file: Mutex<Option<File>>,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("{} [{}] [{}] {}\n", timestamp(), record.level(), record.target(), record.args());
        if cfg!(debug_assertions) {
            eprint!("{line}");
        }
        if let Ok(mut guard) = self.file.lock() {
            if let Some(file) = guard.as_mut() {
                let _ = file.write_all(line.as_bytes());
            }
        }
    }

    fn flush(&self) {
        if let Ok(mut guard) = self.file.lock() {
            if let Some(file) = guard.as_mut() {
                let _ = file.flush();
            }
        }
    }
}

fn timestamp() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs();
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // Days since 1970-01-01 to y-m-d (civil-from-days).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// `%APPDATA%\DeskZen`.
pub fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("DeskZen")
}

/// Rotate the log at startup once it passes 4 MB, keeping one `.old` copy. The desktop-layer
/// log is written to every 3 s by the watcher, so without a cap it grows without bound.
fn rotate(path: &PathBuf) {
    const MAX: u64 = 4 * 1024 * 1024;
    if std::fs::metadata(path).map(|m| m.len()).unwrap_or(0) <= MAX {
        return;
    }
    let old = path.with_extension("log.old");
    let _ = std::fs::remove_file(&old);
    if std::fs::rename(path, &old).is_err() {
        // A stale handle kept the file open: truncate in place instead.
        let _ = OpenOptions::new().write(true).truncate(true).open(path);
    }
}

pub fn init() {
    let level = if cfg!(debug_assertions) { LevelFilter::Debug } else { LevelFilter::Info };
    let log_path = data_dir().join("logs").join("deskzen.log");
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    rotate(&log_path);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .ok();
    let logger = Box::new(FileLogger { file: Mutex::new(file) });
    let _ = log::set_boxed_logger(logger);
    log::set_max_level(level);
    log::info!("---- DeskZen start (pid {}) ----", std::process::id());
}
