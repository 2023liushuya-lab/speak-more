//! Production focus acquisition policy with OS queries replaced at the boundary.
//! Never reads a real app, clipboard, document, microphone or credential.
#![allow(dead_code)]
#[path = "../../src/host_document/focus_capture.rs"]
mod focus_capture;
use focus_capture::{checked_focused_candidate, CaptureStop};
use focus_capture::{resolve_focused_candidate, FocusInitialization};
use std::cell::Cell;

#[test]
fn deepseek_can_initialize_its_missing_electron_focus_tree() {
    assert!(focus_capture::allows_accessibility_initialization(
        Some("com.deepseek.dsh"),
        Some("com.deepseek.dsh"),
    ));
}

#[test]
fn accessibility_requests_never_cross_to_a_different_or_unknown_owner() {
    for (front, owner) in [
        (Some("com.deepseek.dsh"), Some("com.openai.codex")),
        (Some("com.openai.codex"), Some("com.deepseek.dsh")),
        (Some("com.deepseek.dsh"), None),
        (Some(""), Some("")),
        (None, None),
    ] {
        assert!(!focus_capture::allows_accessibility_initialization(
            front, owner
        ));
    }
    assert!(focus_capture::allows_accessibility_initialization(
        Some("com.openai.codex"),
        Some("com.openai.codex")
    ));
}

#[test]
fn compatibility_is_not_restricted_by_application_name() {
    for name in [
        "test.native.editor",
        "test.browser",
        "test.electron.host",
        "test.new.editor",
    ] {
        assert!(
            focus_capture::allows_accessibility_initialization(Some(name), Some(name)),
            "an ordinary app must not need a source-code allowlist entry"
        );
    }
}

#[test]
fn unsupported_framework_attributes_do_not_stop_native_editor_focus_retries() {
    let ready = Cell::new(false);
    let result = resolve_focused_candidate(
        || Ok(ready.get().then_some("native editor")),
        || Ok(None),
        |_| Ok(true),
        || {
            focus_capture::negotiate_accessibility_mode(
                || Ok(false),
                || Ok(-25205),
                || Ok((-25205, false)),
            )
        },
        || Ok(()),
        || panic!("unsupported mode cannot refresh the read-only deadline"),
        || ready.set(true),
    );
    assert_eq!(result, Ok(Some("native editor")));
}

#[test]
fn capability_negotiation_distinguishes_unsupported_from_denied_or_failed() {
    for error in [-25211, -25204, -25202] {
        assert_eq!(
            focus_capture::negotiate_accessibility_mode(
                || Ok(false),
                || Ok(error),
                || panic!("denial/transport failure is not another framework"),
            ),
            Ok(FocusInitialization::Failed)
        );
    }
    assert_eq!(
        focus_capture::negotiate_accessibility_mode(
            || Ok(false),
            || Ok(-25208),
            || panic!("not implemented is not permission to try another mode"),
        ),
        Ok(FocusInitialization::NotNeeded)
    );
    for error in [-25205, -25208] {
        assert_eq!(
            focus_capture::negotiate_accessibility_mode(
                || Ok(false),
                || Ok(-25205),
                || Ok((error, false)),
            ),
            Ok(FocusInitialization::NotNeeded)
        );
    }
    assert_eq!(
        focus_capture::negotiate_accessibility_mode(
            || Ok(false),
            || Ok(-25205),
            || Ok((-25211, false)),
        ),
        Ok(FocusInitialization::Failed)
    );
}

#[test]
fn enabled_or_supported_modes_are_accepted_without_repeated_writes() {
    assert_eq!(
        focus_capture::negotiate_accessibility_mode(
            || Ok(true),
            || panic!("already enabled"),
            || panic!("already enabled"),
        ),
        Ok(FocusInitialization::Applied)
    );
    assert_eq!(
        focus_capture::negotiate_accessibility_mode(
            || Ok(false),
            || Ok(0),
            || panic!("manual mode succeeded"),
        ),
        Ok(FocusInitialization::Applied)
    );
    assert_eq!(
        focus_capture::negotiate_accessibility_mode(|| Ok(false), || Ok(-25205), || Ok((0, true)),),
        Ok(FocusInitialization::Applied)
    );
    assert_eq!(
        focus_capture::negotiate_accessibility_mode(|| Ok(false), || Ok(-25205), || Ok((0, false)),),
        Ok(FocusInitialization::Failed)
    );
}

#[test]
fn mode_negotiation_keeps_deadline_and_privacy_stops() {
    for stop in [
        CaptureStop::TimedOut,
        CaptureStop::SecureInput,
        CaptureStop::ForegroundChanged,
    ] {
        assert_eq!(
            focus_capture::negotiate_accessibility_mode(|| Ok(false), || Ok(-25205), || Err(stop),),
            Err(stop)
        );
    }
}

