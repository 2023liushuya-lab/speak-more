//! Public dictation-start contract with only the native capture/permission
//! observations replaced. No microphone, application, clipboard or keychain.
#[allow(dead_code)]
#[path = "../../src/host_document/dictation_guard.rs"]
mod dictation_guard;
#[path = "../../src/insertion_preflight.rs"]
mod insertion_preflight;

use insertion_preflight::{validate_start, StartChecks};
use openless_core::credentials::{
    CredentialKey, CredentialNamespace, CredentialStore, SecretValue, LLM_API_KEY_ACCOUNT,
};
use openless_core::testing::{FixtureDictationEngine, FixtureTextInserter, RecordingHostActions};
use openless_core::*;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};

#[tokio::test]
async fn query_failure_is_not_reported_as_the_user_forgetting_to_click_an_editor() {
    let (backend, engine, inserter, _dir) = backend(StartChecks {
        target_available: false,
        capture_error: Some("dictationCaptureFocusQueryFailed"),
        sticky_target_error: None,
        accessibility_granted: true,
        microphone_blocked: false,
    }).await;
    let mut events = backend.subscribe();
    let error = backend.start_dictation().await.expect_err("cannot record without a verified target");
    assert_eq!(error.message, "未开始录音：暂时无法获取当前应用的输入框信息，请稍后重试。");
    assert!(engine.actions().is_empty());
    assert_eq!(inserter.rejected.lock().unwrap()[0].1, "dictationCaptureFocusQueryFailed");
    let mut seen = false;
    while let Ok(event) = events.try_recv() {
        if let BackendEventKind::DictationStateChanged(state) = event.kind {
            if state.phase == DictationPhase::Failed {
                assert_eq!(state.failure_reason.as_deref(), Some("dictationCaptureFocusQueryFailed"));
                assert_eq!(insertion_preflight::failure_message_for_start(&state), Some(error.message.as_str()));
                seen = true;
            }
        }
    }
    assert!(seen);
    backend.shutdown().await.unwrap();
}
type Task<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

#[derive(Clone)]
struct NativeInserter {
    checks: Arc<Mutex<StartChecks<'static>>>,
    rejected: Arc<Mutex<Vec<(SessionId, &'static str)>>>,
    delegate: FixtureTextInserter,
    guard: Arc<dictation_guard::CommitGuard>,
}
impl TextInserter for NativeInserter {
    fn begin(
        &self,
        session_id: SessionId,
        context: Arc<DictationContext>,
    ) -> Task<Result<Arc<dyn TextInsertionSession>, BackendError>> {
        let mut checks = *self.checks.lock().unwrap();
        checks.sticky_target_error = self.guard.rejection_cause();
        let rejected = self.rejected.clone();
        let delegate = self.delegate.clone();
        Box::pin(async move {
            validate_start(checks, |reason| {
                rejected.lock().unwrap().push((session_id, reason))
            })?;
            delegate.begin(session_id, context).await
        })
    }
}

async fn backend(
    checks: StartChecks<'static>,
) -> (
    OpenLessBackend,
    FixtureDictationEngine,
    NativeInserter,
    tempfile::TempDir,
) {
    backend_with_inserter(
        checks,
        FixtureTextInserter::with_outcome(InsertOutcome::Inserted),
    )
    .await
}

async fn backend_with_inserter(
    checks: StartChecks<'static>,
    delegate: FixtureTextInserter,
) -> (
    OpenLessBackend,
    FixtureDictationEngine,
    NativeInserter,
    tempfile::TempDir,
) {
    backend_with_context(checks, delegate, None).await
}

async fn backend_with_context(
    checks: StartChecks<'static>,
    delegate: FixtureTextInserter,
    host_context: Option<Arc<dyn HostContextAdapter>>,
) -> (
    OpenLessBackend,
    FixtureDictationEngine,
    NativeInserter,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Arc::new(InMemoryCredentialStore::default());
    credentials
        .write(
            CredentialKey::new(
                CredentialNamespace::Llm,
                Some("ark".into()),
                LLM_API_KEY_ACCOUNT,
            )
            .unwrap(),
            SecretValue::new("fixture-key"),
        )
        .await
        .unwrap();
    let engine = FixtureDictationEngine::successful("fixture speech", "fixture result");
    let inserter = NativeInserter {
        checks: Arc::new(Mutex::new(checks)),
        rejected: Arc::new(Mutex::new(Vec::new())),
        delegate,
        guard: Arc::new(dictation_guard::CommitGuard::new(
            dictation_guard::Fingerprint {
                pid: 42,
                text: String::new(),
                selection: (0, 0),
            },
        )),
    };
    let mut deps = BackendDependencies::unsupported();
    deps.host_actions = Arc::new(RecordingHostActions::default());
    deps.text_inserter = Arc::new(inserter.clone());
    deps.dictation_engine = Arc::new(engine.clone());
    deps.task_spawner = Arc::new(TokioTaskSpawner);
    deps.credential_store = credentials;
    if let Some(host_context) = host_context {
        deps.services.host_context = host_context;
    }
    let backend = OpenLessBackend::new(
        BackendConfig {
            data_dir: dir.path().into(),
            ..Default::default()
        },
        deps,
    )
    .unwrap();
    backend.start().await.unwrap();
    (backend, engine, inserter, dir)
}

fn ready() -> StartChecks<'static> {
    StartChecks {
        target_available: true,
        capture_error: None,
        sticky_target_error: None,
        accessibility_granted: true,
        microphone_blocked: false,
    }
}

