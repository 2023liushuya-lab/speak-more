//! Public final-delivery target behavior using fixed synthetic identities only.
use openless_core::credentials::{
    CredentialKey, CredentialNamespace, CredentialStore, SecretValue, LLM_API_KEY_ACCOUNT,
};
use openless_core::ports::CommitTargetCapture;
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
struct Gate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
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
struct NativeState {
    deferred_start: AtomicBool,
    current: AtomicUsize,
    commit_hooks: AtomicUsize,
    commit_captures: AtomicUsize,
    delivered: Mutex<Vec<usize>>,
    stop_unavailable: AtomicBool,
    commit_unavailable: AtomicBool,
    preparation_fails_for: AtomicUsize,
    cleanup_fails_once_for: AtomicUsize,
    finish_gate: Gate,
    begin_gate: Mutex<Option<(usize, Arc<Gate>)>>,
    cleanup_gate: Mutex<Option<(usize, Arc<Gate>)>>,
    reader_gate: Mutex<Option<(usize, Arc<Gate>)>>,
    capture_gate: Mutex<Option<Arc<CaptureGate>>>,
    force_context_on_false: AtomicBool,
    same_app: AtomicBool,
    reads: Mutex<Vec<(usize, bool)>>,
    begun: Mutex<Vec<(usize, Arc<DictationContext>)>>,
}

#[derive(Clone)]
struct Inserter {
    state: Arc<NativeState>,
    bound: Option<usize>,
}

struct Reader {
    state: Arc<NativeState>,
    target: usize,
}

impl HostContextAdapter for Reader {
    fn capture(&self, include_cursor: bool) -> Task<Result<HostContextCapture, BackendError>> {
        self.state
            .reads
            .lock()
            .unwrap()
            .push((self.target, include_cursor));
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
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            let app = if state.same_app.load(Ordering::Acquire) {
                1
            } else {
                target
            };
            Ok(HostContextCapture {
                front_app: Some(if app == 3 {
                    "Terminal (com.apple.Terminal)".into()
                } else {
                    format!("Fixture {app} (test.fixture.{app})")
                }),
                cursor_context: (include_cursor
                    || state.force_context_on_false.load(Ordering::Acquire))
                .then(|| format!("synthetic-context-{target}")),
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
                state: self.state.clone(),
                target,
            }),
        }
    }
}

impl TextInserter for Inserter {
    fn prepare_recording(&self) -> Option<CapturedTextTarget> {
        if self.state.deferred_start.load(Ordering::Acquire) {
            Some(CapturedTextTarget {
                inserter: Arc::new(self.clone()),
                host_context: Arc::new(NoopHostContextAdapter),
            })
        } else {
            self.capture_target()
        }
    }

    fn capture_target(&self) -> Option<CapturedTextTarget> {
        assert!(
            !self.state.deferred_start.load(Ordering::Acquire),
            "recording startup must not query an input target"
        );
        Some(self.captured())
    }

    fn capture_target_at_stop(&self, _: SessionId) -> StopTargetCapture {
        if self.state.stop_unavailable.load(Ordering::Acquire) {
            StopTargetCapture::Unavailable(BackendError::new(
                BackendErrorCode::Platform,
                "synthetic stop target unavailable",
            ))
        } else {
            StopTargetCapture::Captured(self.captured())
        }
    }

