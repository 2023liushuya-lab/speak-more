//! Reject a known unusable dictation destination before the engine opens audio.
//! Only fixed messages and diagnostic codes may leave this boundary.
use openless_core::{BackendError, BackendErrorCode};

#[derive(Clone, Copy)]
pub(crate) struct StartChecks<'a> {
    pub target_available: bool,
    pub capture_error: Option<&'a str>,
    pub sticky_target_error: Option<&'a str>,
    pub accessibility_granted: bool,
    pub microphone_blocked: bool,
}

pub(crate) fn validate_start(
    checks: StartChecks<'_>,
    record_rejection: impl FnOnce(&'static str),
) -> Result<(), BackendError> {
    if !checks.accessibility_granted {
        record_rejection("accessibilityDenied");
        return Err(BackendError::new(
            BackendErrorCode::PermissionDenied,
            failure_message("accessibilityDenied").expect("fixed permission message"),
        )
        .recording_not_started());
    }
    if checks.microphone_blocked {
        record_rejection("PermissionDenied");
        return Err(BackendError::new(
            BackendErrorCode::PermissionDenied,
            failure_message("PermissionDenied").expect("fixed microphone message"),
        )
        .recording_not_started());
    }
    if let Some(reason) = checks.sticky_target_error {
        record_rejection(fixed_capture_reason(Some(reason)));
        return Err(BackendError::new(
            BackendErrorCode::Platform,
            failure_message("dictationTargetChanged").expect("fixed changed-target message"),
        )
        .recording_not_started());
    }
    if !checks.target_available {
        let reason = fixed_capture_reason(checks.capture_error);
        let diagnostic = match reason {
            "secureInputActive" | "secureTextField" | "blockedApp" | "dictationCaptureFocusQueryFailed" => reason,
            _ => "dictationTargetUnavailable",
        };
        record_rejection(reason);
        return Err(BackendError::new(
            BackendErrorCode::Platform,
            failure_message(diagnostic).expect("all startup rejection reasons have fixed messages"),
        )
        .recording_not_started());
    }
    Ok(())
}

pub(crate) fn validate_stop(
    checks: StartChecks<'_>,
    record_rejection: impl FnOnce(&'static str),
) -> Result<(), BackendError> {
    validate_start(checks, record_rejection).map_err(|error| {
        BackendError::new(
            error.code,
            "未自动填入：结束录音时的输入位置已变化或不可用，请在识别完成后手动复制。",
        )
    })
}

fn fixed_capture_reason(reason: Option<&str>) -> &'static str {
    match reason {
        Some("secureInputActive") => "secureInputActive",
        Some("secureTextField") => "secureTextField",
        Some("blockedApp") => "blockedApp",
        Some("dictationCaptureApplicationUnavailable") => "dictationCaptureApplicationUnavailable",
        Some("dictationCaptureFocusTimeout") => "dictationCaptureFocusTimeout",
        Some("dictationCaptureFocusUnavailable") => "dictationCaptureFocusUnavailable",
        Some("dictationCaptureFocusQueryFailed") => "dictationCaptureFocusQueryFailed",
        Some("dictationCaptureOwnerUnavailable") => "dictationCaptureOwnerUnavailable",
        Some("dictationCaptureWindowUnavailable") => "dictationCaptureWindowUnavailable",
        Some("dictationTargetAppChanged") => "dictationTargetAppChanged",
        Some("dictationTargetChanged") => "dictationTargetChanged",
        Some("dictationTargetNotEditable") => "dictationTargetNotEditable",
        Some("dictationTargetObserverTimeout") => "dictationTargetObserverTimeout",
        Some("dictationTargetUnobservable") => "dictationTargetUnobservable",
        Some("dictationTargetUnavailable") => "dictationTargetUnavailable",
        Some("dictationTargetElementChanged") => "dictationTargetElementChanged",
        Some("dictationTargetWindowChanged") => "dictationTargetWindowChanged",
        Some("dictationTargetProcessChanged") => "dictationTargetProcessChanged",
        Some("dictationTargetTextChanged") => "dictationTargetTextChanged",
        Some("dictationTargetRangeChanged") => "dictationTargetRangeChanged",
        Some("dictationTargetUnsafe") => "dictationTargetUnsafe",
        Some("dictationTargetInvalidated") => "dictationTargetInvalidated",
        Some("dictationTargetReadChanged") => "dictationTargetReadChanged",
        Some("dictationTargetObserverStopped") => "dictationTargetObserverStopped",
        Some("dictationOriginalFocusUnconfirmed") => "dictationOriginalFocusUnconfirmed",
        _ => "captureReasonUnavailable",
    }
}

pub(crate) fn failure_message(reason: &str) -> Option<&'static str> {
    match reason {
        "accessibilityDenied" => {
            Some("未开始录音：请先在系统设置中允许 Speak More 的辅助功能权限。")
        }
        "PermissionDenied" => Some("未开始录音：请先允许麦克风权限，再重试。"),
        "secureInputActive" => Some("未开始录音：当前处于安全输入状态，请在普通输入框中重试。"),
        "secureTextField" => Some("未开始录音：密码输入框不支持语音回填。"),
        "blockedApp" => Some("未开始录音：当前应用受隐私保护，请切换到普通输入框。"),
        "dictationTargetUnavailable" => Some("未开始录音：请先点击可编辑的输入框，再按快捷键。"),
        "dictationCaptureFocusQueryFailed" => Some("未开始录音：暂时无法获取当前应用的输入框信息，请稍后重试。"),
        "dictationTargetChanged" => {
            Some("未开始录音：原输入位置在启动期间发生变化，请重新点击输入框后再试。")
        }
        _ => None,
    }
}

pub(crate) fn failure_message_for_start(
    snapshot: &openless_core::DictationStateSnapshot,
) -> Option<&'static str> {
    if snapshot.phase == openless_core::DictationPhase::Failed
        && snapshot.failure_stage == Some(openless_core::DictationPhase::Starting)
        && !snapshot.recording_ready
    {
        snapshot.failure_reason.as_deref().and_then(failure_message)
    } else {
        None
    }
}
