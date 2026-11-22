//! Speak More crash safe-mode state, panic latch, and minimal recovery surface.
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{Manager, State, Webview};

const BOOT_STATE_FILE: &str = "boot-state.json";
const CRASH_LOG_FILE: &str = "last-crash.log";
pub(crate) const CRASH_LOOP_THRESHOLD: u32 = 2;
pub(crate) const RELEASES_URL: &str =
    "https://github.com/2023liushuya-lab/speak-more-downloads/releases";
const MAX_CRASH_SUMMARY_CHARS: usize = 240;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BootState {
    pub consecutive_unclean_boots: u32,
    pub last_crash_message: Option<String>,
    pub last_crash_at_unix: Option<u64>,
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SafeModeStatus {
    pub active: bool,
    pub reason: Option<String>,
    pub consecutive_failures: u32,
    pub last_crash_summary: Option<String>,
    pub app_version: String,
    pub log_dir: String,
    pub data_dir: Option<String>,
    pub releases_url: String,
}

pub(crate) struct SafeModeState {
    log_dir: PathBuf,
    data_dir: Option<PathBuf>,
    status: parking_lot::Mutex<SafeModeStatus>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn sanitize_crash_message(raw: &str) -> String {
    let mut cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\n' | '\r' | '\t') {
                ' '
            } else {
                ch
            }
        })
        .collect();
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            cleaned = cleaned.replace(&home, "~");
        }
    }
    let normalized = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for ch in normalized.chars() {
        if out.chars().count() >= MAX_CRASH_SUMMARY_CHARS {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn boot_state_path(log_dir: &Path) -> PathBuf {
    log_dir.join(BOOT_STATE_FILE)
}

fn load_boot_state(log_dir: &Path) -> BootState {
    let path = boot_state_path(log_dir);
    let Ok(bytes) = fs::read(path) else {
        return BootState::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn write_boot_state_atomic(log_dir: &Path, state: &BootState) -> Result<(), String> {
    fs::create_dir_all(log_dir).map_err(|e| e.to_string())?;
    let target = boot_state_path(log_dir);
    let tmp = log_dir.join(format!(
        "{BOOT_STATE_FILE}.tmp-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let payload = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    fs::write(&tmp, payload).map_err(|e| e.to_string())?;
    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    Ok(())
}

fn record_panic_to_disk(log_dir: &Path, app_version: &str, raw_summary: &str) {
    let summary = sanitize_crash_message(raw_summary);
    let now = unix_now();
    let mut state = load_boot_state(log_dir);
    if state.consecutive_unclean_boots == 0 {
        state.consecutive_unclean_boots = 1;
    }
    state.last_crash_message = Some(summary.clone());
    state.last_crash_at_unix = Some(now);
    state.app_version = app_version.to_string();
    let _ = write_boot_state_atomic(log_dir, &state);
    let _ = fs::create_dir_all(log_dir);
    let line = format!("[{now}] v{app_version} panic: {summary}\n");
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join(CRASH_LOG_FILE))
        .and_then(|mut file| std::io::Write::write_all(&mut file, line.as_bytes()));
}

pub(crate) fn install_panic_hook(log_dir: PathBuf, app_version: &'static str) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = if let Some(msg) = info.payload().downcast_ref::<&str>() {
            (*msg).to_string()
        } else if let Some(msg) = info.payload().downcast_ref::<String>() {
            msg.clone()
        } else {
            "unknown panic".to_string()
        };
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown-location".to_string());
        record_panic_to_disk(&log_dir, app_version, &format!("{location}: {payload}"));
        previous(info);
    }));
}

impl SafeModeState {
    pub(crate) fn initialize(
        log_dir: PathBuf,
        data_dir: Option<PathBuf>,
        args: &[String],
        env_safe_mode: bool,
        app_version: &str,
    ) -> Self {
        let mut boot = load_boot_state(&log_dir);
        let manual_flag = args.iter().any(|arg| arg == "--safe-mode");
        let reason = if manual_flag {
            Some("manual".to_string())
        } else if env_safe_mode {
            Some("env".to_string())
        } else if boot.consecutive_unclean_boots >= CRASH_LOOP_THRESHOLD {
            Some("crash_loop".to_string())
        } else {
            None
        };
        let active = reason.is_some();
        let failures = boot.consecutive_unclean_boots;
        let crash_summary = boot.last_crash_message.clone();

        if !active {
            boot.consecutive_unclean_boots = boot.consecutive_unclean_boots.saturating_add(1);
            boot.app_version = app_version.to_string();
            if let Err(err) = write_boot_state_atomic(&log_dir, &boot) {
                log::warn!("[safe-mode] failed to arm boot latch: {err}");
            }
        }

        Self {
            status: parking_lot::Mutex::new(SafeModeStatus {
                active,
                reason,
                consecutive_failures: failures,
                last_crash_summary: crash_summary,
                app_version: app_version.to_string(),
                log_dir: log_dir.display().to_string(),
                data_dir: data_dir.as_ref().map(|p| p.display().to_string()),
                releases_url: RELEASES_URL.to_string(),
            }),
            log_dir,
            data_dir,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.status.lock().active
    }

    pub(crate) fn status(&self) -> SafeModeStatus {
        self.status.lock().clone()
    }

    pub(crate) fn mark_boot_healthy(&self) {
        let mut boot = load_boot_state(&self.log_dir);
        boot.consecutive_unclean_boots = 0;
        if let Err(err) = write_boot_state_atomic(&self.log_dir, &boot) {
            log::warn!("[safe-mode] failed to clear boot latch: {err}");
        }
        let mut status = self.status.lock();
        status.consecutive_failures = 0;
    }
}

pub(crate) fn reset_preferences_preserving_user_assets(
    data_dir: &Path,
    log_dir: &Path,
) -> Result<Option<PathBuf>, String> {
    let prefs_path = data_dir.join("preferences.json");
    let backup_path = if prefs_path.is_file() {
        let backup_dir = data_dir
            .join("backups")
            .join(format!("safe-mode-reset-{}", unix_now()));
        fs::create_dir_all(&backup_dir).map_err(|e| e.to_string())?;
        let dest = backup_dir.join("preferences.json");
        fs::copy(&prefs_path, &dest).map_err(|e| e.to_string())?;
        fs::remove_file(&prefs_path).map_err(|e| e.to_string())?;
        Some(dest)
    } else {
        None
    };

    let mut boot = load_boot_state(log_dir);
    boot.consecutive_unclean_boots = 0;
    write_boot_state_atomic(log_dir, &boot)?;
    Ok(backup_path)
}

fn main_window(webview: &Webview) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("仅主窗口可执行安全模式操作。".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn speak_more_safe_mode_status(
    webview: Webview,
    state: State<'_, Arc<SafeModeState>>,
) -> Result<SafeModeStatus, String> {
    main_window(&webview)?;
    Ok(state.status())
}

#[tauri::command]
pub(crate) fn speak_more_safe_mode_open_logs(
    webview: Webview,
    state: State<'_, Arc<SafeModeState>>,
) -> Result<(), String> {
    main_window(&webview)?;
    fs::create_dir_all(&state.log_dir).map_err(|e| e.to_string())?;
    crate::commands::open_path_in_file_manager(&state.log_dir)
}

#[tauri::command]
pub(crate) fn speak_more_safe_mode_reset_preferences(
    webview: Webview,
    state: State<'_, Arc<SafeModeState>>,
) -> Result<String, String> {
    main_window(&webview)?;
    let data_dir = state
        .data_dir
        .as_ref()
        .ok_or_else(|| "无法定位应用数据目录。".to_string())?;
    let backup = reset_preferences_preserving_user_assets(data_dir, &state.log_dir)?;
    state.mark_boot_healthy();
    Ok(match backup {
        Some(path) => format!(
            "已重置应用偏好并清除崩溃计数（词典与 Prompt 已保留；旧偏好备份在 {}）。",
            path.display()
        ),
        None => "已清除崩溃计数并确认默认偏好状态（词典与 Prompt 已保留）。".to_string(),
    })
}

#[tauri::command]
pub(crate) fn speak_more_safe_mode_exit_and_relaunch(
    webview: Webview,
    state: State<'_, Arc<SafeModeState>>,
) -> Result<(), String> {
    main_window(&webview)?;
    state.mark_boot_healthy();
    let app = webview.app_handle().clone();
    webview
        .app_handle()
        .run_on_main_thread(move || {
            if let Some(coordinator) =
                app.try_state::<std::sync::Arc<crate::coordinator::Coordinator>>()
            {
                coordinator.tauri_host().stop_native_capsule();
            }
            crate::prepare_for_restart(crate::restart_preparation::RestartIntent::Ordinary);
            app.restart();
        })
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dirs() -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "speak-more-safe-mode-test-{}",
            uuid::Uuid::new_v4()
        ));
        let log_dir = root.join("logs");
        let data_dir = root.join("data");
        fs::create_dir_all(&log_dir).unwrap();
        fs::create_dir_all(&data_dir).unwrap();
        (root, log_dir, data_dir)
    }

    #[test]
    fn repeated_unclean_boots_trigger_crash_loop_safe_mode_and_healthy_boot_resets() {
        let (root, log_dir, data_dir) = temp_dirs();
        let args = vec!["speak-more".to_string()];

        let boot1 = SafeModeState::initialize(
            log_dir.clone(),
            Some(data_dir.clone()),
            &args,
            false,
            "0.1.0-beta.4",
        );
        assert!(!boot1.is_active());

        // Simulate crash before mark_boot_healthy() -> second unclean boot arms counter = 2.
        let boot2 = SafeModeState::initialize(
            log_dir.clone(),
            Some(data_dir.clone()),
            &args,
            false,
            "0.1.0-beta.4",
        );
        assert!(!boot2.is_active());

        // Simulate panic persisted on boot2 -> third launch sees counter >= 2 and enters Safe Mode.
        record_panic_to_disk(&log_dir, "0.1.0-beta.4", "src/lib.rs:42:1: boom\nsecret");
        let boot3 = SafeModeState::initialize(
            log_dir.clone(),
            Some(data_dir.clone()),
            &args,
            false,
            "0.1.0-beta.4",
        );
        assert!(boot3.is_active());
        assert_eq!(boot3.status().reason.as_deref(), Some("crash_loop"));
        assert!(boot3
            .status()
            .last_crash_summary
            .as_deref()
            .unwrap()
            .contains("src/lib.rs:42:1: boom"));

        // Healthy reset clears latch -> next boot stays normal.
        boot3.mark_boot_healthy();
        let boot4 = SafeModeState::initialize(
            log_dir.clone(),
            Some(data_dir.clone()),
            &args,
            false,
            "0.1.0-beta.4",
        );
        assert!(!boot4.is_active());
        boot4.mark_boot_healthy();
        assert_eq!(load_boot_state(&log_dir).consecutive_unclean_boots, 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cli_flag_and_env_activate_safe_mode_without_incrementing_crash_latch() {
        let (root, log_dir, data_dir) = temp_dirs();
        let manual = SafeModeState::initialize(
            log_dir.clone(),
            Some(data_dir.clone()),
            &["speak-more".into(), "--safe-mode".into()],
            false,
            "0.1.0-beta.4",
        );
        assert!(manual.is_active());
        assert_eq!(manual.status().reason.as_deref(), Some("manual"));
        assert_eq!(load_boot_state(&log_dir).consecutive_unclean_boots, 0);

        let env_mode = SafeModeState::initialize(
            log_dir.clone(),
            Some(data_dir.clone()),
            &["speak-more".into()],
            true,
            "0.1.0-beta.4",
        );
        assert!(env_mode.is_active());
        assert_eq!(env_mode.status().reason.as_deref(), Some("env"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sanitize_crash_message_strips_control_chars_and_bounds_length() {
        let raw = format!("line1\nline2\t{}", "x".repeat(300));
        let cleaned = sanitize_crash_message(&raw);
        assert!(!cleaned.contains('\n'));
        assert!(!cleaned.contains('\t'));
        assert!(cleaned.ends_with('…'));
        assert!(cleaned.chars().count() <= MAX_CRASH_SUMMARY_CHARS + 1);
    }

    #[test]
    fn reset_preferences_backs_up_and_removes_prefs_while_keeping_vocab_and_prompt() {
        let (root, log_dir, data_dir) = temp_dirs();
        fs::write(data_dir.join("preferences.json"), b"{\"bad\":true}").unwrap();
        fs::write(data_dir.join("vocabulary.json"), b"[\"OpenLess\"]").unwrap();
        fs::write(data_dir.join("style_packs.json"), b"{\"prompt\":\"keep\"}").unwrap();
        record_panic_to_disk(&log_dir, "0.1.0-beta.4", "crash");

        let backup = reset_preferences_preserving_user_assets(&data_dir, &log_dir)
            .unwrap()
            .expect("backup created");
        assert!(!data_dir.join("preferences.json").exists());
        assert_eq!(fs::read_to_string(&backup).unwrap(), "{\"bad\":true}");
        assert_eq!(
            fs::read_to_string(data_dir.join("vocabulary.json")).unwrap(),
            "[\"OpenLess\"]"
        );
        assert_eq!(
            fs::read_to_string(data_dir.join("style_packs.json")).unwrap(),
            "{\"prompt\":\"keep\"}"
        );
        assert_eq!(load_boot_state(&log_dir).consecutive_unclean_boots, 0);

        let _ = fs::remove_dir_all(&root);
    }
}
