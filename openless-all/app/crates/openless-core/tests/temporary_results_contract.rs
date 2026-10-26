//! Exercise the real Backend history/privacy/admission paths with only the host/engine replaced.
use openless_core::testing::FixtureDictationEngine;
use openless_core::{
    BackendConfig, BackendDependencies, BackendErrorCode, BackendRepositories, DictationSession,
    HistoryInsertStatus, OpenLessBackend,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Fixture {
    backend: OpenLessBackend,
    engine: Arc<FixtureDictationEngine>,
    directory: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "speak-more-temporary-contract-{}",
            uuid::Uuid::new_v4()
        ));
        let repositories = BackendRepositories::open(&directory).unwrap();
        let mut preferences = repositories.preferences.get();
        preferences.save_dictation_history = false;
        repositories.preferences.set(preferences).unwrap();
        let engine = Arc::new(FixtureDictationEngine::successful(
            "fixture spoken",
            "fixture polished",
        ));
        let mut deps = BackendDependencies::unsupported();
        deps.dictation_engine = engine.clone();
        let backend = OpenLessBackend::new_with_repositories(
            BackendConfig {
                data_dir: directory.clone(),
                ..BackendConfig::default()
            },
            deps,
            repositories,
        )
        .unwrap();
        Self {
            backend,
            engine,
            directory,
        }
    }
    fn history(&self, enabled: bool) {
        let repositories = self.backend.repositories();
        let mut preferences = repositories.preferences.get();
        preferences.save_dictation_history = enabled;
        repositories.preferences.set(preferences).unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
fn entry(id: &str, status: HistoryInsertStatus) -> DictationSession {
    serde_json::from_value(serde_json::json!({"id":id,"createdAt":chrono::Utc::now().to_rfc3339(),"rawTranscript":format!("PRIVATE_TEMP_RAW_{id}"),"finalText":format!("PRIVATE_TEMP_FINAL_{id}"),"mode":"structured","insertStatus":status})).unwrap()
}
fn assert_files_do_not_contain(path: &Path, marker: &[u8]) {
    for item in std::fs::read_dir(path).unwrap() {
        let item = item.unwrap();
        let path = item.path();
        if path.is_dir() {
            assert_files_do_not_contain(&path, marker);
        } else {
            assert!(
                !std::fs::read(&path)
                    .unwrap()
                    .windows(marker.len())
                    .any(|window| window == marker),
                "private temporary transcript reached a persisted file"
            );
        }
    }
}
#[test]
fn history_off_keeps_upserts_in_memory_without_any_plaintext_body_file() {
    let f = Fixture::new();
    let first = entry("one", HistoryInsertStatus::NotRequested);
    f.backend
        .append_history(first.clone(), 30, Some(1000))
        .unwrap();
    let mut revised = first;
    revised.final_text = "PRIVATE_TEMP_UPDATED".into();
    f.backend.upsert_history(revised, 30, Some(1000)).unwrap();
    f.backend
        .append_history(entry("success", HistoryInsertStatus::Inserted), 30, None)
        .unwrap();
    assert!(f.backend.list_history().unwrap().is_empty());
    assert_eq!(f.backend.pending_temporary_result_count(), 1);
    assert_eq!(f.backend.temporary_results().len(), 2);
    assert_eq!(
        f.backend.temporary_results()[0].final_text,
        "PRIVATE_TEMP_UPDATED"
    );
    assert_files_do_not_contain(&f.directory, b"PRIVATE_TEMP");
    let reopened = OpenLessBackend::new(
        BackendConfig {
            data_dir: f.directory.clone(),
            ..BackendConfig::default()
        },
        BackendDependencies::unsupported(),
    )
    .unwrap();
    assert!(reopened.temporary_results().is_empty());
}
#[tokio::test]
async fn three_pending_results_refuse_the_next_recording_before_any_engine_start() {
    let f = Fixture::new();
    f.backend.start().await.unwrap();
    for id in ["a", "b", "c"] {
        f.backend
            .append_history(entry(id, HistoryInsertStatus::NotRequested), 30, None)
            .unwrap();
    }
    let error = f.backend.start_dictation().await.unwrap_err();
    assert_eq!(error.code, BackendErrorCode::Busy);
    assert!(error.message.contains('3'));
    assert!(f.engine.actions().is_empty());
    assert_eq!(f.backend.pending_temporary_result_count(), 3);
    f.backend.dismiss_temporary_result("a");
    assert_eq!(f.backend.pending_temporary_result_count(), 2);
    // Queue admission is released. Any remaining configuration error is separate from capacity.
    if let Err(error) = f.backend.start_dictation().await {
        assert_ne!(error.code, BackendErrorCode::Busy);
    }
}
#[test]
fn turning_history_back_on_does_not_delete_or_persist_existing_temporary_results() {
    let f = Fixture::new();
    f.backend
        .append_history(entry("keep", HistoryInsertStatus::Failed), 30, None)
        .unwrap();
    f.backend
        .append_history(entry("last", HistoryInsertStatus::Inserted), 30, None)
        .unwrap();
    let before = f.backend.temporary_results();
    f.history(true);
    f.backend
        .append_history(
            entry("now-persistent", HistoryInsertStatus::Inserted),
            30,
            None,
        )
        .unwrap();
    assert_eq!(f.backend.temporary_results(), before);
    let stored = f.backend.list_history().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, "now-persistent");
    let bytes = std::fs::read(f.directory.join("history.json")).unwrap();
    assert!(!String::from_utf8(bytes)
        .unwrap()
        .contains("PRIVATE_TEMP_RAW_keep"));
    f.backend.clear_history().unwrap();
    assert!(f.backend.temporary_results().is_empty());
    assert!(f.backend.list_history().unwrap().is_empty());
}

#[test]
fn full_queue_never_reports_an_unretained_fourth_transcript_as_saved() {
    let f = Fixture::new();
    for id in ["a", "b", "c"] { f.backend.append_history(entry(id, HistoryInsertStatus::Failed), 30, None).unwrap(); }
    let error = f.backend.append_history(entry("fourth", HistoryInsertStatus::Failed), 30, None).unwrap_err();
    assert_eq!(error.code, BackendErrorCode::Busy);
    assert_eq!(f.backend.pending_temporary_result_count(), 3);
    assert!(f.backend.temporary_results().iter().all(|row| row.id != "fourth"));
    // A late update of an existing session is admitted even at capacity.
    let mut updated = entry("a", HistoryInsertStatus::Failed); updated.final_text = "PRIVATE_TEMP_LATE_UPDATE".into();
    f.backend.upsert_history(updated, 30, None).unwrap();
    assert_eq!(f.backend.temporary_results()[0].final_text, "PRIVATE_TEMP_LATE_UPDATE");
}