struct WaitingContext {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}
impl HostContextAdapter for WaitingContext {
    fn capture(&self, _: bool) -> Task<Result<HostContextCapture, BackendError>> {
        let entered = self.entered.clone();
        let release = self.release.clone();
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            Ok(HostContextCapture::default())
        })
    }
}

#[tokio::test]
async fn sticky_focus_loss_during_context_wait_is_rejected_before_audio() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (backend, engine, inserter, _dir) = backend_with_context(
        ready(),
        FixtureTextInserter::with_outcome(InsertOutcome::Inserted),
        Some(Arc::new(WaitingContext {
            entered: entered.clone(),
            release: release.clone(),
        })),
    )
    .await;
    let backend = Arc::new(backend);
    let mut events = backend.subscribe();
    let start = tokio::spawn({
        let backend = backend.clone();
        async move { backend.start_dictation().await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), entered.notified())
        .await
        .expect("start must reach context capture");
    assert_eq!(backend.snapshot().dictation.phase, DictationPhase::Starting);
    inserter
        .guard
        .invalidate_with_reason("dictationTargetWindowChanged");
    release.notify_one();
    let error = start
        .await
        .unwrap()
        .expect_err("an already invalidated original destination must not open audio");
    assert!(engine.actions().is_empty());
    assert!(inserter.delegate.actions().is_empty());
    assert_eq!(
        inserter.rejected.lock().unwrap()[0].1,
        "dictationTargetWindowChanged"
    );
    let mut failed_count = 0;
    while let Ok(event) = events.try_recv() {
        if let BackendEventKind::DictationStateChanged(state) = event.kind {
            if state.phase == DictationPhase::Failed {
                failed_count += 1;
                assert_eq!(
                    event.session_id,
                    Some(inserter.rejected.lock().unwrap()[0].0)
                );
                assert_eq!(state.failure_stage, Some(DictationPhase::Starting));
                assert_eq!(
                    state.failure_reason.as_deref(),
                    Some("dictationTargetChanged")
                );
                assert_eq!(
                    insertion_preflight::failure_message_for_start(&state),
                    Some(error.message.as_str())
                );
            }
        }
    }
    assert_eq!(failed_count, 1);
    assert!(backend.list_history().unwrap().is_empty());
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn unchanged_target_after_context_wait_still_records_and_inserts() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (backend, engine, inserter, _dir) = backend_with_context(
        ready(),
        FixtureTextInserter::with_outcome(InsertOutcome::Inserted),
        Some(Arc::new(WaitingContext {
            entered: entered.clone(),
            release: release.clone(),
        })),
    )
    .await;
    let backend = Arc::new(backend);
    let start = tokio::spawn({
        let backend = backend.clone();
        async move { backend.start_dictation().await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), entered.notified())
        .await
        .expect("start must reach context capture");
    assert!(engine.actions().is_empty());
    assert_eq!(inserter.guard.rejection_cause(), None);
    release.notify_one();
    let session_id = start.await.unwrap().unwrap();
    assert_eq!(
        backend.stop_dictation().await.unwrap().inserted,
        DictationInsertStatus::Inserted
    );
    assert!(inserter.rejected.lock().unwrap().is_empty());
    assert_eq!(
        engine.actions(),
        vec![
            openless_core::testing::FixtureEngineAction::Start(session_id),
            openless_core::testing::FixtureEngineAction::Finish(session_id)
        ]
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn known_missing_destination_never_starts_audio_or_recognition() {
    let (backend, engine, inserter, _dir) = backend(StartChecks {
        target_available: false,
        capture_error: Some("dictationTargetNotEditable"),
        ..ready()
    })
    .await;
    let mut events = backend.subscribe();
    let error = backend
        .start_dictation()
        .await
        .expect_err("a known missing destination must reject startup");
    assert!(
        engine.actions().is_empty(),
        "audio/recognition must not start or finish"
    );
    assert!(
        inserter.delegate.actions().is_empty(),
        "no native insertion preparation is needed"
    );
    let mut failed = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let BackendEventKind::DictationStateChanged(state) = event.kind {
            if state.phase == DictationPhase::Failed {
                failed.push((event.session_id, state));
            }
        }
    }
    assert_eq!(failed.len(), 1);
    let (session_id, state) = &failed[0];
    assert_eq!(state.failure_stage, Some(DictationPhase::Starting));
    assert!(!state.recording_ready);
    assert_eq!(state.elapsed_ms, 0);
    assert_eq!(
        insertion_preflight::failure_message_for_start(state),
        Some(error.message.as_str()),
        "the error capsule must give the same actionable startup explanation"
    );
    assert_eq!(
        inserter.rejected.lock().unwrap().as_slice(),
        &[(session_id.unwrap(), "dictationTargetNotEditable")]
    );
    assert!(
        backend.list_history().unwrap().is_empty(),
        "a rejected startup must not invent a failed recording history row"
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_accessibility_stops_startup_and_leaves_the_next_valid_session_usable() {
    let (backend, engine, inserter, _dir) = backend(StartChecks {
        accessibility_granted: false,
        ..ready()
    })
    .await;
    let error = backend
        .start_dictation()
        .await
        .expect_err("captured focus does not override a revoked permission");
    assert_eq!(error.code, BackendErrorCode::PermissionDenied);
    assert_eq!(error.diagnostic_reason(), "accessibilityDenied");
    assert!(engine.actions().is_empty());
    assert!(inserter.delegate.actions().is_empty());
    assert_eq!(
        inserter.rejected.lock().unwrap()[0].1,
        "accessibilityDenied"
    );
    assert!(backend.list_history().unwrap().is_empty());

    *inserter.checks.lock().unwrap() = ready();
    let session_id = backend
        .start_dictation()
        .await
        .expect("a rejected startup must release its lease");
    assert_eq!(
        backend.stop_dictation().await.unwrap().inserted,
        DictationInsertStatus::Inserted
    );
    let history = backend.list_history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, session_id.to_string());
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_microphone_denial_is_rejected_before_native_capture() {
    let (backend, engine, inserter, _dir) = backend(StartChecks {
        microphone_blocked: true,
        ..ready()
    })
    .await;
    let error = backend
        .start_dictation()
        .await
        .expect_err("known denial must not start the engine");
    assert_eq!(error.code, BackendErrorCode::PermissionDenied);
    assert_eq!(error.diagnostic_reason(), "PermissionDenied");
    assert!(engine.actions().is_empty());
    assert_eq!(inserter.rejected.lock().unwrap()[0].1, "PermissionDenied");
    assert!(backend.list_history().unwrap().is_empty());
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn protected_targets_stay_blocked_and_show_the_corresponding_startup_reason() {
    for reason in ["secureInputActive", "secureTextField", "blockedApp"] {
        let (backend, engine, inserter, _dir) = backend(StartChecks {
            target_available: false,
            capture_error: Some(reason),
            ..ready()
        })
        .await;
        let mut events = backend.subscribe();
        let error = backend.start_dictation().await.unwrap_err();
        assert_eq!(error.diagnostic_reason(), reason);
        assert_eq!(inserter.rejected.lock().unwrap()[0].1, reason);
        assert!(engine.actions().is_empty());
        while let Ok(event) = events.try_recv() {
            if let BackendEventKind::DictationStateChanged(state) = event.kind {
                if state.phase == DictationPhase::Failed {
                    assert_eq!(
                        insertion_preflight::failure_message_for_start(&state),
                        Some(error.message.as_str())
                    );
                }
            }
        }
        assert!(backend.list_history().unwrap().is_empty());
        backend.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn non_inserting_recordings_are_not_rejected_for_missing_text_target() {
    let (backend, engine, inserter, _dir) = backend(StartChecks {
        target_available: false,
        accessibility_granted: false,
        ..ready()
    })
    .await;
    let session_id = backend
        .start_dictation_with_options(DictationStartOptions {
            insert_text: false,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        backend.stop_dictation().await.unwrap().inserted,
        DictationInsertStatus::NotRequested
    );
    assert!(inserter.rejected.lock().unwrap().is_empty());
    assert!(inserter.delegate.actions().is_empty());
    assert_eq!(
        engine.actions(),
        vec![
            openless_core::testing::FixtureEngineAction::Start(session_id),
            openless_core::testing::FixtureEngineAction::Finish(session_id)
        ]
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_compatible_captured_target_ignores_an_earlier_capability_probe_error() {
    let (backend, _engine, inserter, _dir) = backend(StartChecks {
        capture_error: Some("voiceEditValueUnavailable"),
        ..ready()
    })
    .await;
    backend.start_dictation().await.unwrap();
    assert_eq!(
        backend.stop_dictation().await.unwrap().inserted,
        DictationInsertStatus::Inserted
    );
    assert!(inserter.rejected.lock().unwrap().is_empty());
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_real_final_insertion_failure_still_preserves_result_history_without_retrying() {
    let delegate = FixtureTextInserter::failing(BackendError::new(
        BackendErrorCode::Platform,
        "fixture final insertion failure",
    ));
    let (backend, engine, inserter, _dir) = backend_with_inserter(ready(), delegate).await;
    let mut events = backend.subscribe();
    let session_id = backend.start_dictation().await.unwrap();
    assert!(backend.stop_dictation().await.is_err());
    let history = backend.list_history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, session_id.to_string());
    assert_eq!(history[0].raw_transcript, "fixture speech");
    assert_eq!(history[0].final_text, "fixture result");
    assert_eq!(history[0].error_code.as_deref(), Some("insertFailed"));
    assert_eq!(history[0].insert_status, HistoryInsertStatus::Failed);
    assert!(inserter.rejected.lock().unwrap().is_empty());
    assert_eq!(
        engine.actions(),
        vec![
            openless_core::testing::FixtureEngineAction::Start(session_id),
            openless_core::testing::FixtureEngineAction::Finish(session_id)
        ]
    );
    assert_eq!(
        inserter
            .delegate
            .actions()
            .iter()
            .filter(|action| matches!(
                action,
                openless_core::testing::FixtureInsertionAction::Insert { .. }
            ))
            .count(),
        1
    );
    while let Ok(event) = events.try_recv() {
        if let BackendEventKind::DictationStateChanged(state) = event.kind {
            if state.phase == DictationPhase::Failed {
                assert_ne!(state.failure_stage, Some(DictationPhase::Starting));
                assert_eq!(insertion_preflight::failure_message_for_start(&state), None);
            }
        }
    }
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn unknown_native_errors_are_redacted_before_diagnostics_and_feedback() {
    let (backend, engine, inserter, _dir) = backend(StartChecks {
        target_available: false,
        capture_error: Some("PRIVATE DOCUMENT CONTENT"),
        ..ready()
    })
    .await;
    let error = backend.start_dictation().await.unwrap_err();
    assert_eq!(error.diagnostic_reason(), "dictationTargetUnavailable");
    assert!(!error.message.contains("PRIVATE"));
    assert_eq!(
        inserter.rejected.lock().unwrap()[0].1,
        "captureReasonUnavailable"
    );
    assert!(engine.actions().is_empty());
    backend.shutdown().await.unwrap();
}
