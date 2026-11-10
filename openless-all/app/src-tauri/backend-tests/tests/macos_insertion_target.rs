//! Exercise the production insertion adapter, replacing only the OS AX boundary.
//! No real applications, microphone, clipboard, or keystrokes are accessed.
#![allow(dead_code, non_snake_case, non_upper_case_globals)]
#[path = "../../src/host_document/privacy_gate.rs"]
mod privacy_gate;
use privacy_gate::{evaluate_insertion_gate, is_terminal_bundle_id, BlockReason, GateInputs};
#[path = "../../src/host_document/dictation_guard.rs"]
mod dictation_guard;
#[path = "../../src/host_document/stop_target.rs"]
mod stop_target;
use openless_core::host_document::{
    utf16_offset_to_char_offset, window_around_cursor, DocumentWindow,
};
mod types {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum InsertStatus {
        PasteSent,
        Inserted,
        Failed,
    }
}
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
static TEST_LOCK: Mutex<()> = Mutex::new(());
static STRICT_READS: AtomicUsize = AtomicUsize::new(0);
static FOCUS_CHANGE_ON_BODY_READ: AtomicUsize = AtomicUsize::new(0);
#[derive(Clone)]
struct OsState {
    pid: i32,
    window: usize,
    element: usize,
    bundle: &'static str,
    role: &'static str,
    secure: bool,
    range: Option<(isize, isize)>,
}
static OS: Mutex<OsState> = Mutex::new(OsState {
    pid: 42,
    window: 20,
    element: 10,
    bundle: "com.apple.Terminal",
    role: "AXTextArea",
    secure: false,
    range: None,
});
mod selection {
    use super::*;
    #[derive(Clone)]
    pub struct SelectionInsertionTarget {
        pub pid: i32,
        pub bundle: String,
    }
    pub fn bundle_id_for_target(t: &SelectionInsertionTarget) -> Option<String> {
        Some(t.bundle.clone())
    }
    pub fn current_front_app_pid() -> Option<i32> {
        Some(OS.lock().unwrap().pid)
    }
    pub fn selection_insertion_target_is_current(t: &SelectionInsertionTarget) -> bool {
        current_front_app_pid() == Some(t.pid)
    }
}
#[path = "macos/insertion_os.rs"]
mod macos;

