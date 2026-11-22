use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use crate::ports::{RecordingArchive, TranscriptOutput};

#[tokio::test]
async fn tencent_recording_cancel_during_account_lookup_never_connects_and_next_prepare_is_fresh(
) {
    use crate::credentials::{
        CredentialKey, CredentialNamespace, CredentialStore, TENCENT_CLOUD_SECRET_ID_ACCOUNT,
        TENCENT_CLOUD_SECRET_KEY_ACCOUNT,
    };
    use crate::provider_transport::{
        ProviderCancellation, ProviderTransport, ProviderTransportError,
        ProviderTransportRequest, ProviderTransportResponse,
    };
    struct DelayedCam {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        calls: Arc<AtomicUsize>,
    }
    impl ProviderTransport for DelayedCam {
        fn execute(
            &self,
            _: ProviderTransportRequest,
            _: ProviderCancellation,
        ) -> BoxFuture<'static, Result<ProviderTransportResponse, ProviderTransportError>>
        {
            let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
            let entered = self.entered.clone();
            let release = self.release.clone();
            Box::pin(async move {
                entered.notify_one();
                let body = if first {
                    release.notified().await;
                    br#"{"Response":{"AppId":1234567890}}"#.to_vec()
                } else {
                    br#"{"Response":{"Error":{"Code":"UnauthorizedOperation"}}}"#.to_vec()
                };
                Ok(ProviderTransportResponse { status: 200, body })
            })
        }
    }
    let transport = Arc::new(DelayedCam {
        entered: Arc::default(),
        release: Arc::default(),
        calls: Arc::default(),
    });
    let connections = Arc::new(AtomicUsize::new(0));
    let credentials = Arc::new(crate::InMemoryCredentialStore::default());
    for (account, value) in [
        (TENCENT_CLOUD_SECRET_ID_ACCOUNT, "synthetic-id"),
        (TENCENT_CLOUD_SECRET_KEY_ACCOUNT, "synthetic-key"),
    ] {
        credentials
            .write(
                CredentialKey::new(CredentialNamespace::Asr, Some("channel".into()), account)
                    .unwrap(),
                crate::SecretValue::new(value),
            )
            .await
            .unwrap();
    }
    let engine: Arc<dyn TranscriptionEngine> = Arc::new(
        crate::SharedCloudTranscriptionEngine::new(credentials)
            .with_account_transport(transport.clone())
            .observe_tencent_connections(connections.clone()),
    );
    let mut context = DictationContext::default();
    context.asr = crate::ProviderInvocation::new("channel", "tencent-cloud");
    let make_buffer = || {
        let prepared = Arc::new(CaptureFirstPreparation {
            engine: engine.clone(),
            session_id: SessionId::new(),
            context: Arc::new(context.clone()),
            result: Arc::new(tokio::sync::OnceCell::new()),
            startup_cancelled: Arc::new(AtomicBool::new(false)),
        });
        BufferedTranscriptionSession::new(
            prepared,
            Arc::new(DiscardTextStream),
            Arc::new(NoopRecordingProgress),
        )
    };
    let first = make_buffer();
    let attaching = tokio::spawn(first.attach());
    transport.entered.notified().await;
    // cancel() changes the actual recording buffer state synchronously.
    // A successful CAM reply arrives after that cancellation.
    let cancelling = first.cancel();
    transport.release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(1), cancelling)
        .await
        .unwrap()
        .unwrap();
    assert!(attaching.await.unwrap().is_err());
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "late account discovery must never enter ASR WebSocket dispatch"
    );
    let second = make_buffer();
    let error = match second.attach().await {
        Ok(_) => panic!("synthetic account permission must reject"),
        Err(error) => error,
    };
    assert_eq!(
        error.message,
        crate::tencent_account::PERMISSION,
        "new preparation must not reuse the previous cancelled token"
    );
    assert_eq!(transport.calls.load(Ordering::SeqCst), 2);
    assert_eq!(connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn tencent_retry_reuses_preparation_after_failed_buffer_cleanup() {
    use crate::credentials::{
        CredentialKey, CredentialNamespace, CredentialStore, TENCENT_CLOUD_SECRET_ID_ACCOUNT,
        TENCENT_CLOUD_SECRET_KEY_ACCOUNT,
    };
    use crate::provider_transport::ProviderTransportError;
    let credentials = Arc::new(crate::InMemoryCredentialStore::default());
    for (account, value) in [
        (TENCENT_CLOUD_SECRET_ID_ACCOUNT, "synthetic-id"),
        (TENCENT_CLOUD_SECRET_KEY_ACCOUNT, "synthetic-key"),
    ] {
        credentials
            .write(
                CredentialKey::new(CredentialNamespace::Asr, Some("channel".into()), account)
                    .unwrap(),
                crate::SecretValue::new(value),
            )
            .await
            .unwrap();
    }
    let transport = Arc::new(crate::testing::FakeProviderTransport::default());
    transport.push_error(ProviderTransportError::Connection);
    transport.push_response(200, br#"{"Response":{"AppId":1234567890}}"#.to_vec());
    let connections = Arc::new(AtomicUsize::new(0));
    let engine: Arc<dyn TranscriptionEngine> = Arc::new(
        crate::SharedCloudTranscriptionEngine::new(credentials)
            .with_account_transport(transport.clone())
            .observe_tencent_connections(connections.clone()),
    );
    let mut context = DictationContext::default();
    context.asr = crate::ProviderInvocation::new("channel", "tencent-cloud");
    let prepared = Arc::new(CaptureFirstPreparation {
        engine,
        session_id: SessionId::new(),
        context: Arc::new(context),
        result: Arc::new(tokio::sync::OnceCell::new()),
        startup_cancelled: Arc::new(AtomicBool::new(false)),
    });
    let buffered = BufferedTranscriptionSession::new(
        prepared.clone(),
        Arc::new(DiscardTextStream),
        Arc::new(NoopRecordingProgress),
    );
    let first_error = match buffered.attach().await {
        Ok(_) => panic!("synthetic connection failure must reject"),
        Err(error) => error,
    };
    assert!(first_error.retryable);
    assert_eq!(transport.requests().len(), 1);
    // Automatic retry cleans the failed buffered session, then deliberately
    // reuses the same frozen preparation and credentials for audio replay.
    buffered.cancel().await.unwrap();
    let retry_error = match prepared.start(Arc::new(DiscardTextStream)).await {
        Ok(_) => panic!("test observer must intercept WebSocket dispatch"),
        Err(error) => error,
    };
    assert_eq!(
        transport.requests().len(),
        2,
        "failed-session cleanup must not cancel a later retry from the same preparation"
    );
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert_eq!(
        retry_error.message,
        "synthetic Tencent connection intercepted"
    );
}

#[derive(Default)]
struct RecordingProgress {
    events: Mutex<Vec<EngineProgress>>,
}

impl EngineProgressSink for RecordingProgress {
    fn publish(
        &self,
        _session_id: SessionId,
        progress: EngineProgress,
    ) -> Result<(), BackendError> {
        self.events.lock().unwrap().push(progress);
        Ok(())
    }
}

struct NoopRecordingProgress;

impl RecordingProgressSink for NoopRecordingProgress {
    fn publish_level(&self, _elapsed_ms: u64, _level: f32) -> Result<(), BackendError> {
        Ok(())
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn mac_normal_never_starts_automatic_local_fallback_or_cloud_retry() {
    let (engine, progress, started, calls) = fallback_polish_test_engine(
        vec![
            Err(
                BackendError::new(BackendErrorCode::Provider, "first cloud error")
                    .retryable(true),
            ),
            transcript("must not retry"),
        ],
        vec![transcript("must not send to local provider")],
        Ok(crate::ports::PolishOutput::text("must not polish")),
    );
    let mut context = (*polishing_fallback_context()).clone();
    context.output_target = DictationOutputTarget::ForegroundApp;
    let id = SessionId::new();
    engine
        .start(id, Arc::new(context), progress.clone())
        .await
        .unwrap();
    let failure = engine.finish(id, progress).await.unwrap_err();
    assert_eq!(failure.error.message, "first cloud error");
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD]);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn memory_replay_freezes_after_native_stop_flushes_the_last_pcm_chunk() {
    struct TailRecording(Arc<dyn AudioConsumer>);
    impl ActiveRecording for TailRecording {
        fn stop(self: Box<Self>) -> BoxFuture<'static, Result<(), BackendError>> {
            Box::pin(async move {
                tokio::task::yield_now().await;
                self.0.consume_pcm_chunk(&[2, 0]);
                Ok(())
            })
        }
    }
    struct TailRecorder;
    impl AudioRecorder for TailRecorder {
        fn start(
            &self,
            _id: SessionId,
            _context: Arc<DictationContext>,
            consumer: Arc<dyn AudioConsumer>,
            _progress: Arc<dyn RecordingProgressSink>,
        ) -> BoxFuture<'static, Result<Box<dyn ActiveRecording>, BackendError>> {
            Box::pin(async move {
                consumer.consume_pcm_chunk(&[1, 0]);
                Ok(Box::new(TailRecording(consumer)) as Box<dyn ActiveRecording>)
            })
        }
    }
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let (mut engine, progress, _) = retry_test_engine(Vec::new(), false);
    engine.recorder = Arc::new(TailRecorder);
    engine.transcription = Arc::new(RetryTranscriber {
        outputs: Arc::new(Mutex::new(VecDeque::from([
            Err(BackendError::new(BackendErrorCode::Provider, "temporary").retryable(true)),
            transcript("tail survived"),
        ]))),
        starts: Arc::new(AtomicUsize::new(0)),
        pcm: pcm.clone(),
    });
    let mut context = (*raw_dictation_context()).clone();
    context.recording.transcribe_after_stop = true;
    let id = SessionId::new();
    engine
        .start(id, Arc::new(context), progress.clone())
        .await
        .unwrap();
    let result = engine.finish(id, progress).await.unwrap();
    assert_eq!(result.raw_text, "tail survived");
    assert_eq!(
        *pcm.lock().unwrap(),
        vec![vec![1, 0, 2, 0], vec![1, 0, 2, 0]]
    );
    assert_eq!(result.has_audio_recording, None);
}

#[tokio::test]
async fn memory_replay_pcm_is_bounded_and_overflow_rejects_the_whole_session() {
    let downstream = Arc::new(FixtureTranscriptionSession {
        pcm: Arc::new(Mutex::new(Vec::new())),
        cancels: Arc::new(AtomicUsize::new(0)),
        finish_entered: None,
        finish_release: None,
    });
    let prepared: Arc<dyn PreparedTranscription> =
        Arc::new(ReadyFixturePreparation(downstream));
    let buffered = BufferedTranscriptionSession::new(
        prepared,
        Arc::new(DiscardTextStream),
        Arc::new(LimitRecordingProgress::default()),
    );
    let chunk = vec![1; 64 * 1024];
    for _ in 0..(MAX_BUFFERED_TRANSCRIPTION_PCM_BYTES / chunk.len()) {
        buffered.consume_pcm_chunk(&chunk);
    }
    let remaining = MAX_BUFFERED_TRANSCRIPTION_PCM_BYTES % chunk.len();
    buffered.consume_pcm_chunk(&vec![1; remaining]);
    assert_eq!(buffered.inner.replay.lock().unwrap().pcm.len(), 9_600_000);
    assert!(buffered.inner.replay.lock().unwrap().pcm.capacity() <= 9_600_000);
    buffered.consume_pcm_chunk(&[1, 0]);
    assert!(buffered.finish().await.is_err());
    assert!(buffered.inner.replay.lock().unwrap().pcm.is_empty());
    buffered.cancel().await.unwrap();
    assert!(matches!(
        &*buffered.inner.state.lock().unwrap(),
        BufferedTranscriptionState::Cancelled
    ));
}

#[tokio::test]
async fn memory_replay_keeps_tail_after_asr_attach_and_cancel_clears_pcm() {
    let downstream = Arc::new(FixtureTranscriptionSession {
        pcm: Arc::new(Mutex::new(Vec::new())),
        cancels: Arc::new(AtomicUsize::new(0)),
        finish_entered: None,
        finish_release: None,
    });
    let prepared: Arc<dyn PreparedTranscription> =
        Arc::new(ReadyFixturePreparation(downstream));
    let buffered = BufferedTranscriptionSession::new(
        prepared,
        Arc::new(DiscardTextStream),
        Arc::new(LimitRecordingProgress::default()),
    );
    buffered.consume_pcm_chunk(&[1, 0]);
    buffered.attach().await.unwrap();
    buffered.consume_pcm_chunk(&[2, 0, 3, 0]);
    assert_eq!(
        buffered.take_replay_pcm().unwrap().as_slice(),
        &[1, 0, 2, 0, 3, 0]
    );
    buffered.consume_pcm_chunk(&[4, 0]);
    assert!(buffered.inner.replay.lock().unwrap().pcm.is_empty());
    buffered.cancel().await.unwrap();
    let weak = Arc::downgrade(&buffered.inner);
    drop(buffered);
    assert!(weak.upgrade().is_none());
}

#[tokio::test]
async fn memory_replay_retries_without_any_available_audio_archive() {
    let (engine, progress, starts) = retry_test_engine(
        vec![
            Err(BackendError::new(BackendErrorCode::Provider, "temporary").retryable(true)),
            transcript("memory replay succeeded"),
        ],
        false,
    );
    let id = SessionId::new();
    engine
        .start(id, raw_dictation_context(), progress.clone())
        .await
        .unwrap();
    let result = engine.finish(id, progress).await.unwrap();
    assert_eq!(result.raw_text, "memory replay succeeded");
    assert_eq!(starts.load(Ordering::Acquire), 2);
    assert_ne!(result.has_audio_recording, Some(true));
}

#[tokio::test]
async fn memory_replay_local_fallback_needs_no_disk_archive() {
    let (mut engine, progress, started) = fallback_test_engine(
        vec![Err(BackendError::new(
            BackendErrorCode::Provider,
            "offline",
        ))],
        vec![transcript("local memory result")],
    );
    engine.recorder = Arc::new(ExposedRecorder {
        consumer: Arc::new(Mutex::new(None)),
        stops: Arc::new(AtomicUsize::new(0)),
    });
    let id = SessionId::new();
    engine
        .start(id, fallback_context(), progress.clone())
        .await
        .unwrap();
    let result = engine.finish(id, progress).await.unwrap();
    assert_eq!(result.raw_text, "local memory result");
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD, LOCAL]);
    assert_ne!(result.has_audio_recording, Some(true));
}

