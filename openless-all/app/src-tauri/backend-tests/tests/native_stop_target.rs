#[path = "../../src/host_document/dictation_guard.rs"]
mod dictation_guard;
#[path = "../../src/insertion_preflight.rs"]
mod insertion_preflight;
#[path = "../../src/host_document/stop_target.rs"]
mod stop_target;
#[path = "../../src/stop_target_capture.rs"]
mod stop_target_capture;

use openless_core::{BackendErrorCode, HostContextAdapter, StopTargetCapture};
use std::sync::{Arc, Mutex};

#[test]
fn unavailable_stop_target_preserves_recorded_result_semantics_and_uses_fixed_reasons() {
    for (reason, expected) in [
        ("secureInputActive", "secureInputActive"),
        ("secureTextField", "secureTextField"),
        ("blockedApp", "blockedApp"),
        ("PRIVATE document body", "captureReasonUnavailable"),
    ] {
        let mut recorded = Vec::new();
        let StopTargetCapture::Unavailable(error) = stop_target_capture::capture_for_stop(
            true,
            || Err(reason.into()),
            |fixed| recorded.push(fixed),
        ) else {
            panic!("a missing stopped target cannot fall back to the starting target")
        };
        assert!(!error.is_recording_not_started());
        assert!(!error.message.contains("未开始录音") && !error.message.contains("PRIVATE"));
        assert_eq!(error.code, BackendErrorCode::Platform);
        assert_eq!(recorded, [expected]);
    }
}

#[test]
fn missing_accessibility_permission_never_queries_a_stop_target() {
    let mut recorded = Vec::new();
    let StopTargetCapture::Unavailable(error) = stop_target_capture::capture_for_stop(
        false,
        || panic!("permission failure must precede all native focus/document reads"),
        |reason| recorded.push(reason),
    ) else {
        panic!("permission failure must be unavailable")
    };
    assert_eq!(error.code, BackendErrorCode::PermissionDenied);
    assert!(!error.is_recording_not_started());
    assert_eq!(recorded, ["accessibilityDenied"]);
}

#[tokio::test]
async fn disabled_cursor_context_never_reads_the_cached_document() {
    let context = stop_target_capture::BoundHostContext::new(Some("stopped app".into()), || {
        panic!("include_cursor=false must not read document data")
    });
    let captured = context.capture(false).await.unwrap();
    assert_eq!(captured.front_app.as_deref(), Some("stopped app"));
    assert!(captured.cursor_context.is_none());
}

#[tokio::test]
async fn stop_context_remains_bound_to_b_when_the_same_app_focus_moves_to_c() {
    let current = Arc::new(Mutex::new("B"));
    let stopped = *current.lock().unwrap();
    let context = stop_target_capture::BoundHostContext::new(Some("same app".into()), move || {
        Some(openless_core::host_document::DocumentWindow {
            text: format!("{stopped} before after"),
            cursor: 8,
        })
    });
    let pending = context.capture(true);
    *current.lock().unwrap() = "C";
    let captured = pending.await.unwrap();
    assert!(captured
        .cursor_context
        .as_deref()
        .unwrap()
        .contains("B before"));
    assert!(!captured
        .cursor_context
        .as_deref()
        .unwrap()
        .contains("C before"));
    let guard = dictation_guard::CommitGuard::new(dictation_guard::Fingerprint {
        pid: 10,
        text: "B text".into(),
        selection: (6, 0),
    });
    guard.observe(
        &dictation_guard::Fingerprint {
            pid: 10,
            text: "B text".into(),
            selection: (6, 0),
        },
        false,
        true,
    );
    assert!(
        guard
            .claim(
                &dictation_guard::Fingerprint {
                    pid: 10,
                    text: "B text".into(),
                    selection: (6, 0),
                },
                true,
                true
            )
            .is_err(),
        "returning to B after a processing-time switch must stay rejected"
    );
}

#[test]
fn begin_rejection_after_stop_is_not_misclassified_as_unstarted_audio() {
    let error = insertion_preflight::validate_stop(
        insertion_preflight::StartChecks {
            target_available: true,
            capture_error: None,
            sticky_target_error: Some("dictationTargetTextChanged"),
            accessibility_granted: true,
            microphone_blocked: false,
        },
        |_| {},
    )
    .unwrap_err();
    assert!(!error.is_recording_not_started());
    assert!(!error.message.contains("未开始录音"));
}
