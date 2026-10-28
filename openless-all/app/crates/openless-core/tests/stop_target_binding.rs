//! Public stop-time binding behavior with synthetic target identities only.
use openless_core::credentials::{
    CredentialKey, CredentialNamespace, CredentialStore, SecretValue, LLM_API_KEY_ACCOUNT,
};
use openless_core::testing::{FixtureDictationEngine, RecordingHostActions};
use openless_core::*;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
type Task<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

#[derive(Default)]
struct NativeState {
    current: AtomicUsize,
    stop_captures: AtomicUsize,
    delivered: Mutex<Vec<usize>>,
    unavailable: AtomicBool,
    prepare_fails: AtomicBool,
    initial_prepare_fails: AtomicBool,
    context_fails: AtomicBool,
    mic_running: AtomicBool,
    events: Mutex<Vec<&'static str>>,
    reads: Mutex<Vec<(usize, bool)>>,
    reader_gate: Mutex<Option<(usize, Arc<Gate>)>>,
    prepare_gate: Mutex<Option<Arc<Gate>>>,
    start_gate: Mutex<Option<Arc<Gate>>>,
    captured_stop: tokio::sync::Notify,
    capture_gate: Mutex<Option<Arc<CaptureGate>>>,
}
struct CaptureGate {
    entered: tokio::sync::Notify,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
    signal: std::sync::mpsc::Sender<()>,
}
impl CaptureGate {
    fn new() -> Self {
        let (signal, release) = std::sync::mpsc::channel();
        Self {
            entered: tokio::sync::Notify::new(),
            release: Mutex::new(release),
            signal,
        }
    }
}
#[derive(Default)]
struct Gate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
#[derive(Clone)]
struct Inserter {
    state: Arc<NativeState>,
    bound: Option<usize>,
}
struct Reader {
    target: usize,
    state: Arc<NativeState>,
}
impl HostContextAdapter for Reader {
    fn capture(&self, include: bool) -> Task<Result<HostContextCapture, BackendError>> {
        let target = self.target;
        let state = self.state.clone();
        let gate = state
            .reader_gate
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(id, _)| *id == target)
            .map(|(_, gate)| gate.clone());
        Box::pin(async move {
            state.reads.lock().unwrap().push((target, include));
            if target == 2 {
                state.events.lock().unwrap().push("context_read");
            }
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            if target == 2 && state.context_fails.load(Ordering::Acquire) {
                return Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "fixture context unavailable",
                ));
            }
            Ok(HostContextCapture {
                front_app: Some(if target == 2 {
                    "Terminal (com.apple.Terminal)".into()
                } else {
                    format!("fixture-app-{target}")
                }),
                cursor_context: include.then(|| format!("fixture-context-{target}")),
            })
        })
    }
}
impl Inserter {
    fn captured(&self) -> CapturedTextTarget {
        let target = self.state.current.load(Ordering::Acquire);
        CapturedTextTarget {
            inserter: Arc::new(Self {
                state: self.state.clone(),
                bound: Some(target),
            }),
            host_context: Arc::new(Reader {
                target,
                state: self.state.clone(),
            }),
        }
    }
}
impl TextInserter for Inserter {
    fn capture_target(&self) -> Option<CapturedTextTarget> {
        Some(self.captured())
    }
    fn capture_target_at_stop(&self, _: SessionId) -> StopTargetCapture {
        self.state.stop_captures.fetch_add(1, Ordering::AcqRel);
        self.state.captured_stop.notify_one();
        self.state.events.lock().unwrap().push("capture_target");
        let snapshot = if self.state.unavailable.load(Ordering::Acquire) {
            StopTargetCapture::Unavailable(BackendError::new(
                BackendErrorCode::Platform,
                "fixture stop target unavailable",
            ))
        } else {
            StopTargetCapture::Captured(self.captured())
        };
        let gate = self.state.capture_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            gate.entered.notify_one();
            let _ = gate
                .release
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(3));
        }
        snapshot
    }
    fn begin(
        &self,
        _: SessionId,
        _: Arc<DictationContext>,
    ) -> Task<Result<Arc<dyn TextInsertionSession>, BackendError>> {
        let state = self.state.clone();
        let target = self.bound.unwrap();
        let gate = if target == 2 {
            state.prepare_gate.lock().unwrap().clone()
        } else {
            None
        };
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            if (target == 2 && state.prepare_fails.load(Ordering::Acquire))
                || (target == 1 && state.initial_prepare_fails.load(Ordering::Acquire))
            {
                return Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "fixture final preparation failed",
                ));
            }
            Ok(Arc::new(Session { state, target }) as Arc<dyn TextInsertionSession>)
        })
    }
}
struct Engine {
    delegate: FixtureDictationEngine,
    state: Arc<NativeState>,
}
impl DictationEngine for Engine {
    fn start(
        &self,
        id: SessionId,
        context: Arc<DictationContext>,
        progress: Arc<dyn EngineProgressSink>,
    ) -> Task<Result<(), BackendError>> {
        let start = self.delegate.start(id, context, progress);
        let state = self.state.clone();
        let gate = state.start_gate.lock().unwrap().clone();
        Box::pin(async move {
            state.mic_running.store(true, Ordering::Release);
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            start.await
        })
    }
    fn stop_recording(&self, _: SessionId) -> Task<Result<bool, BackendError>> {
        self.state.events.lock().unwrap().push("stop_requested");
        let state = self.state.clone();
        Box::pin(async move {
            state.mic_running.store(false, Ordering::Release);
            state.events.lock().unwrap().push("mic_stopped");
            Ok(true)
        })
    }
    fn update_context(
        &self,
        id: SessionId,
        context: Arc<DictationContext>,
    ) -> Task<Result<(), BackendError>> {
        self.delegate.update_context(id, context)
    }
    fn finish(
        &self,
        id: SessionId,
        progress: Arc<dyn EngineProgressSink>,
    ) -> Task<Result<EngineResult, EngineFailure>> {
        self.delegate.finish(id, progress)
    }
    fn cancel(&self, id: SessionId) -> Task<Result<(), BackendError>> {
        self.state.mic_running.store(false, Ordering::Release);
        self.delegate.cancel(id)
    }
}
struct Session {
    state: Arc<NativeState>,
    target: usize,
}
impl TextInsertionSession for Session {
    fn supports_streaming(&self) -> bool {
        false
    }
    fn write(&self, _: String) -> Task<Result<InsertWriteResult, BackendError>> {
        panic!("final-only fixture")
    }
    fn copy(&self, _: String) -> Task<Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
    fn finish(&self, _: String) -> Task<Result<InsertOutcome, BackendError>> {
        let state = self.state.clone();
        let target = self.target;
        Box::pin(async move {
            if state.current.load(Ordering::Acquire) != target {
                return Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "fixture target changed after stop",
                ));
            }
            state.delivered.lock().unwrap().push(target);
            Ok(InsertOutcome::Inserted)
        })
    }
    fn cancel(&self) -> Task<Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
}
struct TestDir(std::path::PathBuf);
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
async fn fixture() -> (
    Arc<OpenLessBackend>,
    Arc<NativeState>,
    FixtureDictationEngine,
    TestDir,
) {
    let dir = TestDir(
        std::env::temp_dir().join(format!("speak-more-stop-binding-{}", uuid::Uuid::new_v4())),
    );
    let state = Arc::new(NativeState::default());
    state.current.store(1, Ordering::Release);
    let engine =
        FixtureDictationEngine::successful("fixture recorded speech", "fixture final result");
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
    let mut deps = BackendDependencies::unsupported();
    deps.credential_store = credentials;
    deps.host_actions = Arc::new(RecordingHostActions::default());
    deps.task_spawner = Arc::new(TokioTaskSpawner);
    deps.dictation_engine = Arc::new(Engine {
        delegate: engine.clone(),
        state: state.clone(),
    });
    deps.text_inserter = Arc::new(Inserter {
        state: state.clone(),
        bound: None,
    });
    let backend = Arc::new(
        OpenLessBackend::new(
            BackendConfig {
                data_dir: dir.0.clone(),
                ..Default::default()
            },
            deps,
        )
        .unwrap(),
    );
    backend.start().await.unwrap();
    (backend, state, engine, dir)
}
#[tokio::test]
async fn recording_can_move_from_a_to_b_and_stops_into_b() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    let result = backend
        .stop_dictation()
        .await
        .expect("stop must bind the current target B");
    assert_eq!(result.inserted, DictationInsertStatus::Inserted);
    assert_eq!(*state.delivered.lock().unwrap(), vec![2]);
    assert_eq!(state.stop_captures.load(Ordering::Acquire), 1);
    backend.shutdown().await.unwrap();
}
fn configure(backend: &OpenLessBackend, change: impl FnOnce(&mut UserPreferences)) {
    let mut preferences = backend.get_preferences();
    change(&mut preferences);
    backend
        .update_settings(
            preferences,
            SettingsUpdateOptions::STRICT,
            &NoopSettingsRuntime,
        )
        .unwrap();
}
async fn entered(gate: &Gate) {
    tokio::time::timeout(std::time::Duration::from_secs(3), gate.entered.notified())
        .await
        .expect("fixture gate was not reached");
}
#[tokio::test]
async fn cursor_context_revoked_before_stop_is_not_read_or_sent() {
    let (backend, state, engine, _dir) = fixture().await;
    configure(&backend, |p| p.cursor_context_enabled = true);
    backend.start_dictation().await.unwrap();
    configure(&backend, |p| p.cursor_context_enabled = false);
    state.current.store(2, Ordering::Release);
    backend.stop_dictation().await.unwrap();
    assert!(
        state.reads.lock().unwrap().contains(&(2, false)),
        "stop reader must receive the revoked cursor permission"
    );
    assert_eq!(
        engine.contexts().last().unwrap().polish.cursor_context,
        None
    );
    backend.shutdown().await.unwrap();
}
#[tokio::test]
async fn final_context_uses_b_and_start_configuration_while_preserving_stop_translation() {
    let (backend, state, engine, _dir) = fixture().await;
    configure(&backend, |p| {
        p.cursor_context_enabled = true;
        p.macos_newline_mode = openless_core::shared_types::MacosNewlineMode::Auto;
        p.translation_target_language = "English".into();
        p.working_languages = vec!["简体中文".into()];
    });
    backend
        .add_vocabulary("fixture-before".into(), None)
        .unwrap();
    backend.start_dictation().await.unwrap();
    let initial = engine.contexts()[0].clone();
    configure(&backend, |p| {
        p.macos_newline_mode = openless_core::shared_types::MacosNewlineMode::ShiftReturn
    });
    backend
        .add_vocabulary("fixture-after".into(), None)
        .unwrap();
    state.current.store(2, Ordering::Release);
    backend
        .stop_dictation_with_options(DictationStopOptions {
            translation_requested: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    let final_context = engine.contexts().last().unwrap().clone();
    assert_eq!(
        final_context.polish.front_app.as_deref(),
        Some("Terminal (com.apple.Terminal)")
    );
    assert_eq!(
        final_context.polish.cursor_context.as_deref(),
        Some("fixture-context-2")
    );
    assert_eq!(
        final_context.insertion.macos_newline_mode,
        openless_core::shared_types::MacosNewlineMode::LineFeed
    );
    assert_eq!(final_context.asr, initial.asr);
    assert_eq!(final_context.llm, initial.llm);
    assert_eq!(final_context.polish.hotwords, initial.polish.hotwords);
    assert_eq!(
        final_context.polish.style_system_prompt,
        initial.polish.style_system_prompt
    );
    assert!(final_context.polish.translation_active);
    backend.shutdown().await.unwrap();
}
#[tokio::test]
async fn stop_stops_audio_before_context_wait_and_never_retargets_b_to_c() {
    let (backend, state, engine, _dir) = fixture().await;
    configure(&backend, |p| p.cursor_context_enabled = true);
    backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    let gate = Arc::new(Gate::default());
    *state.reader_gate.lock().unwrap() = Some((2, gate.clone()));
    let stopping = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation().await }
    });
    entered(&gate).await;
    assert!(!state.mic_running.load(Ordering::Acquire));
    let events = state.events.lock().unwrap().clone();
    assert!(
        events.iter().position(|e| *e == "stop_requested")
            < events.iter().position(|e| *e == "capture_target")
    );
    assert!(
        events.iter().position(|e| *e == "mic_stopped")
            < events.iter().position(|e| *e == "context_read")
    );
    state.current.store(3, Ordering::Release);
    gate.release.notify_one();
    assert!(stopping.await.unwrap().is_err());
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_eq!(state.stop_captures.load(Ordering::Acquire), 1);
    assert_eq!(
        engine
            .contexts()
            .last()
            .unwrap()
            .polish
            .cursor_context
            .as_deref(),
        Some("fixture-context-2")
    );
    let history = backend.list_history().unwrap();
    assert_eq!(history[0].final_text, "fixture final result");
    backend.shutdown().await.unwrap();
}
#[tokio::test]
async fn unavailable_or_failed_new_preparation_keeps_generated_results_without_falling_back() {
    for unavailable in [true, false] {
        let (backend, state, engine, _dir) = fixture().await;
        configure(&backend, |p| p.cursor_context_enabled = true);
        backend.start_dictation().await.unwrap();
        state.current.store(2, Ordering::Release);
        state.unavailable.store(unavailable, Ordering::Release);
        state.prepare_fails.store(!unavailable, Ordering::Release);
        assert!(backend.stop_dictation().await.is_err());
        assert!(state.delivered.lock().unwrap().is_empty());
        let history = backend.list_history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].raw_transcript, "fixture recorded speech");
        assert_eq!(history[0].final_text, "fixture final result");
        assert_eq!(history[0].error_code.as_deref(), Some("insertFailed"));
        if unavailable {
            let contexts = engine.contexts();
            let context = contexts.last().unwrap();
            assert_eq!(context.polish.front_app, None);
            assert_eq!(context.polish.cursor_context, None);
        }
        backend.shutdown().await.unwrap();
    }
}
#[tokio::test]
async fn unavailable_host_context_clears_a_context_and_still_inserts_into_b() {
    let (backend, state, engine, _dir) = fixture().await;
    configure(&backend, |p| p.cursor_context_enabled = true);
    backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    state.context_fails.store(true, Ordering::Release);
    backend.stop_dictation().await.unwrap();
    let contexts = engine.contexts();
    let context = contexts.last().unwrap();
    assert_eq!(context.polish.front_app, None);
    assert_eq!(context.polish.cursor_context, None);
    assert_eq!(*state.delivered.lock().unwrap(), vec![2]);
    backend.shutdown().await.unwrap();
}
#[tokio::test]
async fn cursor_permission_cannot_be_upgraded_mid_recording() {
    let (backend, state, engine, _dir) = fixture().await;
    configure(&backend, |p| p.cursor_context_enabled = false);
    backend.start_dictation().await.unwrap();
    configure(&backend, |p| p.cursor_context_enabled = true);
    state.current.store(2, Ordering::Release);
    backend.stop_dictation().await.unwrap();
    assert!(state.reads.lock().unwrap().contains(&(2, false)));
    assert_eq!(
        engine.contexts().last().unwrap().polish.cursor_context,
        None
    );
    backend.shutdown().await.unwrap();
}
#[tokio::test]
async fn cursor_permission_revoked_while_context_is_pending_discards_the_returned_text() {
    let (backend, state, engine, _dir) = fixture().await;
    configure(&backend, |p| p.cursor_context_enabled = true);
    backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    let gate = Arc::new(Gate::default());
    *state.reader_gate.lock().unwrap() = Some((2, gate.clone()));
    let stopping = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation().await }
    });
    entered(&gate).await;
    configure(&backend, |p| p.cursor_context_enabled = false);
    gate.release.notify_one();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        engine.contexts().last().unwrap().polish.cursor_context,
        None
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn cursor_permission_revoked_while_new_inserter_prepares_is_not_sent_to_engine() {
    let (backend, state, engine, _dir) = fixture().await;
    configure(&backend, |p| p.cursor_context_enabled = true);
    backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    let gate = Arc::new(Gate::default());
    *state.prepare_gate.lock().unwrap() = Some(gate.clone());
    let stopping = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation().await }
    });
    entered(&gate).await;
    configure(&backend, |p| p.cursor_context_enabled = false);
    gate.release.notify_one();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        engine.contexts().last().unwrap().polish.cursor_context,
        None
    );
    backend.shutdown().await.unwrap();
}
#[tokio::test]
async fn duplicate_stop_during_context_wait_captures_and_commits_only_once() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    let gate = Arc::new(Gate::default());
    *state.reader_gate.lock().unwrap() = Some((2, gate.clone()));
    let first = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation().await }
    });
    entered(&gate).await;
    assert_eq!(
        backend.stop_dictation().await.unwrap_err().code,
        BackendErrorCode::Busy
    );
    assert_eq!(state.stop_captures.load(Ordering::Acquire), 1);
    gate.release.notify_one();
    first.await.unwrap().unwrap();
    assert_eq!(*state.delivered.lock().unwrap(), vec![2]);
    backend.shutdown().await.unwrap();
}