#[tokio::test]
async fn early_recording_stop_shares_cleanup_failure_and_preserves_the_archive() {
    struct BlockingStop {
        stops: Arc<AtomicUsize>,
        release: Arc<tokio::sync::Notify>,
        archive: Arc<FixtureArchive>,
    }
    impl ActiveRecording for BlockingStop {
        fn archive(&self) -> Option<Arc<dyn RecordingArchive>> {
            Some(self.archive.clone())
        }
        fn stop(self: Box<Self>) -> BoxFuture<'static, Result<(), BackendError>> {
            self.stops.fetch_add(1, Ordering::AcqRel);
            Box::pin(async move {
                self.release.notified().await;
                Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "fixture stop failure",
                ))
            })
        }
    }
    let stops = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let archive = Arc::new(FixtureArchive {
        available: AtomicBool::new(true),
        discards: Arc::new(AtomicUsize::new(0)),
        pcm: vec![1, 0],
    });
    let mut recording = PipelineRecording::new(Box::new(BlockingStop {
        stops: stops.clone(),
        release: release.clone(),
        archive: archive.clone(),
    }));
    let retained = recording.archive().unwrap();
    let mut early_stop = Box::pin(recording.stop_recording());
    let mut terminal_stop = Box::pin(recording.stop());
    assert!(futures_util::poll!(early_stop.as_mut()).is_pending());
    assert!(futures_util::poll!(terminal_stop.as_mut()).is_pending());
    assert_eq!(stops.load(Ordering::Acquire), 1);
    release.notify_one();
    let (early, terminal) = tokio::join!(early_stop, terminal_stop);
    assert_eq!(early.unwrap_err().message, "fixture stop failure");
    assert_eq!(terminal.unwrap_err().message, "fixture stop failure");
    assert!(retained.is_available());
    assert_eq!(retained.read_pcm().await.unwrap(), vec![1, 0]);
    assert_eq!(archive.discards.load(Ordering::Acquire), 0);
}

#[derive(Default)]
struct LimitRecordingProgress {
    limits: AtomicUsize,
}

impl RecordingProgressSink for LimitRecordingProgress {
    fn publish_level(&self, _elapsed_ms: u64, _level: f32) -> Result<(), BackendError> {
        Ok(())
    }

    fn publish(&self, event: crate::ports::RecordingEvent) -> Result<(), BackendError> {
        if matches!(event, crate::ports::RecordingEvent::LimitReached) {
            self.limits.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }
}

#[test]
fn recording_progress_forwarder_does_not_keep_pipeline_session_alive() {
    let session = Arc::new(PipelineSession::new(raw_dictation_context()));
    let weak = Arc::downgrade(&session);
    let _forwarder = RecordingProgressForwarder {
        session: Arc::downgrade(&session),
        session_id: SessionId::new(),
        progress: Arc::new(RecordingProgress::default()),
    };

    drop(session);
    assert!(weak.upgrade().is_none());
}

struct FixtureRecording {
    stops: Arc<AtomicUsize>,
    archive: Arc<FixtureArchive>,
}

struct FixtureArchive {
    available: AtomicBool,
    discards: Arc<AtomicUsize>,
    pcm: Vec<u8>,
}

impl RecordingArchive for FixtureArchive {
    fn is_available(&self) -> bool {
        self.available.load(Ordering::Acquire)
    }

    fn discard(&self) -> BoxFuture<'static, Result<(), BackendError>> {
        self.discards.fetch_add(1, Ordering::AcqRel);
        self.available.store(false, Ordering::Release);
        Box::pin(async { Ok(()) })
    }

    fn read_pcm(&self) -> BoxFuture<'static, Result<Vec<u8>, BackendError>> {
        let pcm = self.pcm.clone();
        Box::pin(async move { Ok(pcm) })
    }
}

impl ActiveRecording for FixtureRecording {
    fn archive(&self) -> Option<Arc<dyn RecordingArchive>> {
        Some(self.archive.clone())
    }

    fn stop(self: Box<Self>) -> BoxFuture<'static, Result<(), BackendError>> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

struct FixtureRecorder {
    stops: Arc<AtomicUsize>,
    archive: Arc<FixtureArchive>,
    fail: bool,
}

impl AudioRecorder for FixtureRecorder {
    fn start(
        &self,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
        consumer: Arc<dyn AudioConsumer>,
        progress: Arc<dyn RecordingProgressSink>,
    ) -> BoxFuture<'static, Result<Box<dyn ActiveRecording>, BackendError>> {
        let stops = Arc::clone(&self.stops);
        let archive = Arc::clone(&self.archive);
        let fail = self.fail;
        Box::pin(async move {
            if fail {
                return Err(BackendError::new(
                    BackendErrorCode::Platform,
                    "fixture recorder failed",
                ));
            }
            consumer.consume_pcm_chunk(&[1, 0, 2, 0]);
            progress.publish_level(25, 1.5)?;
            Ok(Box::new(FixtureRecording { stops, archive }) as Box<dyn ActiveRecording>)
        })
    }
}

struct ExposedRecorder {
    consumer: Arc<Mutex<Option<Arc<dyn AudioConsumer>>>>,
    stops: Arc<AtomicUsize>,
}

impl AudioRecorder for ExposedRecorder {
    fn start(
        &self,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
        consumer: Arc<dyn AudioConsumer>,
        _progress: Arc<dyn RecordingProgressSink>,
    ) -> BoxFuture<'static, Result<Box<dyn ActiveRecording>, BackendError>> {
        consumer.consume_pcm_chunk(&[1, 0]);
        *self.consumer.lock().unwrap() = Some(consumer);
        let stops = Arc::clone(&self.stops);
        Box::pin(async move {
            Ok(Box::new(FixtureRecording {
                stops,
                archive: Arc::new(FixtureArchive {
                    available: AtomicBool::new(false),
                    discards: Arc::new(AtomicUsize::new(0)),
                    pcm: Vec::new(),
                }),
            }) as Box<dyn ActiveRecording>)
        })
    }
}

struct FixtureTranscriptionSession {
    pcm: Arc<Mutex<Vec<u8>>>,
    cancels: Arc<AtomicUsize>,
    finish_entered: Option<Arc<tokio::sync::Notify>>,
    finish_release: Option<Arc<tokio::sync::Notify>>,
}

impl AudioConsumer for FixtureTranscriptionSession {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        self.pcm.lock().unwrap().extend_from_slice(pcm);
    }
}

impl TranscriptionSession for FixtureTranscriptionSession {
    fn finish(&self) -> BoxFuture<'static, Result<TranscriptOutput, BackendError>> {
        let entered = self.finish_entered.clone();
        let release = self.finish_release.clone();
        Box::pin(async move {
            if let Some(entered) = entered {
                entered.notify_one();
            }
            if let Some(release) = release {
                release.notified().await;
            }
            Ok(TranscriptOutput {
                text: "raw text".to_string(),
                duration_ms: 25,
            })
        })
    }

    fn cancel(&self) -> BoxFuture<'static, Result<(), BackendError>> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

struct FixtureTranscriber {
    session: Arc<FixtureTranscriptionSession>,
    starts: Arc<AtomicUsize>,
}

impl TranscriptionEngine for FixtureTranscriber {
    fn start(
        &self,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
        partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        self.starts.fetch_add(1, Ordering::AcqRel);
        let session = Arc::clone(&self.session);
        Box::pin(async move {
            partials.publish(TextStreamChunk {
                text: "raw".to_string(),
                offset: 0,
            })?;
            Ok(session as Arc<dyn TranscriptionSession>)
        })
    }
}

struct DelayedTranscriber {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    session: Arc<FixtureTranscriptionSession>,
}

impl TranscriptionEngine for DelayedTranscriber {
    fn start(
        &self,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        let session = Arc::clone(&self.session);
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            Ok(session as Arc<dyn TranscriptionSession>)
        })
    }
}

struct FailingTranscriber;

impl TranscriptionEngine for FailingTranscriber {
    fn start(
        &self,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        Box::pin(async {
            Err(BackendError::new(
                BackendErrorCode::Provider,
                "fixture ASR start failed",
            ))
        })
    }
}

struct FailingPreparationTranscriber;

impl TranscriptionEngine for FailingPreparationTranscriber {
    fn prepare(
        self: Arc<Self>,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
    ) -> BoxFuture<'static, Result<Arc<dyn crate::ports::PreparedTranscription>, BackendError>>
    {
        Box::pin(async {
            Err(BackendError::new(
                BackendErrorCode::Provider,
                "fixture ASR preparation failed",
            ))
        })
    }

    fn start(
        &self,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        Box::pin(async { unreachable!("preparation failure must precede provider start") })
    }
}

struct RetryTranscriber {
    outputs: Arc<Mutex<VecDeque<Result<TranscriptOutput, BackendError>>>>,
    starts: Arc<AtomicUsize>,
    pcm: Arc<Mutex<Vec<Vec<u8>>>>,
}

struct RetryTranscriptionSession {
    output: Result<TranscriptOutput, BackendError>,
    pcm: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl AudioConsumer for RetryTranscriptionSession {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        self.pcm.lock().unwrap().push(pcm.to_vec());
    }
}

impl TranscriptionSession for RetryTranscriptionSession {
    fn finish(&self) -> BoxFuture<'static, Result<TranscriptOutput, BackendError>> {
        let output = self.output.clone();
        Box::pin(async move { output })
    }

    fn cancel(&self) -> BoxFuture<'static, Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
}

impl TranscriptionEngine for RetryTranscriber {
    fn start(
        &self,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        self.starts.fetch_add(1, Ordering::AcqRel);
        let output = self
            .outputs
            .lock()
            .unwrap()
            .pop_front()
            .expect("retry fixture output");
        let pcm = Arc::clone(&self.pcm);
        Box::pin(async move {
            Ok(Arc::new(RetryTranscriptionSession { output, pcm })
                as Arc<dyn TranscriptionSession>)
        })
    }
}

