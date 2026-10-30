//! Target-independent microphone admission. Native target safety is tested separately.
#![allow(dead_code)]
#[path = "../../src/insertion_preflight.rs"]
mod insertion_preflight;
use insertion_preflight::{validate_recording_start, RecordingChecks};
use openless_core::BackendErrorCode;

fn ready() -> RecordingChecks {
    RecordingChecks {
        accessibility_granted: true,
        microphone_blocked: false,
        secure_input: false,
        blocked_app: false,
    }
}

#[test]
fn recording_admission_needs_no_editor_role_focus_selection_or_target_watch() {
    validate_recording_start(ready(), |_| panic!("ordinary recording must be admitted")).unwrap();
}

#[test]
fn permissions_and_coarse_privacy_still_block_recording_without_querying_an_editor() {
    for (checks, reason, code) in [
        (
            RecordingChecks {
                accessibility_granted: false,
                ..ready()
            },
            "accessibilityDenied",
            BackendErrorCode::PermissionDenied,
        ),
        (
            RecordingChecks {
                microphone_blocked: true,
                ..ready()
            },
            "PermissionDenied",
            BackendErrorCode::PermissionDenied,
        ),
        (
            RecordingChecks {
                secure_input: true,
                ..ready()
            },
            "secureInputActive",
            BackendErrorCode::Platform,
        ),
        (
            RecordingChecks {
                blocked_app: true,
                ..ready()
            },
            "blockedApp",
            BackendErrorCode::Platform,
        ),
    ] {
        let mut recorded = None;
        let error = validate_recording_start(checks, |reason| recorded = Some(reason)).unwrap_err();
        assert_eq!(recorded, Some(reason));
        assert_eq!(error.code, code);
        assert!(error.is_recording_not_started());
    }
}

#[test]
fn final_delivery_still_requires_a_real_editor_and_rejects_password_fields() {
    for reason in [
        "dictationTargetNotEditable",
        "dictationCaptureFocusUnavailable",
        "secureTextField",
        "secureInputActive",
        "dictationTargetAppChanged",
    ] {
        let mut recorded = None;
        let error = insertion_preflight::validate_stop(
            insertion_preflight::StartChecks {
                target_available: false,
                capture_error: Some(reason),
                sticky_target_error: None,
                accessibility_granted: true,
                microphone_blocked: false,
            },
            |reason| recorded = Some(reason),
        )
        .unwrap_err();
        assert_eq!(recorded, Some(reason));
        assert!(!error.is_recording_not_started());
    }
}
