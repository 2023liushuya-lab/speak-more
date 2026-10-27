#[path = "../../src/product_metrics.rs"]
mod product_metrics;

#[test]
fn native_target_failure_diagnostics_are_opt_in_and_never_emit_error_contents() {
    use std::time::{Duration, Instant};
    let directory = tempfile::tempdir().unwrap();
    let variable = "SPEAK_MORE_ACCEPTANCE_METRICS_DIR";
    let previous = std::env::var_os(variable);
    struct Restore(Option<std::ffi::OsString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            match &self.0 {
                Some(value) => std::env::set_var("SPEAK_MORE_ACCEPTANCE_METRICS_DIR", value),
                None => std::env::remove_var("SPEAK_MORE_ACCEPTANCE_METRICS_DIR"),
            }
        }
    }
    let _restore = Restore(previous);
    std::env::remove_var(variable);
    product_metrics::init();
    product_metrics::record_target_failure("voiceEditDocumentLengthUnknown", None);
    let file = directory.path().join("timings.jsonl");
    assert!(!file.exists(), "diagnostics must stay off without explicit opt-in");
    std::env::set_var(variable, directory.path());
    product_metrics::init();
    product_metrics::record_target_failure("voiceEditDocumentLengthUnknown", None);
    product_metrics::record_target_failure("Bearer SYNTHETIC-PRIVATE-VALUE\nvoiceEditDocumentLengthUnknown", None);
    let deadline = Instant::now() + Duration::from_secs(2);
    let events = loop {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let events: Vec<serde_json::Value> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        if events.len() == 2 { break events; }
        assert!(Instant::now() < deadline, "diagnostic events did not arrive");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(events[0]["stage"], "target_length_unknown");
    assert_eq!(events[1]["stage"], "target_unknown_failure");
    let serialized = serde_json::to_string(&events).unwrap();
    assert!(!serialized.contains("SYNTHETIC-PRIVATE-VALUE"));
    assert!(!serialized.contains("Bearer"));
    for event in events {
        assert_eq!(event.as_object().unwrap().len(), 5, "only bounded stage/time/session metadata is allowed");
    }
}