use macos::insertion_target::{
    apply_dictation_target, capture_dictation_target, capture_dictation_target_at_stop,
};
fn reset(bundle: &'static str) -> selection::SelectionInsertionTarget {
    *OS.lock().unwrap() = OsState {
        pid: 42,
        window: 20,
        element: 10,
        bundle,
        role: "AXTextArea",
        secure: false,
        range: None,
    };
    STRICT_READS.store(0, Ordering::SeqCst);
    FOCUS_CHANGE_ON_BODY_READ.store(0, Ordering::SeqCst);
    selection::SelectionInsertionTarget {
        pid: 42,
        bundle: bundle.into(),
    }
}
#[test]
fn terminal_pastes_without_any_document_read_or_supported_notifications() {
    let _lock = TEST_LOCK.lock().unwrap();
    let target = capture_dictation_target(reset("com.apple.Terminal")).unwrap();
    assert!(target.is_terminal());
    assert_eq!(
        STRICT_READS.load(Ordering::SeqCst),
        0,
        "terminal must never enter document reader"
    );
    let result = apply_dictation_target(&target, "fixture", |current| {
        assert!(current());
        types::InsertStatus::PasteSent
    })
    .unwrap();
    assert_eq!(result, types::InsertStatus::PasteSent);
    assert!(apply_dictation_target(&target, "fixture", |_| panic!("duplicate paste")).is_err());
}
#[test]
fn incomplete_electron_text_control_can_paste_without_full_text() {
    let _lock = TEST_LOCK.lock().unwrap();
    let target = capture_dictation_target(reset("com.openai.codex")).unwrap();
    assert!(!target.is_terminal());
    assert_eq!(
        apply_dictation_target(&target, "fixture", |current| {
            assert!(current());
            types::InsertStatus::PasteSent
        })
        .unwrap(),
        types::InsertStatus::PasteSent
    );
}
#[test]
fn changed_window_element_app_or_secure_input_never_calls_paste() {
    let _lock = TEST_LOCK.lock().unwrap();
    for change in 0..4 {
        let target = capture_dictation_target(reset("com.apple.Terminal")).unwrap();
        {
            let mut s = OS.lock().unwrap();
            match change {
                0 => s.window = 21,
                1 => s.element = 11,
                2 => s.pid = 43,
                _ => s.secure = true,
            }
        }
        assert!(apply_dictation_target(&target, "fixture", |_| panic!("unsafe paste")).is_err());
        drop(target);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
#[test]
fn observed_focus_loss_remains_invalid_after_returning_to_original_target() {
    let _lock = TEST_LOCK.lock().unwrap();
    let target = capture_dictation_target(reset("com.apple.Terminal")).unwrap();
    OS.lock().unwrap().element = 11;
    std::thread::sleep(std::time::Duration::from_millis(100));
    OS.lock().unwrap().element = 10;
    assert!(
        apply_dictation_target(&target, "fixture", |_| panic!("paste after focus loss")).is_err()
    );
}
#[test]
fn caret_changes_block_regular_editors_but_terminal_output_ranges_do_not() {
    let _lock = TEST_LOCK.lock().unwrap();
    for terminal in [false, true] {
        let selection = reset(if terminal {
            "com.apple.Terminal"
        } else {
            "com.apple.TextEdit"
        });
        OS.lock().unwrap().range = Some((10, 0));
        let target = capture_dictation_target(selection).unwrap();
        OS.lock().unwrap().range = Some((11, 0));
        let result = apply_dictation_target(&target, "fixture", |current| {
            assert!(terminal);
            assert!(current());
            types::InsertStatus::PasteSent
        });
        assert_eq!(result.is_ok(), terminal);
        drop(target);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
#[test]
fn password_or_non_input_focus_is_never_captured() {
    let _lock = TEST_LOCK.lock().unwrap();
    for role in ["AXSecureTextField", "AXButton", "AXGroup"] {
        let selection = reset("com.apple.Terminal");
        OS.lock().unwrap().role = role;
        assert!(capture_dictation_target(selection).is_err());
    }
}

#[test]
fn stopped_terminal_target_keeps_the_identity_guard_without_reading_scrollback() {
    let _lock = TEST_LOCK.lock().unwrap();
    let target = capture_dictation_target_at_stop(reset("com.apple.Terminal")).unwrap();
    assert_eq!(STRICT_READS.load(Ordering::SeqCst), 0);
    assert!(target.captured_cursor_window(600).is_none());
    assert_eq!(STRICT_READS.load(Ordering::SeqCst), 0);
    assert_eq!(
        apply_dictation_target(&target, "fixture", |current| {
            assert!(current());
            types::InsertStatus::PasteSent
        })
        .unwrap(),
        types::InsertStatus::PasteSent
    );
}

#[test]
fn stop_does_not_recapture_a_sibling_when_the_strict_read_loses_its_original_focus() {
    let _lock = TEST_LOCK.lock().unwrap();
    let selection = reset("com.openai.codex");
    FOCUS_CHANGE_ON_BODY_READ.store(11, Ordering::SeqCst);
    let result = capture_dictation_target_at_stop(selection);
    assert!(matches!(result, Err(reason) if reason == "dictationTargetElementChanged"));
    assert_eq!(STRICT_READS.load(Ordering::SeqCst), 1);
    assert_eq!(OS.lock().unwrap().element, 11);
}

#[test]
fn stopped_incomplete_editor_uses_only_its_frozen_focus_and_no_document_context() {
    let _lock = TEST_LOCK.lock().unwrap();
    let target = capture_dictation_target_at_stop(reset("com.openai.codex")).unwrap();
    let reads = STRICT_READS.load(Ordering::SeqCst);
    assert!(target.captured_cursor_window(600).is_none());
    assert_eq!(STRICT_READS.load(Ordering::SeqCst), reads);
    OS.lock().unwrap().element = 11;
    assert!(apply_dictation_target(&target, "fixture", |_| panic!(
        "stop must not redirect to a sibling"
    ))
    .is_err());
}