struct FixturePolisher {
    result: Result<crate::ports::PolishOutput, BackendError>,
    calls: Arc<AtomicUsize>,
    cancels: Arc<AtomicUsize>,
    contexts: Arc<Mutex<Vec<Arc<DictationContext>>>>,
}

impl TextPolisher for FixturePolisher {
    fn polish(
        &self,
        _session_id: SessionId,
        context: Arc<DictationContext>,
        _raw_text: String,
        partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<crate::ports::PolishOutput, BackendError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.contexts.lock().unwrap().push(context);
        let result = self.result.clone();
        Box::pin(async move {
            partials.publish(TextStreamChunk {
                text: "polished".to_string(),
                offset: 0,
            })?;
            result
        })
    }

    fn cancel(&self, _session_id: SessionId) -> BoxFuture<'static, Result<(), BackendError>> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

fn noop_polisher() -> Arc<dyn TextPolisher> {
    Arc::new(FixturePolisher {
        result: Ok(crate::ports::PolishOutput::text("unused")),
        calls: Arc::new(AtomicUsize::new(0)),
        cancels: Arc::new(AtomicUsize::new(0)),
        contexts: Arc::new(Mutex::new(Vec::new())),
    })
}

struct FixtureParts {
    engine: PipelineDictationEngine,
    progress: Arc<RecordingProgress>,
    pcm: Arc<Mutex<Vec<u8>>>,
    recorder_stops: Arc<AtomicUsize>,
    archive_discards: Arc<AtomicUsize>,
    transcription_cancels: Arc<AtomicUsize>,
    transcription_starts: Arc<AtomicUsize>,
    polish_calls: Arc<AtomicUsize>,
    polish_contexts: Arc<Mutex<Vec<Arc<DictationContext>>>>,
}

fn fixture_engine(
    recorder_fails: bool,
    polish_result: Result<crate::ports::PolishOutput, BackendError>,
    finish_entered: Option<Arc<tokio::sync::Notify>>,
    finish_release: Option<Arc<tokio::sync::Notify>>,
) -> FixtureParts {
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let recorder_stops = Arc::new(AtomicUsize::new(0));
    let archive_discards = Arc::new(AtomicUsize::new(0));
    let archive = Arc::new(FixtureArchive {
        available: AtomicBool::new(true),
        discards: Arc::clone(&archive_discards),
        pcm: vec![1, 0, 2, 0],
    });
    let transcription_cancels = Arc::new(AtomicUsize::new(0));
    let transcription_starts = Arc::new(AtomicUsize::new(0));
    let polish_calls = Arc::new(AtomicUsize::new(0));
    let polish_contexts = Arc::new(Mutex::new(Vec::new()));
    let transcriber = Arc::new(FixtureTranscriber {
        session: Arc::new(FixtureTranscriptionSession {
            pcm: Arc::clone(&pcm),
            cancels: Arc::clone(&transcription_cancels),
            finish_entered,
            finish_release,
        }),
        starts: Arc::clone(&transcription_starts),
    });
    let engine = PipelineDictationEngine::new(
        Arc::new(FixtureRecorder {
            stops: Arc::clone(&recorder_stops),
            archive,
            fail: recorder_fails,
        }),
        transcriber,
        Arc::new(FixturePolisher {
            result: polish_result,
            calls: Arc::clone(&polish_calls),
            cancels: Arc::new(AtomicUsize::new(0)),
            contexts: Arc::clone(&polish_contexts),
        }),
    );
    FixtureParts {
        engine,
        progress: Arc::new(RecordingProgress::default()),
        pcm,
        recorder_stops,
        archive_discards,
        transcription_cancels,
        transcription_starts,
        polish_calls,
        polish_contexts,
    }
}

struct GatedPolisher {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    calls: Arc<AtomicUsize>,
}

impl TextPolisher for GatedPolisher {
    fn polish(
        &self,
        _session_id: SessionId,
        _context: Arc<DictationContext>,
        _raw_text: String,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<crate::ports::PolishOutput, BackendError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            entered.notify_one();
            release.notified().await;
            Ok(crate::ports::PolishOutput::text("polished final"))
        })
    }

    fn cancel(&self, _session_id: SessionId) -> BoxFuture<'static, Result<(), BackendError>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn pipeline_finish_waits_for_polish_and_returns_distinct_final_text() {
    let polish_entered = Arc::new(tokio::sync::Notify::new());
    let polish_release = Arc::new(tokio::sync::Notify::new());
    let polish_calls = Arc::new(AtomicUsize::new(0));
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let recorder_stops = Arc::new(AtomicUsize::new(0));
    let archive_discards = Arc::new(AtomicUsize::new(0));
    let transcriber = Arc::new(FixtureTranscriber {
        session: Arc::new(FixtureTranscriptionSession {
            pcm,
            cancels: Arc::new(AtomicUsize::new(0)),
            finish_entered: None,
            finish_release: None,
        }),
        starts: Arc::new(AtomicUsize::new(0)),
    });
    let engine = Arc::new(PipelineDictationEngine::new(
        Arc::new(FixtureRecorder {
            stops: recorder_stops,
            archive: Arc::new(FixtureArchive {
                available: AtomicBool::new(true),
                discards: archive_discards,
                pcm: vec![1, 0, 2, 0],
            }),
            fail: false,
        }),
        transcriber,
        Arc::new(GatedPolisher {
            entered: Arc::clone(&polish_entered),
            release: Arc::clone(&polish_release),
            calls: Arc::clone(&polish_calls),
        }),
    ));
    let progress = Arc::new(RecordingProgress::default());
    let session_id = SessionId::new();
    let mut context = (*raw_dictation_context()).clone();
    context.polish.mode = crate::types::PolishMode::Formal;
    context.polish.style_system_prompt =
        crate::style_packs::default_style_system_prompt_for_mode(
            crate::types::PolishMode::Formal,
        );
    engine
        .start(session_id, Arc::new(context), progress.clone())
        .await
        .unwrap();

    let (result_tx, mut result_rx) = tokio::sync::oneshot::channel();
    let finishing = Arc::clone(&engine);
    tokio::spawn(async move {
        let _ = result_tx.send(finishing.finish(session_id, progress).await);
    });
    polish_entered.notified().await;
    assert_eq!(polish_calls.load(Ordering::Acquire), 1);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), &mut result_rx)
            .await
            .is_err()
    );

    polish_release.notify_one();
    let result = result_rx.await.expect("finish task must return").unwrap();
    assert_eq!(result.raw_text, "raw text");
    assert_eq!(result.polished_text, "polished final");
}

#[tokio::test]
async fn asr_diagnostics_distinguish_correction_introduced_repetition() {
    crate::testing::logging::start();
    let corrected =
        "Please submit the final report today. Please submit the final report today.";
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text(corrected)),
        None,
        None,
    );
    let mut context = DictationContext::default();
    context.correction_rules.push(crate::types::CorrectionRule {
        id: "diagnostic-fixture".into(),
        pattern: "raw text".into(),
        replacement: corrected.into(),
        enabled: true,
        created_at: String::new(),
        source: Default::default(),
    });
    let session_id = SessionId::new();
    fixture
        .engine
        .start(session_id, Arc::new(context), fixture.progress.clone())
        .await
        .unwrap();
    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();
    assert_eq!(result.asr_transcript.as_deref(), Some("raw text"));
    assert_eq!(result.raw_text, corrected);
    let logs = crate::testing::logging::matching(&format!(
        "[asr-diagnostics] session_id={session_id} "
    ));
    assert_eq!(logs.len(), 1);
    assert!(logs[0].contains(&format!(
        "asr_chars=8 asr_hash={} asr_near_duplicates=0",
        crate::output_cleaning::privacy_text_hash("raw text")
    )));
    assert!(logs[0].contains(&format!(
        "corrected_chars={} corrected_hash={} corrected_near_duplicates=1",
        corrected.chars().count(),
        crate::output_cleaning::privacy_text_hash(corrected)
    )));
    assert!(!logs[0].contains("raw text"));
    assert!(!logs[0].contains("Please submit"));
}

#[tokio::test]
async fn provider_only_capture_uses_host_spawner_and_stable_mode_defers_start() {
    #[derive(Default)]
    struct QueuedSpawner(Mutex<Vec<BoxFuture<'static, ()>>>);
    impl crate::TaskSpawner for QueuedSpawner {
        fn spawn(&self, task: BoxFuture<'static, ()>) {
            self.0.lock().unwrap().push(task);
        }
    }
    for stable in [false, true] {
        let fixture = fixture_engine(
            false,
            Ok(crate::ports::PolishOutput::text("unused")),
            None,
            None,
        );
        let spawner = Arc::new(QueuedSpawner::default());
        let mut context = DictationContext::default();
        context.recording.transcribe_after_stop = stable;
        let session = Arc::new(fixture.engine)
            .start_transcription_with_progress(
                spawner.clone(),
                SessionId::new(),
                Arc::new(context),
                Arc::new(DiscardTextStream),
                Arc::new(NoopRecordingProgress),
            )
            .await
            .unwrap();
        session.consume_pcm_chunk(&[1, 0, 2, 0]);
        assert_eq!(fixture.transcription_starts.load(Ordering::SeqCst), 0);
        assert!(fixture.pcm.lock().unwrap().is_empty());
        let tasks = std::mem::take(&mut *spawner.0.lock().unwrap());
        assert_eq!(tasks.len(), usize::from(!stable));
        for task in tasks {
            task.await;
        }
        if !stable {
            assert_eq!(fixture.transcription_starts.load(Ordering::SeqCst), 1);
            assert_eq!(*fixture.pcm.lock().unwrap(), vec![1, 0, 2, 0]);
        }
        assert_eq!(session.finish().await.unwrap().text, "raw text");
        assert_eq!(fixture.transcription_starts.load(Ordering::SeqCst), 1);
        assert_eq!(*fixture.pcm.lock().unwrap(), vec![1, 0, 2, 0]);
    }
}

#[tokio::test]
async fn recovery_tests_failed_foreground_keeps_memory_pcm_without_audio_archive() {
    let engine = PipelineDictationEngine::new(
        Arc::new(crate::testing::FixtureAudioRecorder::new(vec![vec![1, 0, 2, 0]], vec![])),
        Arc::new(crate::testing::FixtureTranscriptionEngine::failing(BackendError::new(BackendErrorCode::Provider, "synthetic ASR failure"))),
        Arc::new(crate::testing::FixtureTextPolisher::successful("unused")),
    );
    let progress = Arc::new(RecordingProgress::default());
    let mut context = DictationContext::default();
    context.recording.archive_enabled = false;
    context.recording.archive_successful_recording = false;
    let id = SessionId::new();
    engine.start(id, Arc::new(context), progress.clone()).await.unwrap();
    let failure = engine.finish(id, progress.clone()).await.unwrap_err();
    assert_ne!(failure.has_audio_recording, Some(true));
    assert!(progress.events.lock().unwrap().iter().any(|event| matches!(event,
        EngineProgress::RecoveryAudio(pcm) if pcm.bytes() == vec![1, 0, 2, 0])));
}

#[tokio::test]
async fn pipeline_streams_pcm_progress_and_terminal_deltas() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("polished text")),
        None,
        None,
    );
    let session_id = SessionId::new();
    fixture
        .engine
        .start(
            session_id,
            Arc::new(DictationContext::default()),
            fixture.progress.clone(),
        )
        .await
        .unwrap();
    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();

    assert_eq!(&*fixture.pcm.lock().unwrap(), &[1, 0, 2, 0]);
    assert_eq!(fixture.recorder_stops.load(Ordering::SeqCst), 1);
    assert_eq!(result.raw_text, "raw text");
    assert_eq!(result.polished_text, "polished text");
    let events = fixture.progress.events.lock().unwrap();
    assert!(events.contains(&EngineProgress::RecordingLevel {
        elapsed_ms: 25,
        level: 1.0,
    }));
    assert!(
        events.contains(&EngineProgress::TranscriptDelta(TranscriptDelta {
            text: "raw text".to_string(),
            offset: 0,
            is_final: true,
        }))
    );
    assert!(events.contains(&EngineProgress::PolishDelta(PolishDelta {
        text: "polished text".to_string(),
        offset: 0,
        is_final: true,
    })));
}

