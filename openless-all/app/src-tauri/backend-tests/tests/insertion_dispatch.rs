//! Execute the production macOS dispatch sequence with controlled OS boundaries.
//! Clipboard values here are synthetic; no user app, clipboard or keys are used.
#![allow(dead_code)]
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

#[path = "../../src/failure_cases.rs"]
mod failure_cases;
static TEST_LOG_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
fn log_dir_path() -> std::path::PathBuf {
    TEST_LOG_DIR.get().unwrap().clone()
}

mod types {
    #[derive(Clone, Copy)]
    pub struct PasteShortcut;
    #[derive(Debug, PartialEq, Eq)]
    pub enum InsertStatus {
        Failed,
        CopiedFallback,
        PasteSent,
    }
}
use types::{InsertStatus, PasteShortcut};

struct OsState {
    permission: bool,
    secure: bool,
    copy_fails: bool,
    paste_fails: bool,
    actions: Vec<&'static str>,
}
static OS: Mutex<OsState> = Mutex::new(OsState {
    permission: true,
    secure: false,
    copy_fails: false,
    paste_fails: false,
    actions: Vec::new(),
});
mod permissions {
    pub enum PermissionStatus {
        Granted,
        Denied,
    }
    pub fn check_accessibility() -> PermissionStatus {
        let mut state = super::OS.lock().unwrap();
        state.actions.push("permission");
        if state.permission {
            PermissionStatus::Granted
        } else {
            PermissionStatus::Denied
        }
    }
}
mod unicode_keystroke {
    pub fn is_secure_input_enabled() -> bool {
        let mut state = super::OS.lock().unwrap();
        state.actions.push("secure");
        state.secure
    }
}
struct RestorePlan {
    previous_text: Option<String>,
    previous_generation: Option<i64>,
    generation: Option<i64>,
}
fn copy_to_clipboard_with_restore_plan(_: &str) -> Result<RestorePlan, String> {
    let mut state = OS.lock().unwrap();
    state.actions.push("copy");
    if state.copy_fails {
        return Err("PRIVATE OS ERROR".into());
    }
    Ok(RestorePlan {
        previous_text: Some("PRIVATE PREVIOUS CLIPBOARD".into()),
        previous_generation: Some(1),
        generation: Some(2),
    })
}
fn simulate_paste_with_target(current: impl FnOnce() -> bool) -> Result<(), String> {
    let mut state = OS.lock().unwrap();
    state.actions.push("paste");
    if state.paste_fails || !current() {
        Err("PRIVATE PASTE ERROR".into())
    } else {
        Ok(())
    }
}
fn remember_pending_clipboard_restore_generation(
    previous: Option<String>,
    _: Option<i64>,
    _: Option<i64>,
    _: bool,
) -> (u64, Option<String>) {
    OS.lock().unwrap().actions.push("remember");
    (1, previous)
}
fn restore_clipboard_after_delay(_: RestorePlan, _: Option<String>, _: u64, delay: Duration) {
    assert!(delay.is_zero());
    OS.lock().unwrap().actions.push("rollback");
}
fn schedule_clipboard_restore(_: RestorePlan) {
    OS.lock().unwrap().actions.push("restore");
}
fn insertion_success_status() -> InsertStatus {
    InsertStatus::PasteSent
}

#[path = "../../src/insertion_dispatch.rs"]
mod production_dispatch;

#[test]
fn dispatch_rejections_keep_the_frozen_session_and_app_without_changing_os_actions() {
    let directory = tempfile::tempdir().unwrap();
    TEST_LOG_DIR.set(directory.path().into()).unwrap();
    let cases = [
        (
            false,
            true,
            false,
            false,
            false,
            Some("com.openai.codex"),
            "target_changed",
            vec![],
        ),
        (
            true,
            false,
            false,
            false,
            false,
            Some("com.openai.codex"),
            "accessibility_denied",
            vec!["permission"],
        ),
        (
            true,
            true,
            true,
            false,
            false,
            Some("com.openai.codex"),
            "secure_input_active",
            vec!["permission", "secure"],
        ),
        (
            true,
            true,
            false,
            true,
            false,
            Some("com.openai.codex"),
            "clipboard_write_failed",
            vec!["permission", "secure", "copy"],
        ),
        (
            true,
            true,
            false,
            false,
            true,
            Some("com.openai.codex"),
            "paste_dispatch_failed",
            vec![
                "permission",
                "secure",
                "copy",
                "paste",
                "remember",
                "rollback",
            ],
        ),
        (
            true,
            false,
            false,
            false,
            false,
            None,
            "accessibility_denied",
            vec!["permission"],
        ),
    ];
    let mut expected = Vec::new();
    for (target_current, permission, secure, copy_fails, paste_fails, bundle, reason, actions) in
        cases
    {
        *OS.lock().unwrap() = OsState {
            permission,
            secure,
            copy_fails,
            paste_fails,
            actions: Vec::new(),
        };
        let session = uuid::Uuid::new_v4();
        assert_eq!(
            production_dispatch::insert_guarded(
                "PRIVATE TRANSCRIPT",
                true,
                PasteShortcut,
                || target_current,
                Some(session),
                bundle
            ),
            InsertStatus::Failed
        );
        assert_eq!(
            OS.lock().unwrap().actions,
            actions,
            "a rejected dispatch must not run additional OS effects"
        );
        expected.push((
            session,
            reason,
            if bundle.is_some() { "codex" } else { "unknown" },
        ));
    }
    let path = directory.path().join("failure-cases.jsonl");
    let deadline = Instant::now() + Duration::from_secs(2);
    let events = loop {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            !text.contains("PRIVATE"),
            "transcript, clipboard and raw OS errors must stay outside diagnostics"
        );
        let events: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        if events.len() == expected.len() {
            break events;
        }
        assert!(
            Instant::now() < deadline,
            "queued dispatch diagnostics were not flushed"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    for (event, (session, reason, app)) in events.iter().zip(expected) {
        assert_eq!(event["phase"], "dispatch");
        assert_eq!(event["session_id"], session.to_string());
        assert_eq!(event["reason"], reason);
        assert_eq!(event["target_app"], app);
        assert_eq!(event.as_object().unwrap().len(), 7);
    }
    for restore in [false, true] {
        *OS.lock().unwrap() = OsState {
            permission: true,
            secure: false,
            copy_fails: false,
            paste_fails: false,
            actions: Vec::new(),
        };
        assert_eq!(
            production_dispatch::insert_guarded(
                "PRIVATE TRANSCRIPT",
                restore,
                PasteShortcut,
                || true,
                Some(uuid::Uuid::new_v4()),
                Some("com.openai.codex")
            ),
            InsertStatus::PasteSent
        );
        let mut expected = vec!["permission", "secure", "copy", "paste"];
        if restore {
            expected.push("restore");
        }
        assert_eq!(OS.lock().unwrap().actions, expected);
    }
    OS.lock().unwrap().actions.clear();
    assert_eq!(
        production_dispatch::insert_guarded(
            "",
            true,
            PasteShortcut,
            || true,
            Some(uuid::Uuid::new_v4()),
            Some("com.openai.codex")
        ),
        InsertStatus::CopiedFallback
    );
    assert!(
        OS.lock().unwrap().actions.is_empty(),
        "empty output must retain its existing no-OS-effect path"
    );
}