    fn commit_target_capture(&self, _: SessionId) -> Option<CommitTargetCapture> {
        self.state.commit_hooks.fetch_add(1, Ordering::AcqRel);
        // Constructing the hook must not sample the foreground target.
        let inserter = self.clone();
        Some(Box::new(move || {
            inserter
                .state
                .commit_captures
                .fetch_add(1, Ordering::AcqRel);
            if inserter.state.commit_unavailable.load(Ordering::Acquire) {
                return Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "synthetic commit target unavailable",
                ));
            }
            let captured = inserter.captured();
            let gate = inserter.state.capture_gate.lock().unwrap().take();
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release
                    .lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .expect("synthetic synchronous capture was not released");
            }
            Ok(captured)
        }))
    }

    fn begin(
        &self,
        _: SessionId,
        context: Arc<DictationContext>,
    ) -> Task<Result<Arc<dyn TextInsertionSession>, BackendError>> {
        if self.bound.is_none() && self.state.deferred_start.load(Ordering::Acquire) {
            return Box::pin(async {
                Ok(Arc::new(RecordingSession) as Arc<dyn TextInsertionSession>)
            });
        }
        let state = self.state.clone();
        let target = self.bound.expect("the fixture must use a captured target");
        let gate = state
            .begin_gate
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(id, _)| *id == target)
            .map(|(_, gate)| gate.clone());
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            if state.preparation_fails_for.load(Ordering::Acquire) == target {
                return Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "synthetic native preparation failed",
                ));
            }
            if state.current.load(Ordering::Acquire) != target {
                return Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "synthetic target changed after capture",
                ));
            }
            state.begun.lock().unwrap().push((target, context));
            Ok(Arc::new(Session { state, target }) as Arc<dyn TextInsertionSession>)
        })
    }
}

struct RecordingSession;
impl TextInsertionSession for RecordingSession {
    fn supports_streaming(&self) -> bool {
        false
    }
    fn write(&self, _: String) -> Task<Result<InsertWriteResult, BackendError>> {
        panic!("unbound startup cannot write")
    }
    fn copy(&self, _: String) -> Task<Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
    fn finish(&self, _: String) -> Task<Result<InsertOutcome, BackendError>> {
        panic!("startup placeholder must be replaced by a real commit target")
    }
    fn cancel(&self) -> Task<Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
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
        panic!("the product must deliver its final text once")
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
                    "synthetic target changed during commit",
                ));
            }
            state.delivered.lock().unwrap().push(target);
            Ok(InsertOutcome::Inserted)
        })
    }
    fn cancel(&self) -> Task<Result<(), BackendError>> {
        let state = self.state.clone();
        let target = self.target;
        let gate = state
            .cleanup_gate
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(id, _)| *id == target)
            .map(|(_, gate)| gate.clone());
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            if state
                .cleanup_fails_once_for
                .compare_exchange(target, 0, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "synthetic native cleanup failed",
                ));
            }
            Ok(())
        })
    }
}

struct Engine {
    state: Arc<NativeState>,
    delegate: FixtureDictationEngine,
}