#[tokio::test]
async fn stable_pipeline_starts_asr_only_after_stop_and_emits_only_final_transcript() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("unused")),
        None,
        None,
    );
    let session_id = SessionId::new();
    let mut context = (*raw_dictation_context()).clone();
    context.recording.transcribe_after_stop = true;

    fixture
        .engine
        .start(session_id, Arc::new(context), fixture.progress.clone())
        .await
        .unwrap();

    assert_eq!(fixture.transcription_starts.load(Ordering::Acquire), 0);
    assert!(fixture.pcm.lock().unwrap().is_empty());

    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();

    assert_eq!(result.raw_text, "raw text");
    assert_eq!(fixture.transcription_starts.load(Ordering::Acquire), 1);
    assert_eq!(&*fixture.pcm.lock().unwrap(), &[1, 0, 2, 0]);
    let transcript_events: Vec<_> = fixture
        .progress
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            EngineProgress::TranscriptDelta(delta) => Some(delta.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        transcript_events,
        vec![TranscriptDelta {
            text: "raw text".into(),
            offset: 0,
            is_final: true,
        }]
    );
}

#[tokio::test]
async fn stable_pipeline_cancel_discards_pcm_without_starting_asr() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("unused")),
        None,
        None,
    );
    let session_id = SessionId::new();
    let mut context = DictationContext::default();
    context.recording.transcribe_after_stop = true;
    fixture
        .engine
        .start(session_id, Arc::new(context), fixture.progress.clone())
        .await
        .unwrap();

    fixture.engine.cancel(session_id).await.unwrap();

    assert_eq!(fixture.transcription_starts.load(Ordering::Acquire), 0);
    assert_eq!(fixture.transcription_cancels.load(Ordering::Acquire), 0);
    assert_eq!(fixture.recorder_stops.load(Ordering::Acquire), 1);
}

#[tokio::test]
async fn stable_voice_capture_defers_asr_until_the_shared_finish_handle() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("unused")),
        None,
        None,
    );
    let mut context = DictationContext::default();
    context.recording.transcribe_after_stop = true;
    let capture = fixture
        .engine
        .start_voice_capture(
            SessionId::new(),
            Arc::new(context),
            Arc::new(DiscardTextStream),
            Arc::new(NoopRecordingProgress),
            crate::CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(fixture.transcription_starts.load(Ordering::Acquire), 0);
    capture.recording.stop().await.unwrap();
    let output = capture.transcription.finish().await.unwrap();

    assert_eq!(output.text, "raw text");
    assert_eq!(fixture.transcription_starts.load(Ordering::Acquire), 1);
    assert_eq!(&*fixture.pcm.lock().unwrap(), &[1, 0, 2, 0]);
}

#[tokio::test]
async fn empty_or_zero_pcm_never_finalizes_asr_and_can_still_be_cancelled() {
    for (chunk, attached) in [
        (Vec::new(), false),
        (vec![0; 640], false),
        (Vec::new(), true),
        (vec![0; 640], true),
    ] {
        let pcm = Arc::new(Mutex::new(Vec::new()));
        let starts = Arc::new(AtomicUsize::new(0));
        let cancels = Arc::new(AtomicUsize::new(0));
        let transcriber = Arc::new(FixtureTranscriber {
            session: Arc::new(FixtureTranscriptionSession {
                pcm: pcm.clone(),
                cancels: cancels.clone(),
                finish_entered: None,
                finish_release: None,
            }),
            starts: starts.clone(),
        });
        let prepared = transcriber
            .prepare(SessionId::new(), raw_dictation_context())
            .await
            .unwrap();
        let buffered = BufferedTranscriptionSession::new(
            prepared,
            Arc::new(DiscardTextStream),
            Arc::new(LimitRecordingProgress::default()),
        );
        if attached {
            buffered.attach().await.unwrap();
        }
        buffered.consume_pcm_chunk(&chunk);
        let error = buffered.finish().await.unwrap_err();
        assert_eq!(error.code, BackendErrorCode::InvalidArgument);
        assert_eq!(starts.load(Ordering::Acquire), usize::from(attached));
        buffered.cancel().await.unwrap();
        assert_eq!(cancels.load(Ordering::Acquire), usize::from(attached));
        assert_eq!(
            buffered.finish().await.unwrap_err().code,
            BackendErrorCode::Cancelled
        );
    }
}

#[tokio::test]
async fn quiet_nonzero_pcm_is_not_rejected_as_silence() {
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let starts = Arc::new(AtomicUsize::new(0));
    let transcriber = Arc::new(FixtureTranscriber {
        session: Arc::new(FixtureTranscriptionSession {
            pcm: pcm.clone(),
            cancels: Arc::new(AtomicUsize::new(0)),
            finish_entered: None,
            finish_release: None,
        }),
        starts: starts.clone(),
    });
    let prepared = transcriber
        .prepare(SessionId::new(), raw_dictation_context())
        .await
        .unwrap();
    let buffered = BufferedTranscriptionSession::new(
        prepared,
        Arc::new(DiscardTextStream),
        Arc::new(LimitRecordingProgress::default()),
    );
    buffered.consume_pcm_chunk(&[1, 0]);
    assert_eq!(buffered.finish().await.unwrap().text, "raw text");
    assert_eq!(starts.load(Ordering::Acquire), 1);
}

#[tokio::test]
async fn buffered_pcm_limit_requests_one_stop_and_preserves_the_tail() {
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let starts = Arc::new(AtomicUsize::new(0));
    let progress = Arc::new(LimitRecordingProgress::default());
    let transcriber = Arc::new(FixtureTranscriber {
        session: Arc::new(FixtureTranscriptionSession {
            pcm: Arc::clone(&pcm),
            cancels: Arc::new(AtomicUsize::new(0)),
            finish_entered: None,
            finish_release: None,
        }),
        starts: Arc::clone(&starts),
    });
    let prepared = transcriber
        .prepare(SessionId::new(), raw_dictation_context())
        .await
        .unwrap();
    let buffered = BufferedTranscriptionSession::new_with_limit(
        prepared,
        Arc::new(DiscardTextStream),
        progress.clone(),
        4,
    );

    buffered.consume_pcm_chunk(&[1, 0]);
    buffered.consume_pcm_chunk(&[2, 0, 3, 0]);
    buffered.consume_pcm_chunk(&[4, 0]);

    assert_eq!(progress.limits.load(Ordering::SeqCst), 1);
    buffered.attach().await.unwrap().finish().await.unwrap();
    assert_eq!(&*pcm.lock().unwrap(), &[1, 0, 2, 0, 3, 0, 4, 0]);
    assert_eq!(starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn pipeline_uses_the_updated_context_when_finalizing() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("translated text")),
        None,
        None,
    );
    let session_id = SessionId::new();
    let initial = Arc::new(DictationContext::default());
    fixture
        .engine
        .start(session_id, initial.clone(), fixture.progress.clone())
        .await
        .unwrap();
    let mut updated = (*initial).clone();
    updated.polish.translation_active = true;
    let updated = Arc::new(updated);

    fixture
        .engine
        .update_context(session_id, updated.clone())
        .await
        .unwrap();
    fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();

    let contexts = fixture.polish_contexts.lock().unwrap();
    assert_eq!(contexts.as_slice(), &[updated]);
}

#[tokio::test]
async fn pipeline_rejects_context_updates_after_finalization_starts() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("polished text")),
        Some(Arc::clone(&entered)),
        Some(Arc::clone(&release)),
    );
    let session_id = SessionId::new();
    fixture
        .engine
        .start(
            session_id,
            Arc::new(DictationContext::default()),
            fixture.progress.clone(),
        )
        .await
        .unwrap();
    let finish = fixture.engine.finish(session_id, fixture.progress.clone());
    let finish_task = tokio::spawn(finish);
    entered.notified().await;

    let error = fixture
        .engine
        .update_context(session_id, Arc::new(DictationContext::default()))
        .await
        .expect_err("context must be frozen after finish starts");
    assert_eq!(error.code, BackendErrorCode::InvalidState);

    release.notify_one();
    finish_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn successful_transcription_discards_archive_when_debug_recording_is_disabled() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("polished text")),
        None,
        None,
    );
    let session_id = SessionId::new();
    fixture
        .engine
        .start(
            session_id,
            Arc::new(DictationContext::default()),
            fixture.progress.clone(),
        )
        .await
        .unwrap();

    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();

    assert_eq!(fixture.archive_discards.load(Ordering::Acquire), 1);
    assert_eq!(result.has_audio_recording, Some(false));
}

#[tokio::test]
async fn successful_transcription_preserves_archive_when_debug_recording_is_enabled() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("polished text")),
        None,
        None,
    );
    let session_id = SessionId::new();
    let mut context = DictationContext::default();
    context.recording.archive_successful_recording = true;
    fixture
        .engine
        .start(session_id, Arc::new(context), fixture.progress.clone())
        .await
        .unwrap();

    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();

    assert_eq!(fixture.archive_discards.load(Ordering::Acquire), 0);
    assert_eq!(result.has_audio_recording, Some(true));
}

#[tokio::test]
async fn recorder_start_failure_never_starts_transcription() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("unused")),
        None,
        None,
    );
    let failing = fixture_engine(
        true,
        Ok(crate::ports::PolishOutput::text("unused")),
        None,
        None,
    );
    let session_id = SessionId::new();
    let error = failing
        .engine
        .start(
            session_id,
            Arc::new(DictationContext::default()),
            failing.progress.clone(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, BackendErrorCode::Platform);
    assert_eq!(failing.transcription_starts.load(Ordering::SeqCst), 0);
    assert_eq!(failing.transcription_cancels.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.transcription_cancels.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn realtime_pipeline_preserves_pcm_before_during_and_after_asr_start() {
    let consumer = Arc::new(Mutex::new(None));
    let stops = Arc::new(AtomicUsize::new(0));
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let engine = Arc::new(PipelineDictationEngine::new(
        Arc::new(ExposedRecorder {
            consumer: Arc::clone(&consumer),
            stops: Arc::clone(&stops),
        }),
        Arc::new(DelayedTranscriber {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            session: Arc::new(FixtureTranscriptionSession {
                pcm: Arc::clone(&pcm),
                cancels: Arc::new(AtomicUsize::new(0)),
                finish_entered: None,
                finish_release: None,
            }),
        }),
        noop_polisher(),
    ));
    let progress = Arc::new(RecordingProgress::default());
    let session_id = SessionId::new();
    let starting = tokio::spawn({
        let engine = Arc::clone(&engine);
        let progress = Arc::clone(&progress);
        async move {
            engine
                .start(session_id, raw_dictation_context(), progress)
                .await
        }
    });
    entered.notified().await;

    assert!(pcm.lock().unwrap().is_empty());
    consumer
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .consume_pcm_chunk(&[2, 0]);
    release.notify_one();
    starting.await.unwrap().unwrap();
    consumer
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .consume_pcm_chunk(&[3, 0]);

    engine.finish(session_id, progress).await.unwrap();

    assert_eq!(&*pcm.lock().unwrap(), &[1, 0, 2, 0, 3, 0]);
    assert_eq!(stops.load(Ordering::Acquire), 1);
}

#[tokio::test]
async fn realtime_asr_start_failure_stops_recorder_and_removes_session() {
    let stops = Arc::new(AtomicUsize::new(0));
    let engine = PipelineDictationEngine::new(
        Arc::new(ExposedRecorder {
            consumer: Arc::new(Mutex::new(None)),
            stops: Arc::clone(&stops),
        }),
        Arc::new(FailingTranscriber),
        noop_polisher(),
    );
    let error = engine
        .start(
            SessionId::new(),
            raw_dictation_context(),
            Arc::new(RecordingProgress::default()),
        )
        .await
        .unwrap_err();

    assert_eq!(error.code, BackendErrorCode::Provider);
    assert_eq!(stops.load(Ordering::Acquire), 1);
    assert!(engine.sessions.lock().unwrap().is_empty());
}

#[tokio::test]
async fn provider_preparation_failure_stops_capture_and_removes_the_session() {
    let stops = Arc::new(AtomicUsize::new(0));
    let engine = PipelineDictationEngine::new(
        Arc::new(ExposedRecorder {
            consumer: Arc::new(Mutex::new(None)),
            stops: Arc::clone(&stops),
        }),
        Arc::new(FailingPreparationTranscriber),
        noop_polisher(),
    );
    let error = engine
        .start(
            SessionId::new(),
            raw_dictation_context(),
            Arc::new(RecordingProgress::default()),
        )
        .await
        .unwrap_err();

    assert_eq!(error.code, BackendErrorCode::Provider);
    assert_eq!(stops.load(Ordering::Acquire), 1);
    assert!(engine.sessions.lock().unwrap().is_empty());
}

struct ReadyFixturePreparation(Arc<FixtureTranscriptionSession>);

impl PreparedTranscription for ReadyFixturePreparation {
    fn start(
        &self,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        let session = self.0.clone();
        Box::pin(async move { Ok(session as Arc<dyn TranscriptionSession>) })
    }
}

struct BlockedPreparationTranscriber {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    calls: Arc<AtomicUsize>,
    session: Arc<FixtureTranscriptionSession>,
}

impl TranscriptionEngine for BlockedPreparationTranscriber {
    fn prepare(
        self: Arc<Self>,
        _id: SessionId,
        _context: Arc<DictationContext>,
    ) -> BoxFuture<'static, Result<Arc<dyn PreparedTranscription>, BackendError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::AcqRel);
            self.entered.notify_one();
            self.release.notified().await;
            Ok(Arc::new(ReadyFixturePreparation(self.session.clone()))
                as Arc<dyn PreparedTranscription>)
        })
    }

    fn start(
        &self,
        _id: SessionId,
        _context: Arc<DictationContext>,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        Box::pin(async { unreachable!("must use the prepared provider") })
    }
}

