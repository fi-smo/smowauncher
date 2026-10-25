//! Tiny file logger (no extra dependencies). Log file: `%LOCALAPPDATA%\Smowauncher\smowauncher.log`.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};

struct FileLogger {
    file: Mutex<File>,
}

static LOGGER: OnceLock<FileLogger> = OnceLock::new();

/// Local wall-clock time, so log lines can be matched with what happened on the machine.
fn timestamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

impl log::Log for FileLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info || metadata.target().starts_with("smowauncher")
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format!("[{}] {:<5} {}\n", timestamp(), record.level(), record.args());
        if let Ok(mut f) = self.file.lock() {
            let _ = f.write_all(line.as_bytes());
        }
        if cfg!(debug_assertions) {
            eprint!("{line}");
        }
    }

    fn flush(&self) {
        if let Ok(mut f) = self.file.lock() {
            let _ = f.flush();
        }
    }
}

/// `name` distinguishes the main process from helper processes (e.g. the indexer).
/// A log over 1 MB is moved to `<name>.old.log` first, so the previous run stays readable.
pub fn init(name: &str) {
    let dir = crate::paths::data_dir();
    let path = dir.join(format!("{name}.log"));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1024 * 1024) {
        let old = dir.join(format!("{name}.old.log"));
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&path, &old);
    }
    open(&path);
}

/// Appends to `<name>.log` without ever rotating it: for a process that shares the log with
/// the running instance (a second launch), which must not move the file out from under it.
pub fn attach(name: &str) {
    open(&crate::paths::data_dir().join(format!("{name}.log")));
}

fn open(path: &std::path::Path) {
    let Ok(file) = OpenOptions::new().create(true).append(true).open(path) else { return };
    let logger = LOGGER.get_or_init(|| FileLogger { file: Mutex::new(file) });
    let _ = log::set_logger(logger);
    log::set_max_level(if cfg!(debug_assertions) { log::LevelFilter::Debug } else { log::LevelFilter::Info });
}
