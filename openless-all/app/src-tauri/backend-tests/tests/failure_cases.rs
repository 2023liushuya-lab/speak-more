#[path = "../../src/failure_cases.rs"]
mod failure_cases;

static TEST_LOG_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
fn log_dir_path() -> std::path::PathBuf {
    TEST_LOG_DIR
        .get()
        .expect("test log directory must be initialized before recording")
        .clone()
}

#[test]
fn production_queue_writes_a_redacted_case_without_a_diagnostics_switch() {
    let directory = tempfile::tempdir().unwrap();
    TEST_LOG_DIR.set(directory.path().into()).unwrap();
    let session = uuid::Uuid::new_v4();
    failure_cases::record(
        failure_cases::Phase::Pipeline,
        "Provider",
        Some(session),
        Some("com.openai.codex"),
    );
    failure_cases::record_native(
        failure_cases::Phase::Capture,
        "dictationTargetObserverValue",
        Some("com.openai.codex"),
        -25207,
    );
    failure_cases::record_pipeline(
        "processingDeadlineExceeded",
        Some(session),
        "transcribing",
        120_000,
        true,
    );
    failure_cases::record_pipeline(
        "Platform",
        Some(session),
        failure_cases::pipeline_failure_stage(Some(openless_core::DictationPhase::Inserting)),
        67_365,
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
        if events.len() == 4 {
            assert_eq!(events[0]["reason"], "provider_failure");
            assert_eq!(events[0]["session_id"], session.to_string());
            assert_eq!(events[1]["native_error"], -25207);
            assert_eq!(events[2]["reason"], "processing_deadline_exceeded");
            assert_eq!(events[2]["failure_stage"], "transcribing");
            assert_eq!(events[2]["recording_ms"], 120_000);
            assert_eq!(events[2]["recording_ready"], true);
            assert_eq!(
                events[2]["target_app"], "unknown",
                "a pipeline event without a frozen application identity must not claim another app"
            );
            assert_eq!(events[3]["failure_stage"], "inserting");
            assert_eq!(events[3]["session_id"], session.to_string());
            assert_eq!(events[3]["target_app"], "unknown");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "background writer did not deliver queued cases"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