#[tokio::test]
async fn cancelled_preparation_never_opens_a_late_provider_session() {
    let result = tokio::sync::OnceCell::new();
    assert!(result.set(Ok(Arc::new(ReadyFixturePreparation(Arc::new(FixtureTranscriptionSession {
        pcm: Arc::new(Mutex::new(Vec::new())),
        cancels: Arc::new(AtomicUsize::new(0)),
        finish_entered: None, finish_release: None,
    }))) as Arc<dyn PreparedTranscription>)).is_ok());
    let prepared = CaptureFirstPreparation {
        engine: Arc::new(FailingTranscriber), session_id: SessionId::new(),
        context: raw_dictation_context(), result: Arc::new(result),
        startup_cancelled: Arc::new(AtomicBool::new(false)),
    };
    prepared.cancel_start();
    let outcome = prepared.start(Arc::new(DiscardedTextStream)).await;
    assert!(matches!(outcome, Err(ref e) if e.code == BackendErrorCode::Cancelled));
}

#[tokio::test]
async fn capture_starts_before_slow_preparation_and_cancellation_releases_it_promptly() {
    for cancel in [false, true] {
        let consumer = Arc::new(Mutex::new(None));
        let stops = Arc::new(AtomicUsize::new(0));
        let pcm = Arc::new(Mutex::new(Vec::new()));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = Arc::new(PipelineDictationEngine::new(
            Arc::new(ExposedRecorder {
                consumer: consumer.clone(),
                stops: stops.clone(),
            }),
            Arc::new(BlockedPreparationTranscriber {
                entered: entered.clone(),
                release: release.clone(),
                calls: calls.clone(),
                session: Arc::new(FixtureTranscriptionSession {
                    pcm: pcm.clone(),
                    cancels: Arc::new(AtomicUsize::new(0)),
                    finish_entered: None,
                    finish_release: None,
                }),
            }),
            noop_polisher(),
        ));
        let id = SessionId::new();
        let progress = Arc::new(RecordingProgress::default());
        let starting = tokio::spawn({
            let engine = engine.clone();
            let progress = progress.clone();
            async move { engine.start(id, raw_dictation_context(), progress).await }
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        assert!(
            consumer.lock().unwrap().is_some(),
            "microphone must precede prepare"
        );
        assert!(pcm.lock().unwrap().is_empty());
        consumer
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .consume_pcm_chunk(&[2, 0]);
        if cancel {
            tokio::time::timeout(std::time::Duration::from_secs(2), engine.cancel(id))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                stops.load(Ordering::Acquire),
                1,
                "cancel waited for provider preparation"
            );
        }
        release.notify_one();
        let result = starting.await.unwrap();
        if cancel {
            assert_eq!(result.unwrap_err().code, BackendErrorCode::Cancelled);
            assert!(pcm.lock().unwrap().is_empty());
        } else {
            result.unwrap();
            engine.finish(id, progress).await.unwrap();
            assert_eq!(&*pcm.lock().unwrap(), &[1, 0, 2, 0]);
        }
        assert_eq!(calls.load(Ordering::Acquire), 1);
        assert_eq!(stops.load(Ordering::Acquire), 1);
        assert!(engine.sessions.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn cancel_while_realtime_asr_starts_stops_recorder_and_cancels_late_session() {
    let consumer = Arc::new(Mutex::new(None));
    let stops = Arc::new(AtomicUsize::new(0));
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let engine = Arc::new(PipelineDictationEngine::new(
        Arc::new(ExposedRecorder {
            consumer: Arc::clone(&consumer),
            stops: Arc::clone(&stops),
        }),
        Arc::new(DelayedTranscriber {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            session: Arc::new(FixtureTranscriptionSession {
                pcm: Arc::clone(&pcm),
                cancels: Arc::clone(&cancels),
                finish_entered: None,
                finish_release: None,
            }),
        }),
        noop_polisher(),
    ));
    let session_id = SessionId::new();
    let starting = tokio::spawn({
        let engine = Arc::clone(&engine);
        async move {
            engine
                .start(
                    session_id,
                    raw_dictation_context(),
                    Arc::new(RecordingProgress::default()),
                )
                .await
        }
    });
    entered.notified().await;

    engine.cancel(session_id).await.unwrap();
    assert_eq!(stops.load(Ordering::Acquire), 1);
    release.notify_one();

    let error = starting.await.unwrap().unwrap_err();
    assert_eq!(error.code, BackendErrorCode::Cancelled);
    assert_eq!(cancels.load(Ordering::Acquire), 1);
    assert!(pcm.lock().unwrap().is_empty());
    assert!(engine.sessions.lock().unwrap().is_empty());
}

#[tokio::test]
async fn local_model_loading_never_blocks_stop_or_cancel_of_the_microphone() {
    use crate::experimental_asr::ExperimentalAsrModel;
    for model in ExperimentalAsrModel::ALL {
        for cancel in [false, true] {
            let stops = Arc::new(AtomicUsize::new(0));
            let pcm = Arc::new(Mutex::new(Vec::new()));
            let cancels = Arc::new(AtomicUsize::new(0));
            let entered = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let engine = Arc::new(
                PipelineDictationEngine::new(
                    Arc::new(ExposedRecorder {
                        consumer: Arc::new(Mutex::new(None)),
                        stops: Arc::clone(&stops),
                    }),
                    Arc::new(DelayedTranscriber {
                        entered: Arc::clone(&entered),
                        release: Arc::clone(&release),
                        session: Arc::new(FixtureTranscriptionSession {
                            pcm: Arc::clone(&pcm),
                            cancels: Arc::clone(&cancels),
                            finish_entered: None,
                            finish_release: None,
                        }),
                    }),
                    noop_polisher(),
                )
                .with_local_startup_spawner(Arc::new(crate::TokioTaskSpawner)),
            );
            let mut context = (*raw_dictation_context()).clone();
            context.asr.provider_type = model.provider_type().into();
            let id = SessionId::new();
            let progress = Arc::new(RecordingProgress::default());
            tokio::time::timeout(
                std::time::Duration::from_secs(1),
                engine.start(id, Arc::new(context), progress.clone()),
            )
            .await
            .expect("capture must be ready before model loading")
            .unwrap();
            entered.notified().await;
            if cancel {
                engine.cancel(id).await.unwrap();
                assert_eq!(stops.load(Ordering::Acquire), 1);
                release.notify_one();
                tokio::time::timeout(std::time::Duration::from_secs(1), async {
                    while cancels.load(Ordering::Acquire) == 0 {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
                assert!(
                    pcm.lock().unwrap().is_empty(),
                    "cancelled capture must never be replayed"
                );
            } else {
                let finishing = tokio::spawn({
                    let engine = engine.clone();
                    async move { engine.finish(id, progress).await }
                });
                tokio::time::timeout(std::time::Duration::from_secs(1), async {
                    while stops.load(Ordering::Acquire) == 0 {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("stop must release capture while model is still loading");
                assert!(
                    !finishing.is_finished(),
                    "result still waits for real recognition"
                );
                release.notify_one();
                assert_eq!(finishing.await.unwrap().unwrap().raw_text, "raw text");
                assert_eq!(*pcm.lock().unwrap(), vec![1, 0]);
            }
        }
    }
}

#[tokio::test]
async fn cancelled_queued_local_start_never_loads_the_model() {
    #[derive(Default)]
    struct Queue(Mutex<Vec<BoxFuture<'static, ()>>>);
    impl crate::TaskSpawner for Queue {
        fn spawn(&self, task: BoxFuture<'static, ()>) {
            self.0.lock().unwrap().push(task);
        }
    }
    let spawner = Arc::new(Queue::default());
    let starts = Arc::new(AtomicUsize::new(0));
    let stops = Arc::new(AtomicUsize::new(0));
    let engine = PipelineDictationEngine::new(
        Arc::new(ExposedRecorder {
            consumer: Arc::new(Mutex::new(None)),
            stops: stops.clone(),
        }),
        Arc::new(FixtureTranscriber {
            starts: starts.clone(),
            session: Arc::new(FixtureTranscriptionSession {
                pcm: Arc::new(Mutex::new(Vec::new())),
                cancels: Arc::new(AtomicUsize::new(0)),
                finish_entered: None,
                finish_release: None,
            }),
        }),
        noop_polisher(),
    )
    .with_local_startup_spawner(spawner.clone());
    let mut context = (*raw_dictation_context()).clone();
    context.asr.provider_type = crate::experimental_asr::ExperimentalAsrModel::TextStream
        .provider_type()
        .into();
    let id = SessionId::new();
    engine
        .start(
            id,
            Arc::new(context),
            Arc::new(RecordingProgress::default()),
        )
        .await
        .unwrap();
    engine.cancel(id).await.unwrap();
    let tasks = std::mem::take(&mut *spawner.0.lock().unwrap());
    assert_eq!(tasks.len(), 1);
    for task in tasks {
        task.await;
    }
    assert_eq!(starts.load(Ordering::Acquire), 0);
    assert_eq!(stops.load(Ordering::Acquire), 1);
}

#[tokio::test]
async fn background_local_start_failure_is_reported_not_silently_recorded_forever() {
    let engine = PipelineDictationEngine::new(
        Arc::new(ExposedRecorder {
            consumer: Arc::new(Mutex::new(None)),
            stops: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(FailingTranscriber),
        noop_polisher(),
    )
    .with_local_startup_spawner(Arc::new(crate::TokioTaskSpawner));
    let mut context = (*raw_dictation_context()).clone();
    context.asr.provider_type = crate::experimental_asr::ExperimentalAsrModel::SenseVoice
        .provider_type()
        .into();
    let id = SessionId::new();
    let progress = Arc::new(RecordingProgress::default());
    engine
        .start(id, Arc::new(context), progress.clone())
        .await
        .unwrap();
    // finish must expose the original provider failure, not a fabricated empty result.
    let error = engine.finish(id, progress).await.unwrap_err();
    assert_eq!(error.error.code, BackendErrorCode::Provider);
}

#[tokio::test]
async fn ordinary_product_polish_failure_retains_asr_for_manual_recovery() {
    let fixture = fixture_engine(
        false,
        Err(BackendError::new(
            BackendErrorCode::Provider,
            "fixture polish failure",
        )),
        None,
        None,
    );
    let id = SessionId::new();
    let context = DictationContext::default();
    fixture
        .engine
        .start(id, Arc::new(context), fixture.progress.clone())
        .await
        .unwrap();
    let result = fixture.engine.finish(id, fixture.progress.clone()).await;
    if cfg!(target_os = "macos") {
        let failure = result.expect_err(
            "ordinary macOS polish failure must never become an insertable Raw result",
        );
        assert_eq!(failure.stage, EngineFailureStage::Polishing);
        assert_eq!(failure.raw_text.as_deref(), Some("raw text"));
        assert!(failure.asr_ms.is_some() && failure.polish_ms.is_some());
    } else {
        let output = result.unwrap();
        assert_eq!(output.polished_text, "raw text");
        assert!(output.polish_failed);
    }
}

#[tokio::test]
async fn provider_polish_failure_uses_raw_text_fallback() {
    let fixture = fixture_engine(
        false,
        Err(BackendError::new(
            BackendErrorCode::Provider,
            "fixture polish failure",
        )),
        None,
        None,
    );
    let session_id = SessionId::new();
    fixture
        .engine
        .start(
            session_id,
            Arc::new(DictationContext {
                output_target: DictationOutputTarget::QuickNote,
                ..Default::default()
            }),
            fixture.progress.clone(),
        )
        .await
        .unwrap();
    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();
    assert_eq!(result.raw_text, "raw text");
    assert_eq!(result.polished_text, "raw text");
}

#[tokio::test]
async fn voice_activation_commands_are_cleaned_before_correction_and_polishing() {
    use crate::testing::{
        FixtureAudioRecorder, FixtureTextPolisher, FixtureTranscriptionEngine,
    };
    for (input, voice, finish, expected, original) in [
        (
            "开始，文字录入。 错字 完成，文字录入。",
            true,
            true,
            "正文",
            Some("错字"),
        ),
        (
            "开始文字录入 正文完成文字录入之前 完成文字录入",
            true,
            true,
            "正文完成文字录入之前",
            None,
        ),
        (
            "开始文字录入 正文完成文字录入",
            true,
            false,
            "正文完成文字录入",
            None,
        ),
        ("开始文字录入 完成文字录入", true, true, "", None),
        (
            "开始文字录入 正文 完成文字录入",
            false,
            true,
            "开始文字录入 正文 完成文字录入",
            None,
        ),
    ] {
        let polisher = Arc::new(FixtureTextPolisher::successful("润色结果"));
        let engine = PipelineDictationEngine::new(
            Arc::new(FixtureAudioRecorder::new(vec![vec![1, 0, 2, 0]], vec![])),
            Arc::new(FixtureTranscriptionEngine::successful(input, 1_000)),
            polisher.clone(),
        );
        let mut context = DictationContext::default();
        context.polish.polish_skip_max_chars = 0;
        context.voice_activation =
            voice.then(|| crate::voice_activation::VoiceActivationTextPolicy {
                wake_phrase: "开始文字录入".into(),
                finish_phrase: finish.then(|| "完成文字录入".into()),
            });
        context.correction_rules.push(crate::types::CorrectionRule {
            id: "voice-cleanup".into(),
            pattern: "错字".into(),
            replacement: "正文".into(),
            enabled: true,
            created_at: String::new(),
            source: Default::default(),
        });
        let session_id = SessionId::new();
        let progress = Arc::new(RecordingProgress::default());
        engine
            .start(session_id, Arc::new(context), progress.clone())
            .await
            .unwrap();
        let result = engine.finish(session_id, progress.clone()).await.unwrap();
        assert_eq!(result.raw_text, expected);
        assert_eq!(result.asr_transcript.as_deref(), original);
        if expected.is_empty() {
            assert!(polisher.inputs().is_empty());
            assert!(result.polished_text.is_empty());
        } else {
            assert_eq!(polisher.inputs(), vec![expected]);
            assert_eq!(result.polished_text, "润色结果");
        }
        assert!(progress.events.lock().unwrap().iter().any(|event| matches!(event,
            EngineProgress::TranscriptDelta(delta) if delta.is_final && delta.text == expected)));
    }
}

#[tokio::test]
async fn voice_activation_polish_failure_retains_only_spoken_body() {
    use crate::testing::{
        FixtureAudioRecorder, FixtureTextPolisher, FixtureTranscriptionEngine,
    };
    for policy in [PolishFailurePolicy::Fail, PolishFailurePolicy::UseRawText] {
        let polisher = Arc::new(FixtureTextPolisher::failing(BackendError::new(
            BackendErrorCode::Provider,
            "fixture",
        )));
        let engine = PipelineDictationEngine::new(
            Arc::new(FixtureAudioRecorder::new(vec![vec![1, 0, 2, 0]], vec![])),
            Arc::new(FixtureTranscriptionEngine::successful(
                "开始语音录入 正文 完成语音录入",
                1000,
            )),
            polisher.clone(),
        )
        .with_polish_failure_policy(policy);
        let context = DictationContext {
            voice_activation: Some(crate::voice_activation::VoiceActivationTextPolicy {
                wake_phrase: "开始语音录入".into(),
                finish_phrase: Some("完成语音录入".into()),
            }),
            ..Default::default()
        };
        let id = SessionId::new();
        let progress = Arc::new(RecordingProgress::default());
        engine
            .start(id, Arc::new(context), progress.clone())
            .await
            .unwrap();
        let result = engine.finish(id, progress).await;
        assert_eq!(polisher.inputs(), vec!["正文"]);
        match result {
            Ok(output) => {
                assert_eq!(output.raw_text, "正文");
                assert_eq!(output.polished_text, "正文");
            }
            Err(failure) => assert_eq!(failure.raw_text.as_deref(), Some("正文")),
        }
    }
}

#[tokio::test]
async fn short_transcript_under_threshold_skips_polish() {
    // Issue #1032: "raw text" has 7 non-whitespace characters, within a limit of 8.
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("polished text")),
        None,
        None,
    );
    let mut context = DictationContext::default();
    context.polish.polish_skip_max_chars = 8;
    let session_id = SessionId::new();
    fixture
        .engine
        .start(session_id, Arc::new(context), fixture.progress.clone())
        .await
        .unwrap();
    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();
    assert_eq!(fixture.polish_calls.load(Ordering::SeqCst), 0);
    assert_eq!(result.polished_text, "raw text");
    assert!(!result.polish_failed);
}

#[tokio::test]
async fn transcript_over_threshold_still_polishes() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("polished text")),
        None,
        None,
    );
    let mut context = DictationContext::default();
    // "raw text" has 7 non-whitespace characters, above a limit of 6.
    context.polish.polish_skip_max_chars = 6;
    let session_id = SessionId::new();
    fixture
        .engine
        .start(session_id, Arc::new(context), fixture.progress.clone())
        .await
        .unwrap();
    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();
    assert_eq!(fixture.polish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(result.polished_text, "polished text");
}

#[tokio::test]
async fn duplicate_start_keeps_the_original_pipeline_session() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("polished text")),
        None,
        None,
    );
    let session_id = SessionId::new();
    fixture
        .engine
        .start(
            session_id,
            Arc::new(DictationContext::default()),
            fixture.progress.clone(),
        )
        .await
        .unwrap();

    let error = fixture
        .engine
        .start(
            session_id,
            Arc::new(DictationContext::default()),
            fixture.progress.clone(),
        )
        .await
        .expect_err("duplicate session must be rejected");
    assert_eq!(error.code, BackendErrorCode::Busy);

    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .expect("the original pipeline session must remain active");
    assert_eq!(result.polished_text, "polished text");
}

#[tokio::test]
async fn qa_handoff_preserves_question_without_calling_the_dictation_polisher() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("must not be used")),
        None,
        None,
    );
    let session_id = SessionId::new();
    let context = Arc::new(DictationContext::default());
    fixture
        .engine
        .start(session_id, Arc::clone(&context), fixture.progress.clone())
        .await
        .unwrap();
    fixture
        .engine
        .update_context(
            session_id,
            Arc::new(context.with_output_target(DictationOutputTarget::Qa)),
        )
        .await
        .unwrap();
    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();
    assert_eq!(result.polished_text, "raw text");
    assert_eq!(fixture.polish_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn builtin_raw_mode_bypasses_the_polisher() {
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("must not be used")),
        None,
        None,
    );
    let session_id = SessionId::new();
    let mut context = DictationContext::default();
    context.polish.mode = crate::types::PolishMode::Raw;
    context.polish.style_system_prompt =
        crate::style_packs::default_style_system_prompt_for_mode(crate::types::PolishMode::Raw);
    fixture
        .engine
        .start(session_id, Arc::new(context), fixture.progress.clone())
        .await
        .unwrap();
    let result = fixture
        .engine
        .finish(session_id, fixture.progress.clone())
        .await
        .unwrap();

    assert_eq!(result.polished_text, "raw text");
    assert_eq!(fixture.polish_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cancel_while_asr_finishes_rejects_late_terminal_progress() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let fixture = fixture_engine(
        false,
        Ok(crate::ports::PolishOutput::text("polished text")),
        Some(Arc::clone(&entered)),
        Some(Arc::clone(&release)),
    );
    let session_id = SessionId::new();
    fixture
        .engine
        .start(
            session_id,
            Arc::new(DictationContext::default()),
            fixture.progress.clone(),
        )
        .await
        .unwrap();
    let finish = fixture.engine.finish(session_id, fixture.progress.clone());
    let finish_task = tokio::spawn(finish);
    entered.notified().await;
    fixture.engine.cancel(session_id).await.unwrap();
    release.notify_one();

    let error = finish_task.await.unwrap().unwrap_err();
    assert_eq!(error.error.code, BackendErrorCode::Cancelled);
    assert_eq!(fixture.transcription_cancels.load(Ordering::SeqCst), 1);
    let events = fixture.progress.events.lock().unwrap();
    assert!(!events.iter().any(|event| matches!(
        event,
        EngineProgress::TranscriptDelta(TranscriptDelta { is_final: true, .. })
    )));
}

#[tokio::test]
async fn retryable_asr_failure_reuses_the_frozen_archive_once() {
    let archive = Arc::new(FixtureArchive {
        available: AtomicBool::new(true),
        discards: Arc::new(AtomicUsize::new(0)),
        pcm: vec![1, 0, 2, 0],
    });
    let starts = Arc::new(AtomicUsize::new(0));
    let pcm = Arc::new(Mutex::new(Vec::new()));
    let transcriber = Arc::new(RetryTranscriber {
        outputs: Arc::new(Mutex::new(VecDeque::from([
            Err(BackendError::new(BackendErrorCode::Provider, "temporary").retryable(true)),
            Ok(TranscriptOutput {
                text: "retry success".into(),
                duration_ms: 25,
            }),
        ]))),
        starts: Arc::clone(&starts),
        pcm: Arc::clone(&pcm),
    });
    let engine = PipelineDictationEngine::new(
        Arc::new(FixtureRecorder {
            stops: Arc::new(AtomicUsize::new(0)),
            archive,
            fail: false,
        }),
        transcriber,
        Arc::new(FixturePolisher {
            result: Ok(crate::ports::PolishOutput::text("unused")),
            calls: Arc::new(AtomicUsize::new(0)),
            cancels: Arc::new(AtomicUsize::new(0)),
            contexts: Arc::new(Mutex::new(Vec::new())),
        }),
    );
    let progress = Arc::new(RecordingProgress::default());
    let session_id = SessionId::new();
    let mut context = DictationContext::default();
    context.output_target = DictationOutputTarget::QuickNote;
    context.polish.mode = crate::types::PolishMode::Raw;
    context.polish.style_system_prompt =
        crate::style_packs::default_style_system_prompt_for_mode(crate::types::PolishMode::Raw);
    context.recording.transcribe_after_stop = true;
    engine
        .start(session_id, Arc::new(context), progress.clone())
        .await
        .unwrap();
    assert_eq!(starts.load(Ordering::Acquire), 0);

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "retry success");
    assert_eq!(starts.load(Ordering::Acquire), 2);
    assert_eq!(
        pcm.lock().unwrap().as_slice(),
        &[vec![1, 0, 2, 0], vec![1, 0, 2, 0]]
    );
}

fn retry_test_engine(
    outputs: Vec<Result<TranscriptOutput, BackendError>>,
    archive_available: bool,
) -> (
    PipelineDictationEngine,
    Arc<RecordingProgress>,
    Arc<AtomicUsize>,
) {
    let archive = Arc::new(FixtureArchive {
        available: AtomicBool::new(archive_available),
        discards: Arc::new(AtomicUsize::new(0)),
        pcm: vec![1, 0, 2, 0],
    });
    let starts = Arc::new(AtomicUsize::new(0));
    let engine = PipelineDictationEngine::new(
        Arc::new(FixtureRecorder {
            stops: Arc::new(AtomicUsize::new(0)),
            archive,
            fail: false,
        }),
        Arc::new(RetryTranscriber {
            outputs: Arc::new(Mutex::new(outputs.into())),
            starts: Arc::clone(&starts),
            pcm: Arc::new(Mutex::new(Vec::new())),
        }),
        Arc::new(FixturePolisher {
            result: Ok(crate::ports::PolishOutput::text("unused")),
            calls: Arc::new(AtomicUsize::new(0)),
            cancels: Arc::new(AtomicUsize::new(0)),
            contexts: Arc::new(Mutex::new(Vec::new())),
        }),
    );
    (engine, Arc::new(RecordingProgress::default()), starts)
}

fn raw_dictation_context() -> Arc<DictationContext> {
    let mut context = DictationContext::default();
    context.output_target = DictationOutputTarget::QuickNote;
    context.polish.mode = crate::types::PolishMode::Raw;
    context.polish.style_system_prompt =
        crate::style_packs::default_style_system_prompt_for_mode(crate::types::PolishMode::Raw);
    Arc::new(context)
}

/// Answers each start from the queue of the provider the session was
/// started with, and records that provider — so a test can tell the cloud
/// call, its retries and the local fallback apart.
struct RoutedTranscriber {
    outputs: Mutex<
        std::collections::HashMap<String, VecDeque<Result<TranscriptOutput, BackendError>>>,
    >,
    started: Arc<Mutex<Vec<String>>>,
    /// How long each provider's finish takes; providers not listed answer at once.
    delays: std::collections::HashMap<String, std::time::Duration>,
}

struct DelayedTranscriptionSession {
    output: Result<TranscriptOutput, BackendError>,
    delay: std::time::Duration,
    cancels: Arc<AtomicUsize>,
}

impl AudioConsumer for DelayedTranscriptionSession {
    fn consume_pcm_chunk(&self, _pcm: &[u8]) {}
}

impl TranscriptionSession for DelayedTranscriptionSession {
    fn finish(&self) -> BoxFuture<'static, Result<TranscriptOutput, BackendError>> {
        let output = self.output.clone();
        let delay = self.delay;
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            output
        })
    }

    fn cancel(&self) -> BoxFuture<'static, Result<(), BackendError>> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

impl TranscriptionEngine for RoutedTranscriber {
    fn start(
        &self,
        _session_id: SessionId,
        context: Arc<DictationContext>,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        let provider = context.asr.provider_type.clone();
        self.started.lock().unwrap().push(provider.clone());
        let output = self
            .outputs
            .lock()
            .unwrap()
            .get_mut(&provider)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| panic!("no fixture output left for {provider}"));
        if let Some(delay) = self.delays.get(&provider).copied() {
            return Box::pin(async move {
                Ok(Arc::new(DelayedTranscriptionSession {
                    output,
                    delay,
                    cancels: Arc::new(AtomicUsize::new(0)),
                }) as Arc<dyn TranscriptionSession>)
            });
        }
        Box::pin(async move {
            Ok(Arc::new(RetryTranscriptionSession {
                output,
                pcm: Arc::new(Mutex::new(Vec::new())),
            }) as Arc<dyn TranscriptionSession>)
        })
    }
}