#[test]
fn a_container_from_the_app_does_not_hide_the_editable_system_focus() {
    let result = checked_focused_candidate(
        || Ok(Some("window")),
        || Ok(Some("editor")),
        |candidate| Ok(*candidate == "editor"),
        || Ok(()),
    );
    assert_eq!(result, Ok(Some("editor")));
}

#[test]
fn delayed_editor_focus_can_recover_without_enabling_an_app_accessibility_mode() {
    let ready = Cell::new(false);
    let result = resolve_focused_candidate(
        || Ok(ready.get().then_some("editor")),
        || Ok(None),
        |_| Ok(true),
        || Ok(FocusInitialization::NotNeeded),
        || Ok(()),
        || panic!("read-only retry must keep its original deadline"),
        || ready.set(true),
    );
    assert_eq!(result, Ok(Some("editor")));
}

#[test]
fn a_valid_app_editor_does_not_query_or_initialize_any_alternative() {
    assert_eq!(
        resolve_focused_candidate(
            || Ok(Some("editor")),
            || panic!("already found focus"),
            |_| Ok(true),
            || panic!("already found focus"),
            || Ok(()),
            || panic!("already found focus"),
            || panic!("already found focus"),
        ),
        Ok(Some("editor"))
    );
}

#[test]
fn two_containers_never_become_an_insertion_destination() {
    assert_eq!(
        checked_focused_candidate(
            || Ok(Some("window")),
            || Ok(Some("web area")),
            |_| Ok(false),
            || Ok(()),
        ),
        Ok(None)
    );
}

#[test]
fn protected_or_unowned_candidate_cannot_fall_back_to_a_different_editor() {
    for stop in [
        CaptureStop::SecureTextField,
        CaptureStop::SecureInput,
        CaptureStop::PrivacyBlocked,
        CaptureStop::OwnerUnavailable,
    ] {
        assert_eq!(
            checked_focused_candidate(
                || Ok(Some("candidate")),
                || panic!("hard block must not fall back"),
                |_| Err(stop),
                || Ok(()),
            ),
            Err(stop)
        );
    }
}

#[test]
fn switching_apps_while_validating_cannot_return_a_stale_candidate() {
    let current = Cell::new(true);
    assert_eq!(
        checked_focused_candidate(
            || Ok(Some("editor")),
            || panic!("foreground changed"),
            |_| {
                current.set(false);
                Ok(true)
            },
            || if current.get() {
                Ok(())
            } else {
                Err(CaptureStop::ForegroundChanged)
            },
        ),
        Err(CaptureStop::ForegroundChanged)
    );
}

#[test]
fn permission_loss_after_query_drops_the_candidate_before_accepting_it() {
    let granted = Cell::new(true);
    assert_eq!(
        checked_focused_candidate(
            || {
                granted.set(false);
                Ok(Some("editor"))
            },
            || panic!("permission lost"),
            |_| panic!("permission lost"),
            || if granted.get() {
                Ok(())
            } else {
                Err(CaptureStop::AccessibilityDenied)
            },
        ),
        Err(CaptureStop::AccessibilityDenied)
    );
}

#[test]
fn retry_queries_have_a_fixed_attempt_limit_without_refreshing_the_budget() {
    let queries = Cell::new(0);
    assert_eq!(
        resolve_focused_candidate(
            || {
                queries.set(queries.get() + 1);
                Ok(None::<u8>)
            },
            || Ok(None),
            |_| Ok(true),
            || Ok(FocusInitialization::NotNeeded),
            || Ok(()),
            || panic!("no mutation, no new deadline"),
            || {},
        ),
        Ok(None)
    );
    assert_eq!(queries.get(), 7);
}

#[test]
fn deadline_or_security_change_during_retry_prevents_further_queries() {
    for stop in [
        CaptureStop::TimedOut,
        CaptureStop::SecureTextField,
        CaptureStop::SecureInput,
        CaptureStop::AccessibilityDenied,
        CaptureStop::ForegroundChanged,
    ] {
        let current = Cell::new(true);
        let queries = Cell::new(0);
        assert_eq!(
            resolve_focused_candidate(
                || {
                    queries.set(queries.get() + 1);
                    Ok(None::<u8>)
                },
                || Ok(None),
                |_| Ok(true),
                || Ok(FocusInitialization::NotNeeded),
                || if current.get() { Ok(()) } else { Err(stop) },
                || panic!("must not reset a read-only retry deadline"),
                || current.set(false),
            ),
            Err(stop)
        );
        assert_eq!(queries.get(), 2);
    }
}
