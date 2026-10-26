//! Opt-in diagnostics deliberately omit log messages: upstream messages may contain speech.
use std::{fs::File, io::Write, path::PathBuf, sync::{atomic::{AtomicBool, Ordering}, Mutex, OnceLock}};

static LOGGER: OnceLock<MetadataLogger> = OnceLock::new();
fn logger() -> &'static MetadataLogger { LOGGER.get_or_init(||MetadataLogger::new(crate::log_dir_path())) }
pub fn configure(enabled: bool) {
    logger().configure(enabled);
}
struct MetadataLogger { enabled: AtomicBool, file: Mutex<Option<File>>, directory: PathBuf }
impl MetadataLogger {
    fn new(directory: PathBuf) -> Self { Self { enabled: AtomicBool::new(false), file:Mutex::new(None), directory } }
    fn configure(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
        if !enabled { *self.file.lock().unwrap_or_else(|e|e.into_inner()) = None; }
    }
}
impl log::Log for MetadataLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        self.enabled.load(Ordering::Acquire) && metadata.level() <= log::Level::Info
    }
    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) { return; }
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if !self.enabled.load(Ordering::Acquire) { return; }
        if file.as_ref().is_some_and(|file| file.metadata().is_ok_and(|m|m.len() > 2 * 1024 * 1024)) { *file = None; }
        if file.is_none() {
            let dir = &self.directory;
            if std::fs::create_dir_all(&dir).is_err() { return; }
            let path = dir.join("speak-more-diagnostics.log");
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > 2 * 1024 * 1024) {
                let _ = std::fs::rename(&path, dir.join("speak-more-diagnostics.previous.log"));
            }
            *file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
        }
        if let Some(file) = file.as_mut() {
            // Never format record.args(), module_path(), file(), or user-controlled data.
            let _ = writeln!(file, "{} level={}", chrono::Utc::now().to_rfc3339(), record.level());
        }
    }
    fn flush(&self) {
        if let Some(file) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { let _ = file.flush(); }
    }
}
pub fn init() {
    let _ = log::set_logger(logger());
    log::set_max_level(log::LevelFilter::Info);
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Log;
    #[test]
    fn diagnostics_never_format_speech_or_secrets_and_off_does_not_write() {
        let directory = std::env::temp_dir().join(format!("speak-more-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let logger = MetadataLogger::new(directory.clone());
        let record = log::Record::builder().level(log::Level::Info)
            .target("private-project-secret")
            .args(format_args!("SPEECH-PRIVATE API-KEY-PRIVATE"))
            .build();
        logger.log(&record);
        assert!(!directory.exists());
        logger.configure(true);
        logger.log(&record); logger.flush();
        let path = directory.join("speak-more-diagnostics.log");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("level=INFO"));
        for private in ["SPEECH-PRIVATE", "API-KEY-PRIVATE", "private-project-secret"] { assert!(!text.contains(private)); }
        logger.configure(false);
        logger.log(&record);
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
        let _ = std::fs::remove_dir_all(directory);
    }
}
