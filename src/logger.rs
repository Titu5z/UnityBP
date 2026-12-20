use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::Mutex;

use chrono::Local;

use crate::models::{LogEntry, LogLevel, WorkerMsg};

pub struct RecoveryLogger {
    tx: Sender<WorkerMsg>,
    file: Mutex<Option<BufWriter<File>>>,
    log_path: Option<PathBuf>,
}

impl RecoveryLogger {
    pub fn new(tx: Sender<WorkerMsg>, output_dir: &Path) -> Self {
        let logs_dir = output_dir.join("Logs");
        let _ = fs::create_dir_all(&logs_dir);
        let stamp = Local::now().format("%Y%m%d_%H%M%S");
        let path = logs_dir.join(format!("recovery_log_{stamp}.log"));
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .ok()
            .map(BufWriter::new);
        let log_path = if file.is_some() { Some(path) } else { None };
        Self {
            tx,
            file: Mutex::new(file),
            log_path,
        }
    }

    pub fn log_path(&self) -> Option<PathBuf> {
        self.log_path.clone()
    }

    pub fn log(&self, level: LogLevel, message: impl Into<String>) {
        let timestamp = Local::now().format("%H:%M:%S").to_string();
        let message = message.into();
        if let Ok(mut guard) = self.file.lock() {
            if let Some(writer) = guard.as_mut() {
                let _ = writeln!(writer, "[{timestamp}] [{:4}] {message}", level.label());
            }
        }
        let _ = self.tx.send(WorkerMsg::Log(LogEntry {
            timestamp,
            level,
            message,
        }));
    }

    pub fn info(&self, message: impl Into<String>) {
        self.log(LogLevel::Info, message);
    }

    pub fn ok(&self, message: impl Into<String>) {
        self.log(LogLevel::Ok, message);
    }

    pub fn warn(&self, message: impl Into<String>) {
        self.log(LogLevel::Warn, message);
    }

    pub fn skip(&self, message: impl Into<String>) {
        self.log(LogLevel::Skip, message);
    }

    pub fn error(&self, message: impl Into<String>) {
        self.log(LogLevel::Error, message);
    }

    pub fn flush(&self) {
        if let Ok(mut guard) = self.file.lock() {
            if let Some(writer) = guard.as_mut() {
                let _ = writer.flush();
            }
        }
    }
}
