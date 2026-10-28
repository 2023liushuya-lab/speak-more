#[path = "../../src/failure_cases.rs"]
mod failure_cases;

use openless_core::{BackendError, BackendErrorCode};

static TEST_LOG_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

fn log_dir_path() -> std::path::PathBuf {
    TEST_LOG_DIR.get().expect("fixture log directory").clone()
}

const TIMEOUTS: [(&str, &str, &str); 3] = [
    (
        "Experimental chunk drain timed out",
        "localAsrChunkDrainTimeout",
        "local_asr_chunk_drain_timeout",
    ),
    (
        "Experimental native task timed out",
        "localAsrNativeTaskTimeout",
        "local_asr_native_task_timeout",
    ),
    (
        "Experimental transcription timed out",
        "localAsrTimeout",
        "local_asr_timeout",
    ),
];

#[test]
fn timeout_sources_are_distinct_while_the_legacy_reason_and_provider_type_stay_compatible() {
    for (message, reason, _) in TIMEOUTS {
        let error = BackendError::new(BackendErrorCode::Provider, message);
        assert_eq!(error.diagnostic_reason(), reason);
        assert_eq!(error.code, BackendErrorCode::Provider);
        assert_eq!(error.details, None);
        assert!(!error.retryable);
    }
    assert_eq!(
        BackendError::new(
            BackendErrorCode::Provider,
            "Experimental chunk drain timed out: PRIVATE fixture speech"
        )
        .diagnostic_reason(),
        "Provider",
        "only complete fixed messages are diagnostic codes"
    );
}

#[test]
fn production_failure_journal_keeps_timeout_sources_and_rejects_raw_error_content() {
    let directory = tempfile::tempdir().unwrap();
    TEST_LOG_DIR.set(directory.path().into()).unwrap();
    let session = uuid::Uuid::new_v4();
    for (message, _, _) in TIMEOUTS {
        let error = BackendError::new(BackendErrorCode::Provider, message);
        failure_cases::record_pipeline(
            error.diagnostic_reason(),
            Some(session),
            "transcribing",
            18_430,
            true,
        );
    }
    let unknown = BackendError::new(
        BackendErrorCode::Provider,
        "Experimental native task timed out: PRIVATE Bearer fixture speech",
    );
    failure_cases::record_pipeline(
        unknown.diagnostic_reason(),
        Some(session),
        "transcribing",
        18_430,
        true,
    );
    failure_cases::record_pipeline(
        "localAsrNativeTaskTimeout PRIVATE Bearer fixture speech",
        Some(session),
        "transcribing",
        18_430,
        true,
    );
    let path = directory.path().join("failure-cases.jsonl");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let events: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        if events.len() == 5 {
            for (event, (_, _, reason)) in events.iter().zip(TIMEOUTS) {
                assert_eq!(event["reason"], reason);
                assert_eq!(event["session_id"], session.to_string());
                assert_eq!(event["failure_stage"], "transcribing");
                assert_eq!(event["recording_ms"], 18_430);
                assert_eq!(event["recording_ready"], true);
                assert!(event.get("details").is_none());
                assert!(event.get("message").is_none());
            }
            assert_eq!(events[3]["reason"], "provider_failure");
            assert_eq!(events[4]["reason"], "unclassified");
            assert!(
                !text.contains("PRIVATE") && !text.contains("Bearer") && !text.contains("speech")
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fixture journal delivery timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