const CLOUD: &str = "volcengine";
const LOCAL: &str = "sherpa-onnx-local";

/// A raw-mode session on CLOUD whose fallback (when set) is LOCAL.
fn fallback_test_engine(
    cloud: Vec<Result<TranscriptOutput, BackendError>>,
    local: Vec<Result<TranscriptOutput, BackendError>>,
) -> (
    PipelineDictationEngine,
    Arc<RecordingProgress>,
    Arc<Mutex<Vec<String>>>,
) {
    let (engine, progress, started, _) = fallback_polish_test_engine(
        cloud,
        local,
        Ok(crate::ports::PolishOutput::text("unused")),
    );
    (engine, progress, started)
}

/// The engine, its progress sink, the providers started in order and the
/// polisher's call count.
type FallbackTestEngine = (
    PipelineDictationEngine,
    Arc<RecordingProgress>,
    Arc<Mutex<Vec<String>>>,
    Arc<AtomicUsize>,
);

/// fallback_test_engine() with the polisher's result chosen, also
/// returning how many times it was called.
fn fallback_polish_test_engine(
    cloud: Vec<Result<TranscriptOutput, BackendError>>,
    local: Vec<Result<TranscriptOutput, BackendError>>,
    polish: Result<crate::ports::PolishOutput, BackendError>,
) -> FallbackTestEngine {
    racing_test_engine(&[], cloud, local, polish)
}