impl DictationEngine for Engine {
    fn start(
        &self,
        id: SessionId,
        context: Arc<DictationContext>,
        progress: Arc<dyn EngineProgressSink>,
    ) -> Task<Result<(), BackendError>> {
        self.delegate.start(id, context, progress)
    }
    fn stop_recording(&self, _: SessionId) -> Task<Result<bool, BackendError>> {
        Box::pin(async { Ok(true) })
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
        let state = self.state.clone();
        let result = self.delegate.finish(id, progress);
        Box::pin(async move {
            state.finish_gate.entered.notify_one();
            state.finish_gate.release.notified().await;
            result.await
        })
    }
    fn cancel(&self, id: SessionId) -> Task<Result<(), BackendError>> {
        self.delegate.cancel(id)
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
    let dir = TestDir(std::env::temp_dir().join(format!(
        "speak-more-commit-binding-{}",
        uuid::Uuid::new_v4()
    )));
    let state = Arc::new(NativeState::default());
    state.current.store(1, Ordering::Release);
    let engine =
        FixtureDictationEngine::successful("synthetic recorded speech", "synthetic final result");
    let credentials = Arc::new(InMemoryCredentialStore::default());
    credentials
        .write(
            CredentialKey::new(
                CredentialNamespace::Llm,
                Some("ark".into()),
                LLM_API_KEY_ACCOUNT,
            )
            .unwrap(),
            SecretValue::new("synthetic-key"),
        )
        .await
        .unwrap();
    let mut deps = BackendDependencies::unsupported();
    deps.credential_store = credentials;
    deps.host_actions = Arc::new(RecordingHostActions::default());
    deps.task_spawner = Arc::new(TokioTaskSpawner);
    deps.dictation_engine = Arc::new(Engine {
        state: state.clone(),
        delegate: engine.clone(),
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
    // The macOS product delivers once after processing; the shared upstream
    // default requests streaming and is deliberately outside this contract.
    configure(&backend, |preferences| preferences.streaming_insert = false);
    (backend, state, engine, dir)
}

async fn entered(gate: &Gate) {
    tokio::time::timeout(std::time::Duration::from_secs(3), gate.entered.notified())
        .await
        .expect("synthetic phase gate was not reached");
}

fn stopping(
    backend: &Arc<OpenLessBackend>,
) -> tokio::task::JoinHandle<Result<DictationResult, BackendError>> {
    let backend = backend.clone();
    tokio::spawn(async move { backend.stop_dictation().await })
}

fn configure(backend: &OpenLessBackend, edit: impl FnOnce(&mut UserPreferences)) {
    let mut preferences = backend.get_preferences();
    edit(&mut preferences);
    backend
        .update_settings(
            preferences,
            SettingsUpdateOptions::STRICT,
            &NoopSettingsRuntime,
        )
        .unwrap();
}

async fn next_session(backend: &OpenLessBackend) -> SessionId {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            match backend.start_dictation().await {
                Ok(id) => break id,
                Err(error) if error.code == BackendErrorCode::Busy => {
                    tokio::task::yield_now().await
                }
                Err(error) => panic!("unexpected synthetic startup error: {:?}", error.code),
            }
        }
    })
    .await
    .expect("a cancelled commit left the recorder busy")
}

async fn revoked(backend: &OpenLessBackend, id: SessionId) {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while backend.snapshot().dictation.session_id == Some(id) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("cancellation did not revoke the old session");
}

fn assert_retained_result(backend: &OpenLessBackend) {
    let history = backend.list_history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].raw_transcript, "synthetic recorded speech");
    assert_eq!(history[0].final_text, "synthetic final result");
    assert_eq!(history[0].error_code.as_deref(), Some("insertFailed"));
}

fn assert_cancel_did_not_become_insertion_failure(backend: &OpenLessBackend, id: SessionId) {
    for entry in backend.list_history().unwrap() {
        if entry.id == id.to_string() {
            assert_ne!(
                entry.error_code.as_deref(),
                Some("insertFailed"),
                "an intentional cancellation must not be rewritten as an insertion incident"
            );
        }
    }
}

