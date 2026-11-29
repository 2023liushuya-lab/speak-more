//! Local, bounded failure metadata. Never accepts speech, document text or raw errors.
use serde::Serialize;
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::{mpsc, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 512 * 1024;
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Capture,
    Activation,
    Guard,
    Dispatch,
    Pipeline,
    Learning,
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum AppFamily {
    Unknown,
    Codex,
    SpeakMore,
    Deepseek,
    Terminal,
    TextEdit,
    Browser,
    Other,
}
fn app_family(bundle: Option<&str>) -> AppFamily {
    match bundle {
        None => AppFamily::Unknown,
        Some("com.openai.codex") => AppFamily::Codex,
        Some("com.liushuya.voiceinput.dev") => AppFamily::SpeakMore,
        Some("com.deepseek.dsh") => AppFamily::Deepseek,
        Some("com.apple.Terminal" | "com.googlecode.iterm2" | "com.mitchellh.ghostty") => {
            AppFamily::Terminal
        }
        Some("com.apple.TextEdit") => AppFamily::TextEdit,
        Some("com.google.Chrome" | "com.apple.Safari" | "org.mozilla.firefox") => {
            AppFamily::Browser
        }
        _ => AppFamily::Other,
    }
}
/// Return literals only. Unknown strings can contain secrets and are never serialized.
fn reason_code(reason: &str) -> &'static str {
    match reason {
        "voiceEditDocumentLengthUnknown" => "document_length_unknown",
        "voiceEditDocumentTooLarge" => "document_too_large",
        "voiceEditValueUnavailable" => "document_value_unavailable",
        "voiceEditValueLengthMismatch" => "document_length_mismatch",
        "voiceEditRangeUnavailable" => "selection_range_unavailable",
        "voiceEditTargetUnavailable" | "dictationTargetUnavailable" => "target_unavailable",
        "voiceEditTargetChanged" | "dictationTargetChanged" => "target_changed",
        "dictationTargetNotEditable" => "target_not_editable",
        "mainWindowActivationRequested" => "main_window_activation_requested",
        "dictationTargetObserverValue" => "value_notification_failed",
        "dictationTargetObserverSelection" => "selection_notification_failed",
        "dictationTargetObserverFocus" => "focus_notification_failed",
        "dictationTargetObserverWindow" => "window_notification_failed",
        "dictationTargetObserverCreate" => "observer_create_failed",
        "dictationTargetUnobservable" => "target_not_observable",
        "dictationTargetObserverTimeout" => "observer_start_timeout",
        "dictationTargetElementChanged" => "element_changed",
        "dictationTargetWindowChanged" => "window_changed",
        "vocabularyDeliveryUnconfirmed" => "learning_delivery_unconfirmed",
        "vocabularyWatchUnavailable" => "learning_watch_unavailable",
        "vocabularyAmbiguousInsertion" => "learning_insertion_ambiguous",
        "vocabularyReceiptMissing" => "learning_receipt_missing",
        "vocabularyLearned" => "learning_word_saved",
        "vocabularyEditRejected" => "learning_edit_rejected",
        "vocabularyWatchTargetLost" => "learning_target_lost",
        "vocabularyNoEditObserved" => "learning_no_edit_observed",
        "dictationOriginalFocusUnconfirmed" => "original_focus_unconfirmed",
        "dictationCaptureFocusUnavailable" => "capture_focus_unavailable",
        "dictationCaptureFocusQueryFailed" => "capture_focus_query_failed",
        "dictationFocusApplicationQueryFailed" => "focus_application_query_failed",
        "dictationFocusSystemQueryFailed" => "focus_system_query_failed",
        "dictationFocusCandidateInvalidType" => "focus_candidate_invalid_type",
        "dictationFocusOwnerQueryFailed" => "focus_owner_query_failed",
        "dictationCaptureOwnerUnavailable" => "capture_owner_unavailable",
        "dictationCaptureWindowUnavailable" => "capture_window_unavailable",
        "dictationCaptureApplicationUnavailable" => "capture_application_unavailable",
        "dictationCaptureFocusTimeout" => "capture_focus_timeout",
        "electronAccessibilityInitialized" => "electron_accessibility_initialized",
        "electronAccessibilityInitializationFailed" => {
            "electron_accessibility_initialization_failed"
        }
        "chromiumAccessibilityInitialized" => "chromium_accessibility_initialized",
        "chromiumAccessibilityInitializationFailed" => {
            "chromium_accessibility_initialization_failed"
        }
        "chromiumAccessibilityAlreadyEnabled" => "chromium_accessibility_already_enabled",
        "dictationTargetProcessChanged" => "process_changed",
        "dictationTargetTextChanged" => "document_changed",
        "dictationTargetRangeChanged" => "selection_changed",
        "dictationTargetAppChanged" => "foreground_app_changed",
        "dictationTargetObserverStopped" => "observer_stopped",
        "secureTextField" => "secure_text_field",
        "blockedApp" => "app_blocked_by_privacy_gate",
        "dictationTargetUnsafe" => "target_unsafe",
        "dictationTargetInvalidated" => "target_invalidated",
        "dictationTargetReadChanged" => "target_changed_during_read",
        "accessibilityDenied" => "accessibility_denied",
        "secureInputActive" => "secure_input_active",
        "clipboardWriteFailed" => "clipboard_write_failed",
        "pasteDispatchFailed" => "paste_dispatch_failed",
        "PermissionDenied" => "permission_denied",
        "processingDeadlineExceeded" => "processing_deadline_exceeded",
        "localAsrTimeout" => "local_asr_timeout",
        "localAsrChunkDrainTimeout" => "local_asr_chunk_drain_timeout",
        "localAsrNativeTaskTimeout" => "local_asr_native_task_timeout",
        "localAsrLoadFailed" => "local_asr_load_failed",
        "localAsrUnloaded" => "local_asr_unloaded",
        "localAsrNotReady" => "local_asr_not_ready",
        "localAsrNoResult" => "local_asr_no_result",
        "invalidPcmLength" => "invalid_pcm_length",
        "noValidAudio" => "no_valid_audio",
        "invalidDictationPlan" => "invalid_dictation_plan",
        "tencentAccountTimeout" => "tencent_account_timeout",
        "tencentAccountNetworkFailed" => "tencent_account_network_failed",
        "tencentAccountAuthFailed" => "tencent_account_auth_failed",
        "tencentAccountLookupFailed" => "tencent_account_lookup_failed",
        "tencentAsrConnectTimeout" => "tencent_asr_connect_timeout",
        "tencentAsrHandshakeTimeout" => "tencent_asr_handshake_timeout",
        "tencentAsrConnectionFailed" => "tencent_asr_connection_failed",
        "tencentAsrFinalTimeout" => "tencent_asr_final_timeout",
        "tencentAsrNoFinalResult" => "tencent_asr_no_final_result",
        "tencentAsrAuthOrQuotaFailed" => "tencent_asr_auth_or_quota_failed",
        "tencentAsrRateLimited" => "tencent_asr_rate_limited",
        "tencentAsrServiceUnavailable" => "tencent_asr_service_unavailable",
        "Provider" => "provider_failure",
        "Network" => "network_failure",
        "Timeout" => "processing_timeout",
        "Busy" => "busy",
        "InvalidArgument" => "configuration_invalid",
        "InvalidState" => "invalid_state",
        "Platform" => "platform_failure",
        "Unsupported" => "unsupported",
        "Internal" => "internal_failure",
        "OutcomeUnknown" => "outcome_unknown",
        "pipelineFailed" => "pipeline_failed",
        "captureReasonUnavailable" => "capture_reason_unavailable",
        _ => "unclassified",
    }
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TargetCaptureStage {
    StopContext,
    Commit,
}

#[derive(Serialize)]
struct Case {
    schema: u8,
    time_ms: u64,
    version: &'static str,
    phase: Phase,
    reason: &'static str,
    target_app: AppFamily,
    session_id: Option<uuid::Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_error: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_stage: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_capture_stage: Option<TargetCaptureStage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recording_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recording_ready: Option<bool>,
}
impl Case {
    fn new(
        phase: Phase,
        reason: &str,
        session_id: Option<uuid::Uuid>,
        bundle: Option<&str>,
    ) -> Self {
        Self {
            schema: 1,
            time_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            version: env!("CARGO_PKG_VERSION"),
            phase,
            reason: reason_code(reason),
            target_app: app_family(bundle),
            session_id,
            native_error: None,
            failure_stage: None,
            target_capture_stage: None,
            recording_ms: None,
            recording_ready: None,
        }
    }
}
struct Journal {
    directory: PathBuf,
    limit: u64,
}
impl Journal {
    fn append(&self, case: &Case) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let file = self.directory.join("failure-cases.jsonl");
        let backup = self.directory.join("failure-cases.previous.jsonl");
        // Refuse links: diagnostics must never overwrite an unrelated local file.
        for path in [&file, &backup] {
            if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "failure journal path is a symlink",
                ));
            }
        }
        let mut bytes = serde_json::to_vec(case)?;
        bytes.push(b'\n');
        if fs::metadata(&file).is_ok_and(|m| m.len() + bytes.len() as u64 > self.limit) {
            if backup.exists() {
                fs::remove_file(&backup)?;
            }
            fs::rename(&file, &backup)?;
        }
        let mut options = fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        output.write_all(&bytes)
    }
}
static QUEUE: OnceLock<Option<mpsc::SyncSender<Case>>> = OnceLock::new();
pub(crate) fn record(
    phase: Phase,
    reason: &str,
    session: Option<uuid::Uuid>,
    bundle: Option<&str>,
) {
    enqueue(Case::new(phase, reason, session, bundle));
}
pub(crate) fn record_target_capture(
    stage: TargetCaptureStage,
    reason: &str,
    session: uuid::Uuid,
    bundle: Option<&str>,
) {
    let mut case = Case::new(Phase::Capture, reason, Some(session), bundle);
    case.target_capture_stage = Some(stage);
    enqueue(case);
}
pub(crate) fn record_native(phase: Phase, reason: &str, bundle: Option<&str>, native_error: i32) {
    let mut case = Case::new(phase, reason, None, bundle);
    case.native_error = Some(native_error);
    enqueue(case);
}
pub(crate) fn record_pipeline(
    reason: &str,
    session: Option<uuid::Uuid>,
    stage: &'static str,
    recording_ms: u64,
    ready: bool,
) {
    let mut case = Case::new(Phase::Pipeline, reason, session, None);
    case.failure_stage = Some(stage);
    case.recording_ms = Some(recording_ms);
    case.recording_ready = Some(ready);
    enqueue(case);
}
pub(crate) fn pipeline_failure_stage(phase: Option<openless_core::DictationPhase>) -> &'static str {
    use openless_core::DictationPhase;
    match phase {
        Some(DictationPhase::Starting) => "starting",
        Some(DictationPhase::Recording) => "recording",
        Some(DictationPhase::Transcribing) => "transcribing",
        Some(DictationPhase::Polishing) => "polishing",
        Some(DictationPhase::Inserting) => "inserting",
        _ => "unknown",
    }
}
fn enqueue(case: Case) {
    let sender = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(128);
        let journal = Journal {
            directory: crate::log_dir_path(),
            limit: LIMIT,
        };
        std::thread::Builder::new()
            .name("speak-more-failure-cases".into())
            .spawn(move || {
                for case in rx {
                    let _ = journal.append(&case);
                }
            })
            .ok()?;
        Some(tx)
    });
    if let Some(sender) = sender {
        let _ = sender.try_send(case);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_polish_plans_have_a_fixed_reason_without_logging_provider_text() {
        assert_eq!(reason_code("invalidDictationPlan"), "invalid_dictation_plan");
        assert_eq!(reason_code("invalidDictationPlan PRIVATE provider text"), "unclassified");
    }
    #[test]
    fn raw_errors_and_unrecognized_app_names_never_enter_the_record() {
        let case = Case::new(
            Phase::Capture,
            "Bearer PRIVATE-KEY speech text",
            None,
            Some("private.app.and.secret"),
        );
        let json = serde_json::to_string(&case).unwrap();
        assert!(
            !json.contains("PRIVATE") && !json.contains("speech") && !json.contains("private.app")
        );
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["reason"], "unclassified");
        assert_eq!(value["target_app"], "other");
        assert_eq!(value.as_object().unwrap().len(), 7);
    }
    #[test]
    fn records_distinguish_capture_guard_and_dispatch_failures() {
        let id = uuid::Uuid::new_v4();
        let case = Case::new(
            Phase::Guard,
            "dictationTargetRangeChanged",
            Some(id),
            Some("com.openai.codex"),
        );
        let value = serde_json::to_value(case).unwrap();
        assert_eq!(value["reason"], "selection_changed");
        assert_eq!(value["phase"], "guard");
        assert_eq!(value["target_app"], "codex");
        assert_eq!(value["session_id"], id.to_string());
        assert_eq!(reason_code("accessibilityDenied"), "accessibility_denied");
        assert_eq!(reason_code("secureInputActive"), "secure_input_active");
    }
    #[test]
    fn native_error_numbers_do_not_require_raw_system_messages() {
        let mut case = Case::new(
            Phase::Capture,
            "dictationTargetObserverValue",
            None,
            Some("com.openai.codex"),
        );
        case.native_error = Some(-25207);
        let value = serde_json::to_value(case).unwrap();
        assert_eq!(value["native_error"], -25207);
        assert_eq!(value["reason"], "value_notification_failed");
    }
    #[test]
    fn focus_query_diagnosis_contains_only_fixed_codes_and_raw_error_numbers() {
        let mut case = Case::new(Phase::Capture, "dictationFocusApplicationQueryFailed", None, Some("com.openai.codex"));
        case.native_error = Some(-25204);
        let value = serde_json::to_value(case).unwrap();
        assert_eq!(value["reason"], "focus_application_query_failed");
        assert_eq!(value["native_error"], -25204);
        assert_eq!(reason_code("dictationCaptureFocusQueryFailed"), "capture_focus_query_failed");
        assert_eq!(reason_code("dictationFocusSystemQueryFailed"), "focus_system_query_failed");
        assert_eq!(reason_code("dictationFocusCandidateInvalidType"), "focus_candidate_invalid_type");
        assert_eq!(reason_code("dictationFocusOwnerQueryFailed"), "focus_owner_query_failed");
        assert_eq!(reason_code("private editor text is never a diagnostic"), "unclassified");
        assert_eq!(value.as_object().unwrap().len(), 8);
    }
    #[test]
    fn deepseek_diagnostics_use_a_fixed_application_family_without_document_data() {
        let case = Case::new(Phase::Capture, "dictationCaptureFocusUnavailable", None, Some("com.deepseek.dsh"));
        let value = serde_json::to_value(case).unwrap();
        assert_eq!(value["target_app"], "deepseek");
        assert_eq!(value["reason"], "capture_focus_unavailable");
        assert_eq!(value.as_object().unwrap().len(), 7);
    }
    #[test]
    fn rotation_keeps_only_two_bounded_valid_jsonl_files() {
        let directory = tempfile::tempdir().unwrap();
        let journal = Journal {
            directory: directory.path().into(),
            limit: 512,
        };
        for _ in 0..25 {
            journal
                .append(&Case::new(
                    Phase::Capture,
                    "voiceEditDocumentLengthUnknown",
                    None,
                    None,
                ))
                .unwrap();
        }
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
        for path in fs::read_dir(directory.path()).unwrap() {
            let path = path.unwrap().path();
            assert!(fs::metadata(&path).unwrap().len() <= 512);
            for line in fs::read_to_string(path).unwrap().lines() {
                assert!(serde_json::from_str::<serde_json::Value>(line).is_ok());
            }
        }
    }
    #[cfg(unix)]
    #[test]
    fn journal_is_private_and_refuses_symlink_destinations() {
        use std::os::unix::{fs::symlink, fs::PermissionsExt};
        let directory = tempfile::tempdir().unwrap();
        let journal = Journal {
            directory: directory.path().into(),
            limit: LIMIT,
        };
        let case = Case::new(Phase::Dispatch, "pasteDispatchFailed", None, None);
        journal.append(&case).unwrap();
        let file = directory.path().join("failure-cases.jsonl");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_file(&file).unwrap();
        let unrelated = directory.path().join("unrelated");
        fs::write(&unrelated, "PRIVATE").unwrap();
        symlink(&unrelated, &file).unwrap();
        assert!(journal.append(&case).is_err());
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "PRIVATE");
    }

    #[test]
    fn tencent_diagnostic_reasons_serialize_to_distinct_snake_case_codes() {
        for (reason, expected) in [
            ("tencentAccountTimeout", "tencent_account_timeout"),
            ("tencentAccountNetworkFailed", "tencent_account_network_failed"),
            ("tencentAccountAuthFailed", "tencent_account_auth_failed"),
            ("tencentAccountLookupFailed", "tencent_account_lookup_failed"),
            ("tencentAsrConnectTimeout", "tencent_asr_connect_timeout"),
            ("tencentAsrHandshakeTimeout", "tencent_asr_handshake_timeout"),
            ("tencentAsrConnectionFailed", "tencent_asr_connection_failed"),
            ("tencentAsrFinalTimeout", "tencent_asr_final_timeout"),
            ("tencentAsrNoFinalResult", "tencent_asr_no_final_result"),
            ("tencentAsrAuthOrQuotaFailed", "tencent_asr_auth_or_quota_failed"),
            ("tencentAsrRateLimited", "tencent_asr_rate_limited"),
            ("tencentAsrServiceUnavailable", "tencent_asr_service_unavailable"),
        ] {
            let value = serde_json::to_value(Case::new(
                Phase::Pipeline,
                reason,
                None,
                None,
            ))
            .unwrap();
            assert_eq!(value["reason"], expected);
        }
        let unknown = serde_json::to_value(Case::new(
            Phase::Pipeline,
            "unlisted tencent error with secret",
            None,
            None,
        ))
        .unwrap();
        assert_eq!(unknown["reason"], "unclassified");
    }
}