/// fallback_polish_test_engine() with each listed provider taking the
/// given time to finish.
fn racing_test_engine(
    delays: &[(&str, u64)],
    cloud: Vec<Result<TranscriptOutput, BackendError>>,
    local: Vec<Result<TranscriptOutput, BackendError>>,
    polish: Result<crate::ports::PolishOutput, BackendError>,
) -> FallbackTestEngine {
    let started = Arc::new(Mutex::new(Vec::new()));
    let polish_calls = Arc::new(AtomicUsize::new(0));
    let engine = PipelineDictationEngine::new(
        Arc::new(FixtureRecorder {
            stops: Arc::new(AtomicUsize::new(0)),
            archive: Arc::new(FixtureArchive {
                available: AtomicBool::new(true),
                discards: Arc::new(AtomicUsize::new(0)),
                pcm: vec![1, 0, 2, 0],
            }),
            fail: false,
        }),
        Arc::new(RoutedTranscriber {
            outputs: Mutex::new(std::collections::HashMap::from([
                (CLOUD.to_string(), cloud.into()),
                (LOCAL.to_string(), local.into()),
            ])),
            started: Arc::clone(&started),
            delays: delays
                .iter()
                .map(|(provider, ms)| {
                    (provider.to_string(), std::time::Duration::from_millis(*ms))
                })
                .collect(),
        }),
        Arc::new(FixturePolisher {
            result: polish,
            calls: Arc::clone(&polish_calls),
            cancels: Arc::new(AtomicUsize::new(0)),
            contexts: Arc::new(Mutex::new(Vec::new())),
        }),
    );
    (
        engine,
        Arc::new(RecordingProgress::default()),
        started,
        polish_calls,
    )
}

/// A polishing session (not raw mode) on CLOUD with the LOCAL fallback.
fn polishing_fallback_context() -> Arc<DictationContext> {
    let mut context = DictationContext {
        asr: crate::dictation_context::ProviderInvocation::new(CLOUD, CLOUD),
        asr_fallback: Some(crate::dictation_context::ProviderInvocation::new(
            LOCAL, LOCAL,
        )),
        ..DictationContext::default()
    };
    assert!(
        context.uses_llm_polisher(),
        "fixture must exercise the polisher"
    );
    context.output_target = DictationOutputTarget::QuickNote;
    context.polish.polish_skip_max_chars = 0;
    Arc::new(context)
}