#[tokio::test]
async fn recording_without_a_start_or_stop_editor_inserts_only_at_the_final_current_focus() {
    let (backend, state, engine, _dir) = fixture().await;
    state.deferred_start.store(true, Ordering::Release);
    state.current.store(0, Ordering::Release);
    state.stop_unavailable.store(true, Ordering::Release);
    let id = backend
        .start_dictation()
        .await
        .expect("Fn must start without an input target");
    assert_eq!(
        backend.snapshot().dictation.phase,
        DictationPhase::Recording
    );
    assert!(
        state.reads.lock().unwrap().is_empty(),
        "startup must not read an editor"
    );
    assert!(engine
        .actions()
        .contains(&openless_core::testing::FixtureEngineAction::Start(id)));
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    let result = stopping
        .await
        .unwrap()
        .expect("current final editor must receive the result");
    assert_eq!(result.inserted, DictationInsertStatus::Inserted);
    assert_eq!(*state.delivered.lock().unwrap(), [2]);
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 1);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn starting_anywhere_does_not_bypass_an_unavailable_final_destination() {
    let (backend, state, _engine, _dir) = fixture().await;
    state.deferred_start.store(true, Ordering::Release);
    state.current.store(0, Ordering::Release);
    state.stop_unavailable.store(true, Ordering::Release);
    state.commit_unavailable.store(true, Ordering::Release);
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    state.finish_gate.release.notify_one();
    stopping
        .await
        .unwrap()
        .expect_err("an invalid final destination must never receive text");
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_retained_result(&backend);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn processing_can_move_from_stop_a_to_b_and_commits_only_into_b() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 0);
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    let result = stopping
        .await
        .unwrap()
        .expect("delivery must bind the current B target");
    assert_eq!(result.inserted, DictationInsertStatus::Inserted);
    assert_eq!(*state.delivered.lock().unwrap(), [2]);
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 1);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn processing_a_to_b_to_c_uses_c_without_sampling_early() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    state.current.store(2, Ordering::Release);
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 0);
    state.current.store(3, Ordering::Release);
    state.finish_gate.release.notify_one();
    stopping
        .await
        .unwrap()
        .expect("only the current C target can receive the result");
    assert_eq!(*state.delivered.lock().unwrap(), [3]);
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 1);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_current_caret_in_the_same_application_is_bound_at_commit() {
    let (backend, state, _engine, _dir) = fixture().await;
    state.same_app.store(true, Ordering::Release);
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    // The fixture identities can denote two carets in the same editor just as
    // they can denote two applications; no old-target equality is required.
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    stopping.await.unwrap().unwrap();
    assert_eq!(*state.delivered.lock().unwrap(), [2]);
    assert_eq!(
        backend.list_history().unwrap()[0].app_bundle_id.as_deref(),
        cfg!(target_os = "macos").then_some("test.fixture.1")
    );
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn unavailable_stop_target_does_not_poison_a_valid_commit_target() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    state.stop_unavailable.store(true, Ordering::Release);
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    stopping
        .await
        .unwrap()
        .expect("an unavailable stop snapshot owns no native cleanup");
    assert_eq!(*state.delivered.lock().unwrap(), [2]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_stop_preparation_without_native_resources_can_be_replaced() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    state.current.store(2, Ordering::Release);
    state.preparation_fails_for.store(2, Ordering::Release);
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    state.current.store(3, Ordering::Release);
    state.finish_gate.release.notify_one();
    stopping
        .await
        .unwrap()
        .expect("a failed begin must not poison the valid current target");
    assert_eq!(*state.delivered.lock().unwrap(), [3]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn unavailable_commit_target_preserves_the_result_without_using_the_old_target() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    state.commit_unavailable.store(true, Ordering::Release);
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    assert!(stopping.await.unwrap().is_err());
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 1);
    assert_retained_result(&backend);
    let history = backend.list_history().unwrap();
    assert_eq!(history[0].app_bundle_id, None);
    assert_eq!(history[0].app_name, None);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn moving_again_after_commit_capture_is_rejected_without_recapturing() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    let begin = Arc::new(Gate::default());
    *state.begin_gate.lock().unwrap() = Some((2, begin.clone()));
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    entered(&begin).await;
    state.current.store(3, Ordering::Release);
    begin.release.notify_one();
    assert!(stopping.await.unwrap().is_err());
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 1);
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_retained_result(&backend);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn commit_capture_waits_for_old_native_cleanup_before_sampling_the_caret() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    let cleanup = Arc::new(Gate::default());
    *state.cleanup_gate.lock().unwrap() = Some((1, cleanup.clone()));
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    entered(&cleanup).await;
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 0);
    state.current.store(3, Ordering::Release);
    cleanup.release.notify_one();
    stopping.await.unwrap().unwrap();
    assert_eq!(*state.delivered.lock().unwrap(), [3]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn real_native_cleanup_failure_is_not_discarded_to_retarget() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    state.cleanup_fails_once_for.store(1, Ordering::Release);
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    assert!(stopping.await.unwrap().is_err());
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 0);
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_retained_result(&backend);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn commit_metadata_changes_history_and_newline_without_changing_the_llm_snapshot() {
    let (backend, state, engine, _dir) = fixture().await;
    configure(&backend, |preferences| {
        preferences.cursor_context_enabled = true;
        preferences.macos_newline_mode = openless_core::shared_types::MacosNewlineMode::Auto;
    });
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    let processing = engine.contexts().last().unwrap().clone();
    assert_eq!(
        processing.polish.front_app.as_deref(),
        Some("Fixture 1 (test.fixture.1)")
    );
    assert_eq!(
        processing.polish.cursor_context.as_deref(),
        Some("synthetic-context-1")
    );
    state.force_context_on_false.store(true, Ordering::Release);
    state.current.store(3, Ordering::Release);
    state.finish_gate.release.notify_one();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        engine.contexts().last().unwrap().as_ref(),
        processing.as_ref()
    );
    let reads = state.reads.lock().unwrap();
    assert!(reads.contains(&(3, false)));
    assert!(!reads.contains(&(3, true)));
    drop(reads);
    let history = backend.list_history().unwrap();
    assert_eq!(
        history[0].app_bundle_id.as_deref(),
        cfg!(target_os = "macos").then_some("com.apple.Terminal")
    );
    let begun = state.begun.lock().unwrap();
    let (target, context) = begun.last().unwrap();
    assert_eq!(*target, 3);
    assert_eq!(context.polish.front_app, processing.polish.front_app);
    assert_eq!(
        context.polish.cursor_context,
        processing.polish.cursor_context
    );
    assert_eq!(
        context.insertion.macos_newline_mode,
        openless_core::shared_types::MacosNewlineMode::LineFeed
    );
    drop(begun);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn duplicate_stop_cannot_construct_or_deliver_a_second_commit() {
    let (backend, state, _engine, _dir) = fixture().await;
    backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    assert_eq!(
        backend.stop_dictation().await.unwrap_err().code,
        BackendErrorCode::Busy
    );
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    stopping.await.unwrap().unwrap();
    assert_eq!(state.commit_hooks.load(Ordering::Acquire), 1);
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 1);
    assert_eq!(*state.delivered.lock().unwrap(), [2]);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancellation_while_processing_prevents_any_commit_capture() {
    let (backend, state, _engine, _dir) = fixture().await;
    let old = backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    backend.cancel_dictation(Some(old)).await.unwrap();
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    assert_eq!(
        stopping.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 0);
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_cancel_did_not_become_insertion_failure(&backend, old);
    let new = next_session(&backend).await;
    backend.cancel_dictation(Some(new)).await.unwrap();
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn dropping_the_processing_waiter_cancels_the_late_target_flow() {
    let (backend, state, _engine, _dir) = fixture().await;
    let old = backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    stopping.abort();
    assert!(stopping.await.unwrap_err().is_cancelled());
    revoked(&backend, old).await;
    state.finish_gate.release.notify_one();
    let new = next_session(&backend).await;
    assert_ne!(old, new);
    assert_eq!(state.commit_captures.load(Ordering::Acquire), 0);
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_cancel_did_not_become_insertion_failure(&backend, old);
    backend.cancel_dictation(Some(new)).await.unwrap();
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn dropping_during_new_preparation_cleans_up_without_a_native_commit() {
    let (backend, state, _engine, _dir) = fixture().await;
    let old = backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    let begin = Arc::new(Gate::default());
    *state.begin_gate.lock().unwrap() = Some((2, begin.clone()));
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    entered(&begin).await;
    stopping.abort();
    assert!(stopping.await.unwrap_err().is_cancelled());
    revoked(&backend, old).await;
    // The old begin already owns its gate; a successor must not inherit it.
    *state.begin_gate.lock().unwrap() = None;
    begin.release.notify_one();
    let new = next_session(&backend).await;
    assert_ne!(old, new);
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_cancel_did_not_become_insertion_failure(&backend, old);
    backend.cancel_dictation(Some(new)).await.unwrap();
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancelled_metadata_reader_cannot_install_itself_into_a_successor() {
    let (backend, state, _engine, _dir) = fixture().await;
    let old = backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    let reader = Arc::new(Gate::default());
    *state.reader_gate.lock().unwrap() = Some((2, reader.clone()));
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    entered(&reader).await;
    backend.cancel_dictation(Some(old)).await.unwrap();
    state.current.store(3, Ordering::Release);
    assert_eq!(
        backend.start_dictation().await.unwrap_err().code,
        BackendErrorCode::Busy,
        "the in-flight reader retains the old voice resource hold until it settles"
    );
    reader.release.notify_one();
    assert_eq!(
        stopping.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    let new = next_session(&backend).await;
    assert_eq!(backend.snapshot().dictation.session_id, Some(new));
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_cancel_did_not_become_insertion_failure(&backend, old);
    backend.cancel_dictation(Some(new)).await.unwrap();
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancellation_while_new_preparation_waits_cannot_paste_or_leave_busy() {
    let (backend, state, _engine, _dir) = fixture().await;
    let old = backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    let begin = Arc::new(Gate::default());
    *state.begin_gate.lock().unwrap() = Some((2, begin.clone()));
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    entered(&begin).await;
    let cancelling = tokio::spawn({
        let backend = backend.clone();
        async move { backend.cancel_dictation(Some(old)).await }
    });
    revoked(&backend, old).await;
    *state.begin_gate.lock().unwrap() = None;
    begin.release.notify_one();
    cancelling.await.unwrap().unwrap();
    assert_eq!(
        stopping.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_cancel_did_not_become_insertion_failure(&backend, old);
    let new = next_session(&backend).await;
    backend.cancel_dictation(Some(new)).await.unwrap();
    backend.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn synchronous_commit_capture_does_not_hold_the_core_state_lock() {
    let (backend, state, _engine, _dir) = fixture().await;
    let old = backend.start_dictation().await.unwrap();
    let stopping = stopping(&backend);
    entered(&state.finish_gate).await;
    let capture = Arc::new(CaptureGate::new());
    *state.capture_gate.lock().unwrap() = Some(capture.clone());
    state.current.store(2, Ordering::Release);
    state.finish_gate.release.notify_one();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        capture.entered.notified(),
    )
    .await
    .unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        backend.cancel_dictation(Some(old)),
    )
    .await
    .expect("native capture must not hold the state lock")
    .unwrap();
    capture.signal.send(()).unwrap();
    assert_eq!(
        stopping.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    assert!(state.delivered.lock().unwrap().is_empty());
    assert_cancel_did_not_become_insertion_failure(&backend, old);
    let new = next_session(&backend).await;
    backend.cancel_dictation(Some(new)).await.unwrap();
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn non_inserting_outputs_do_not_even_construct_a_commit_capture_hook() {
    for options in [
        DictationStartOptions {
            insert_text: false,
            ..Default::default()
        },
        DictationStartOptions {
            output_target: DictationOutputTarget::QuickNote,
            ..Default::default()
        },
    ] {
        let (backend, state, _engine, _dir) = fixture().await;
        backend.start_dictation_with_options(options).await.unwrap();
        let stopping = stopping(&backend);
        entered(&state.finish_gate).await;
        assert_eq!(state.commit_hooks.load(Ordering::Acquire), 0);
        state.current.store(2, Ordering::Release);
        state.finish_gate.release.notify_one();
        let result = stopping.await.unwrap().unwrap();
        assert_eq!(result.inserted, DictationInsertStatus::NotRequested);
        assert_eq!(state.commit_captures.load(Ordering::Acquire), 0);
        assert!(state.delivered.lock().unwrap().is_empty());
        backend.shutdown().await.unwrap();
    }
}