async fn next_session(backend: &OpenLessBackend) -> SessionId {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            match backend.start_dictation().await {
                Ok(session) => break session,
                Err(error) if error.code == BackendErrorCode::Busy => {
                    tokio::task::yield_now().await
                }
                Err(error) => panic!("unexpected replacement startup error: {:?}", error.code),
            }
        }
    })
    .await
    .expect("cleanup left the recording permanently busy")
}

#[tokio::test]
async fn cancel_during_context_wait_cannot_install_a_into_replacement_session_b() {
    let (backend, state, _engine, _dir) = fixture().await;
    let old = backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    let gate = Arc::new(Gate::default());
    *state.reader_gate.lock().unwrap() = Some((2, gate.clone()));
    let stopping = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation_session(old).await }
    });
    entered(&gate).await;
    backend.cancel_dictation(Some(old)).await.unwrap();
    state.current.store(3, Ordering::Release);
    let new = next_session(&backend).await;
    assert_ne!(old, new);
    gate.release.notify_one();
    assert_eq!(
        stopping.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    assert_eq!(backend.snapshot().dictation.session_id, Some(new));
    backend.stop_dictation_session(new).await.unwrap();
    assert_eq!(*state.delivered.lock().unwrap(), vec![3]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn dropping_stop_while_context_waits_releases_claim_and_cancels_resources() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    let gate = Arc::new(Gate::default());
    *state.reader_gate.lock().unwrap() = Some((2, gate.clone()));
    let stopping = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation().await }
    });
    entered(&gate).await;
    stopping.abort();
    assert!(stopping.await.unwrap_err().is_cancelled());
    assert!(!state.mic_running.load(Ordering::Acquire));
    state.current.store(3, Ordering::Release);
    let new = next_session(&backend).await;
    backend.stop_dictation_session(new).await.unwrap();
    assert_eq!(*state.delivered.lock().unwrap(), vec![3]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn starting_stop_freezes_once_before_waiting_for_startup() {
    let (backend, state, engine, _dir) = fixture().await;
    let gate = Arc::new(Gate::default());
    *state.start_gate.lock().unwrap() = Some(gate.clone());
    let starting = tokio::spawn({
        let backend = backend.clone();
        async move { backend.start_dictation().await }
    });
    entered(&gate).await;
    state.current.store(2, Ordering::Release);
    let stopping = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation().await }
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        state.captured_stop.notified(),
    )
    .await
    .unwrap();
    assert_eq!(
        backend.stop_dictation().await.unwrap_err().code,
        BackendErrorCode::Busy
    );
    state.current.store(3, Ordering::Release);
    gate.release.notify_one();
    starting.await.unwrap().unwrap();
    assert!(stopping.await.unwrap().is_err());
    assert_eq!(state.stop_captures.load(Ordering::Acquire), 1);
    assert_eq!(
        engine
            .contexts()
            .last()
            .unwrap()
            .polish
            .front_app
            .as_deref(),
        Some("Terminal (com.apple.Terminal)")
    );
    assert!(state.delivered.lock().unwrap().is_empty());
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn initial_preflight_failure_during_queued_stop_cannot_leave_a_claim_or_fake_recording() {
    let (backend, state, engine, _dir) = fixture().await;
    state.initial_prepare_fails.store(true, Ordering::Release);
    let gate = Arc::new(Gate::default());
    *state.reader_gate.lock().unwrap() = Some((1, gate.clone()));
    let starting = tokio::spawn({
        let backend = backend.clone();
        async move { backend.start_dictation().await }
    });
    entered(&gate).await;
    state.current.store(2, Ordering::Release);
    let stopping = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation().await }
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        state.captured_stop.notified(),
    )
    .await
    .unwrap();
    gate.release.notify_one();
    assert!(starting.await.unwrap().is_err());
    assert!(stopping.await.unwrap().is_err());
    assert!(engine.actions().is_empty());
    assert_eq!(state.stop_captures.load(Ordering::Acquire), 1);
    state.current.store(3, Ordering::Release);
    state.initial_prepare_fails.store(false, Ordering::Release);
    let next = next_session(&backend).await;
    backend.stop_dictation_session(next).await.unwrap();
    assert_eq!(*state.delivered.lock().unwrap(), vec![3]);
    backend.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancellation_during_synchronous_capture_does_not_hold_state_or_touch_a_successor() {
    let (backend, state, _engine, _dir) = fixture().await;
    let old = backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    let gate = Arc::new(CaptureGate::new());
    *state.capture_gate.lock().unwrap() = Some(gate.clone());
    let stopping = tokio::spawn({
        let backend = backend.clone();
        async move { backend.stop_dictation_session(old).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), gate.entered.notified())
        .await
        .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        backend.cancel_dictation(Some(old)),
    )
    .await
    .expect("native capture held the state lock")
    .unwrap();
    state.current.store(3, Ordering::Release);
    let new = next_session(&backend).await;
    gate.signal.send(()).unwrap();
    assert_eq!(
        stopping.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    assert_eq!(backend.snapshot().dictation.session_id, Some(new));
    backend.stop_dictation_session(new).await.unwrap();
    assert_eq!(*state.delivered.lock().unwrap(), vec![3]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn fn_toggle_and_session_button_share_the_same_final_target_rule() {
    for button in [false, true] {
        let (backend, state, _engine, _dir) = fixture().await;
        if button {
            let session = backend.start_dictation().await.unwrap();
            state.current.store(2, Ordering::Release);
            backend.stop_dictation_session(session).await.unwrap();
        } else {
            configure(&backend, |p| {
                p.hotkey.mode = openless_core::HotkeyMode::Toggle
            });
            let at = std::time::Instant::now();
            backend
                .dispatch_dictation_hotkey_edge(DictationHotkeyEdge::Pressed { press_id: 1, at })
                .await
                .unwrap();
            backend
                .dispatch_dictation_hotkey_edge(DictationHotkeyEdge::Released {
                    press_id: 1,
                    at: at + std::time::Duration::from_millis(300),
                })
                .await
                .unwrap();
            state.current.store(2, Ordering::Release);
            let result = backend
                .dispatch_dictation_hotkey_edge(DictationHotkeyEdge::Pressed {
                    press_id: 2,
                    at: at + std::time::Duration::from_secs(1),
                })
                .await
                .unwrap();
            assert!(matches!(result, CliDispatchOutcome::DictationCompleted(_)));
        }
        assert_eq!(state.stop_captures.load(Ordering::Acquire), 1);
        assert_eq!(*state.delivered.lock().unwrap(), vec![2]);
        backend.shutdown().await.unwrap();
    }
}