#[tokio::test]
async fn realtime_cloud_start_failure_preserves_local_fallback_and_original_error() {
    struct FailingCloudStart(Arc<dyn TranscriptionEngine>);
    impl TranscriptionEngine for FailingCloudStart {
        fn start(
            &self,
            id: SessionId,
            context: Arc<DictationContext>,
            partials: Arc<dyn TextStreamSink>,
        ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>>
        {
            if context.asr.provider_type == CLOUD {
                Box::pin(async {
                    Err(BackendError::new(
                        BackendErrorCode::Provider,
                        "cloud connection failed",
                    ))
                })
            } else {
                self.0.start(id, context, partials)
            }
        }
    }
    for local_succeeds in [true, false] {
        let local = if local_succeeds {
            transcript("local transcript")
        } else {
            Err(BackendError::new(
                BackendErrorCode::InvalidState,
                "model missing",
            ))
        };
        let (mut engine, progress, _) = fallback_test_engine(vec![], vec![local]);
        engine.transcription = Arc::new(FailingCloudStart(Arc::clone(&engine.transcription)));
        let id = SessionId::new();
        engine
            .start(id, fallback_context(), progress.clone())
            .await
            .unwrap();
        let result = engine.finish(id, progress).await;
        if local_succeeds {
            assert_eq!(result.unwrap().raw_text, "local transcript");
        } else {
            assert_eq!(result.unwrap_err().error.message, "cloud connection failed");
        }
        assert!(engine.sessions.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn local_recognition_preserves_translation_and_reports_translation_failure() {
    for fallback in [false, true] {
        for polish_succeeds in [false, true] {
            let polish = if polish_succeeds {
                Ok(crate::ports::PolishOutput::text("Hello"))
            } else {
                Err(BackendError::new(BackendErrorCode::Provider, "LLM offline")
                    .retryable(true))
            };
            let (engine, progress, _, calls) = fallback_polish_test_engine(
                if fallback {
                    vec![Err(BackendError::new(
                        BackendErrorCode::Provider,
                        "ASR quota exhausted",
                    ))]
                } else {
                    vec![]
                },
                vec![transcript("你好")],
                polish,
            );
            let mut context = if fallback {
                (*polishing_fallback_context()).clone()
            } else {
                (*local_polishing_context()).clone()
            };
            context.polish.translation_active = true;
            context.polish.translation_target_language = "English".into();
            let id = SessionId::new();
            engine
                .start(id, Arc::new(context), progress.clone())
                .await
                .unwrap();
            let result = engine.finish(id, progress).await;
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            if cfg!(target_os = "macos") && !fallback && !polish_succeeds {
                let failure = result.unwrap_err();
                assert_eq!(failure.stage, EngineFailureStage::Polishing);
                assert_eq!(failure.raw_text.as_deref(), Some("你好"));
                continue;
            }
            let result = result.unwrap();
            assert_eq!(
                result.polished_text,
                if polish_succeeds { "Hello" } else { "你好" }
            );
            assert_eq!(result.polish_failed, !polish_succeeds);
        }
    }
}

#[tokio::test]
async fn legacy_note_fallback_preserves_its_optional_polish_policy() {
    let (engine, progress, started, polish_calls) = fallback_polish_test_engine(
        vec![Err(BackendError::new(
            BackendErrorCode::Provider,
            "offline",
        )
        .retryable(true))],
        vec![transcript("本地识别")],
        Err(BackendError::new(BackendErrorCode::Provider, "offline")),
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, polishing_fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "本地识别");
    assert_eq!(result.polished_text, "本地识别");
    assert!(!result.polish_failed);
    assert_eq!(polish_calls.load(Ordering::SeqCst), 0);
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD, LOCAL]);
}

fn local_polishing_context() -> Arc<DictationContext> {
    let mut context = (*polishing_fallback_context()).clone();
    context.output_target = DictationOutputTarget::ForegroundApp;
    context.asr = crate::dictation_context::ProviderInvocation::new(LOCAL, LOCAL);
    context.asr_fallback = None;
    Arc::new(context)
}

#[tokio::test]
async fn a_rejected_polish_after_local_recognition_is_still_reported() {
    let (engine, progress, _, polish_calls) = fallback_polish_test_engine(
        vec![],
        vec![transcript("本地识别")],
        Err(BackendError::new(
            BackendErrorCode::Provider,
            "invalid api key",
        )),
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, local_polishing_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await;
    if cfg!(target_os = "macos") {
        let failure = result.unwrap_err();
        assert_eq!(failure.stage, EngineFailureStage::Polishing);
        assert_eq!(failure.raw_text.as_deref(), Some("本地识别"));
    } else {
        let result = result.unwrap();
        assert_eq!(result.polished_text, "本地识别");
        assert!(
            result.polish_failed,
            "a rejected key must not be hidden as offline"
        );
    }
    assert_eq!(polish_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn offline_polish_after_local_recognition_retains_raw_and_reports_product_failure() {
    let (engine, progress, started, polish_calls) = fallback_polish_test_engine(
        vec![],
        vec![transcript("本地识别")],
        Err(BackendError::new(BackendErrorCode::Provider, "offline").retryable(true)),
    );
    let mut context = (*polishing_fallback_context()).clone();
    context.output_target = DictationOutputTarget::ForegroundApp;
    context.asr = crate::dictation_context::ProviderInvocation::new(LOCAL, LOCAL);
    context.asr_fallback = None;
    let session_id = SessionId::new();
    engine
        .start(session_id, Arc::new(context), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await;
    if cfg!(target_os = "macos") {
        let failure =
            result.expect_err("ordinary local ASR does not make polish failure insertable");
        assert_eq!(failure.stage, EngineFailureStage::Polishing);
        assert_eq!(failure.raw_text.as_deref(), Some("本地识别"));
    } else {
        let result = result.unwrap();
        assert_eq!(result.polished_text, "本地识别");
        assert!(!result.polish_failed);
    }
    assert_eq!(polish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(started.lock().unwrap().as_slice(), &[LOCAL]);
}

#[tokio::test]
async fn a_failed_polish_after_cloud_recognition_is_still_reported() {
    let (engine, progress, _, polish_calls) = fallback_polish_test_engine(
        vec![transcript("云端识别")],
        vec![],
        Err(BackendError::new(BackendErrorCode::Provider, "offline")),
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, polishing_fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.polished_text, "云端识别");
    assert!(result.polish_failed);
    assert_eq!(polish_calls.load(Ordering::SeqCst), 1);
}

fn fallback_context() -> Arc<DictationContext> {
    let mut context = (*raw_dictation_context()).clone();
    context.asr = crate::dictation_context::ProviderInvocation::new(CLOUD, CLOUD);
    context.asr_fallback = Some(crate::dictation_context::ProviderInvocation::new(
        LOCAL, LOCAL,
    ));
    Arc::new(context)
}

fn transcript(text: &str) -> Result<TranscriptOutput, BackendError> {
    Ok(TranscriptOutput {
        text: text.into(),
        duration_ms: 25,
    })
}

#[tokio::test]
async fn failed_cloud_asr_goes_straight_to_the_local_fallback() {
    let (engine, progress, started) = fallback_test_engine(
        vec![Err(BackendError::new(
            BackendErrorCode::Provider,
            "offline",
        )
        .retryable(true))],
        vec![transcript("本地识别")],
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "本地识别");
    // No cloud retry (and no backoff) before the local model runs.
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD, LOCAL]);
}

#[tokio::test]
async fn a_non_retryable_cloud_error_also_falls_back() {
    let (engine, progress, started) = fallback_test_engine(
        vec![Err(BackendError::new(
            BackendErrorCode::Provider,
            "quota exhausted",
        ))],
        vec![transcript("本地识别")],
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "本地识别");
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD, LOCAL]);
}

#[tokio::test]
async fn a_failed_local_fallback_keeps_the_cloud_retry_and_the_cloud_error() {
    let temporary =
        || Err(BackendError::new(BackendErrorCode::Provider, "offline").retryable(true));
    let (engine, progress, started) = fallback_test_engine(
        vec![temporary(), temporary(), temporary()],
        vec![Err(BackendError::new(
            BackendErrorCode::Unsupported,
            "model not downloaded",
        ))],
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, fallback_context(), progress.clone())
        .await
        .unwrap();

    let failure = engine.finish(session_id, progress).await.unwrap_err();

    // The cloud's own error, not the local model's.
    assert_eq!(failure.error.code, BackendErrorCode::Provider);
    assert_eq!(failure.error.message, "offline");
    assert_eq!(
        started.lock().unwrap().as_slice(),
        &[CLOUD, LOCAL, CLOUD, CLOUD]
    );
}

#[tokio::test]
async fn without_a_fallback_the_cloud_retry_is_unchanged() {
    let temporary =
        || Err(BackendError::new(BackendErrorCode::Provider, "offline").retryable(true));
    let (engine, progress, started) =
        fallback_test_engine(vec![temporary(), transcript("cloud retry")], vec![]);
    let mut context = (*fallback_context()).clone();
    context.asr_fallback = None;
    let session_id = SessionId::new();
    engine
        .start(session_id, Arc::new(context), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "cloud retry");
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD, CLOUD]);
}

#[tokio::test]
async fn the_local_standby_wins_when_it_answers_before_a_slow_cloud() {
    let (engine, progress, started, polish_calls) = racing_test_engine(
        &[(CLOUD, 2_000), (LOCAL, 20)],
        vec![transcript("云端识别")],
        vec![transcript("本地识别")],
        Ok(crate::ports::PolishOutput::text("润色后")),
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, polishing_fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "本地识别");
    // Only slower, not unreachable: the transcript is still polished.
    assert_eq!(result.polished_text, "润色后");
    assert_eq!(polish_calls.load(Ordering::SeqCst), 1);
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD, LOCAL]);
}

#[tokio::test]
async fn the_cloud_wins_when_it_answers_before_the_local_standby() {
    let (engine, progress, _, _) = racing_test_engine(
        &[(CLOUD, 20), (LOCAL, 2_000)],
        vec![transcript("云端识别")],
        vec![transcript("本地识别")],
        Ok(crate::ports::PolishOutput::text("unused")),
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "云端识别");
}

#[tokio::test]
async fn a_failed_local_standby_leaves_a_slow_cloud_to_finish() {
    let (engine, progress, _, _) = racing_test_engine(
        &[(CLOUD, 200)],
        vec![transcript("云端识别")],
        vec![Err(BackendError::new(
            BackendErrorCode::Unsupported,
            "model not downloaded",
        ))],
        Ok(crate::ports::PolishOutput::text("unused")),
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "云端识别");
}

#[tokio::test]
async fn an_empty_cloud_result_uses_a_valid_local_standby() {
    let (engine, progress, started, polish_calls) = racing_test_engine(
        &[(CLOUD, 20), (LOCAL, 200)],
        vec![transcript(" \n\t")],
        vec![transcript("本地识别")],
        Ok(crate::ports::PolishOutput::text("unused")),
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, polishing_fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "本地识别");
    assert_eq!(polish_calls.load(Ordering::SeqCst), 0);
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD, LOCAL]);
}

#[tokio::test]
async fn an_empty_local_standby_leaves_a_slow_cloud_to_finish() {
    let (engine, progress, started, _) = racing_test_engine(
        &[(CLOUD, 200), (LOCAL, 20)],
        vec![transcript("云端识别")],
        vec![transcript(" \n\t")],
        Ok(crate::ports::PolishOutput::text("unused")),
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, fallback_context(), progress.clone())
        .await
        .unwrap();

    let result = engine.finish(session_id, progress).await.unwrap();

    assert_eq!(result.raw_text, "云端识别");
    assert_eq!(started.lock().unwrap().as_slice(), &[CLOUD, LOCAL]);
}

#[tokio::test]
async fn retryable_asr_failure_stops_after_two_retries() {
    let temporary =
        || Err(BackendError::new(BackendErrorCode::Provider, "temporary").retryable(true));
    let (engine, progress, starts) =
        retry_test_engine(vec![temporary(), temporary(), temporary()], true);
    let session_id = SessionId::new();
    engine
        .start(session_id, raw_dictation_context(), progress.clone())
        .await
        .unwrap();

    let failure = engine.finish(session_id, progress).await.unwrap_err();

    assert_eq!(failure.error.code, BackendErrorCode::Provider);
    assert_eq!(starts.load(Ordering::Acquire), 3);
}

#[tokio::test]
async fn terminal_and_empty_transcripts_never_retry() {
    let terminal = Err(BackendError::new(BackendErrorCode::Provider, "terminal"));
    let (engine, progress, starts) = retry_test_engine(vec![terminal], true);
    let session_id = SessionId::new();
    engine
        .start(session_id, raw_dictation_context(), progress.clone())
        .await
        .unwrap();
    assert_eq!(
        engine
            .finish(session_id, progress)
            .await
            .unwrap_err()
            .error
            .code,
        BackendErrorCode::Provider
    );
    assert_eq!(starts.load(Ordering::Acquire), 1);

    let (engine, progress, starts) = retry_test_engine(
        vec![Ok(TranscriptOutput {
            text: String::new(),
            duration_ms: 25,
        })],
        true,
    );
    let session_id = SessionId::new();
    engine
        .start(session_id, raw_dictation_context(), progress.clone())
        .await
        .unwrap();
    assert!(engine
        .finish(session_id, progress)
        .await
        .unwrap()
        .raw_text
        .is_empty());
    assert_eq!(starts.load(Ordering::Acquire), 1);
}

#[tokio::test]
async fn cancellation_during_asr_retry_backoff_starts_no_retry_session() {
    let retryable =
        Err(BackendError::new(BackendErrorCode::Provider, "temporary").retryable(true));
    let (engine, progress, starts) = retry_test_engine(vec![retryable], true);
    let engine = Arc::new(engine);
    let session_id = SessionId::new();
    engine
        .start(session_id, raw_dictation_context(), progress.clone())
        .await
        .unwrap();
    let finishing = {
        let engine = Arc::clone(&engine);
        tokio::spawn(async move { engine.finish(session_id, progress).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    engine.cancel(session_id).await.unwrap();

    let failure = finishing.await.unwrap().unwrap_err();
    assert_eq!(failure.error.code, BackendErrorCode::Cancelled);
    assert_eq!(starts.load(Ordering::Acquire), 1);
}

#[tokio::test]
async fn cancellation_while_retry_asr_starts_cancels_the_late_resource_without_feeding_it() {
    struct RetryThenDelayedStart {
        starts: Arc<AtomicUsize>,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        session: Arc<FixtureTranscriptionSession>,
        pcm: Arc<Mutex<Vec<Vec<u8>>>>,
    }
    impl TranscriptionEngine for RetryThenDelayedStart {
        fn start(
            &self,
            _: SessionId,
            _: Arc<DictationContext>,
            _: Arc<dyn TextStreamSink>,
        ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>>
        {
            if self.starts.fetch_add(1, Ordering::AcqRel) == 0 {
                let pcm = Arc::clone(&self.pcm);
                return Box::pin(async move {
                    Ok(Arc::new(RetryTranscriptionSession {
                        output: Err(BackendError::new(BackendErrorCode::Provider, "temporary")
                            .retryable(true)),
                        pcm,
                    }) as Arc<dyn TranscriptionSession>)
                });
            }
            let entered = self.entered.clone();
            let release = self.release.clone();
            let session = self.session.clone();
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
                Ok(session as Arc<dyn TranscriptionSession>)
            })
        }
    }
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let late = Arc::new(FixtureTranscriptionSession {
        pcm: Arc::new(Mutex::new(Vec::new())),
        cancels: Arc::new(AtomicUsize::new(0)),
        finish_entered: None,
        finish_release: None,
    });
    let (mut engine, progress, _) = retry_test_engine(Vec::new(), true);
    let pcm = Arc::new(Mutex::new(Vec::new()));
    engine.transcription = Arc::new(RetryThenDelayedStart {
        starts: Arc::new(AtomicUsize::new(0)),
        entered: entered.clone(),
        release: release.clone(),
        session: late.clone(),
        pcm,
    });
    let session_id = SessionId::new();
    engine
        .start(session_id, raw_dictation_context(), progress.clone())
        .await
        .unwrap();
    let engine = Arc::new(engine);
    let finishing = tokio::spawn({
        let engine = engine.clone();
        async move { engine.finish(session_id, progress).await }
    });
    entered.notified().await;
    engine.cancel(session_id).await.unwrap();
    release.notify_one();
    let failure = finishing.await.unwrap().unwrap_err();
    assert_eq!(failure.error.code, BackendErrorCode::Cancelled);
    assert_eq!(
        late.cancels.load(Ordering::Acquire),
        1,
        "late ASR resource needs its own cleanup"
    );
    assert!(
        late.pcm.lock().unwrap().is_empty(),
        "cancelled speech must not be replayed to a new ASR"
    );
    assert!(engine.sessions.lock().unwrap().is_empty());
}
