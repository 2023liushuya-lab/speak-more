use openless_core::{BackendError, BackendErrorCode};
#[test]
fn failure_diagnostics_separate_deadline_from_model_and_unknown_provider_errors() {
    assert_eq!(
        BackendError::new(
            BackendErrorCode::Provider,
            "处理超过 30 秒，已停止；请复制已有文字或重试。"
        )
        .diagnostic_reason(),
        "processingDeadlineExceeded"
    );
    assert_eq!(
        BackendError::new(
            BackendErrorCode::Provider,
            "Experimental transcription timed out"
        )
        .diagnostic_reason(),
        "localAsrTimeout"
    );
    assert_eq!(
        BackendError::new(BackendErrorCode::Provider, "Unable to load SenseVoice")
            .diagnostic_reason(),
        "localAsrLoadFailed"
    );
    assert_eq!(
        BackendError::new(BackendErrorCode::Provider, "PRIVATE SPEECH Bearer secret")
            .diagnostic_reason(),
        "Provider"
    );
}

#[test]
fn local_processing_deadline_contains_the_native_budget_and_polish_margin() {
    use openless_core::provider_rules::{
        dictation_processing_timeout, experimental_transcribe_timeout,
    };
    use std::time::Duration;
    assert_eq!(
        experimental_transcribe_timeout(120_000),
        Duration::from_secs(140)
    );
    assert_eq!(
        dictation_processing_timeout("experimental-sensevoice", 120_000),
        Duration::from_secs(175)
    );
    assert_eq!(
        dictation_processing_timeout("experimental-sensevoice", 4_000),
        Duration::from_secs(65)
    );
    assert_eq!(
        experimental_transcribe_timeout(600_000),
        Duration::from_secs(180)
    );
    assert_eq!(
        dictation_processing_timeout("experimental-embedding-gemma", 600_000),
        Duration::from_secs(215)
    );
    assert_eq!(
        dictation_processing_timeout("whisper", 600_000),
        Duration::from_secs(30)
    );
}

#[test]
fn older_phase_snapshots_remain_readable_without_failure_diagnostics() {
    let snapshot: openless_core::DictationStateSnapshot =
        serde_json::from_value(serde_json::json!({
            "phase":"failed", "sessionId":null,"elapsedMs":0,"level":0.0,"message":"Provider"
        }))
        .unwrap();
    assert!(snapshot.failure_reason.is_none());
    assert!(snapshot.failure_stage.is_none());
}
