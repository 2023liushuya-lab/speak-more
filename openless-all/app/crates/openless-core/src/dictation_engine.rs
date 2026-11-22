//! Shared dictation pipeline orchestration.
//!
//! The pipeline owns provider/recorder ordering, terminal progress events and
//! cancellation guards. Native hosts only implement the narrow ports from
//! [`crate::ports`]; they never duplicate session or fallback decisions.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use futures_util::future::{BoxFuture, Shared};
use futures_util::FutureExt;

use crate::dictation_context::{DictationContext, DictationOutputTarget};
use crate::errors::{BackendError, BackendErrorCode};
use crate::ports::{
    ActiveRecording, AudioCapture, AudioConsumer, AudioRecorder, CaptureStartRequest, CapturedPcm,
    DictationEngine, EngineFailure, EngineFailureStage, EngineProgress, EngineProgressSink,
    EngineResult, EngineStage, PendingAudioCapture, PreparedTranscription, RecordingArchive,
    RecordingProgressSink, TextPolisher, TextStreamChunk, TextStreamSink, TranscriptionEngine,
    TranscriptionSession, VoiceCapture,
};
use crate::types::{PolishDelta, SessionId, TranscriptDelta};

// Five minutes of canonical 16 kHz mono S16LE PCM. Stop one second early
// to reserve space for callbacks flushed while the native recorder closes.
const MAX_BUFFERED_TRANSCRIPTION_PCM_BYTES: usize = 5 * 60 * 16_000 * 2;
const BUFFERED_TRANSCRIPTION_STOP_HEADROOM_BYTES: usize = 16_000 * 2;
const BUFFERED_TRANSCRIPTION_STOP_THRESHOLD_BYTES: usize =
    MAX_BUFFERED_TRANSCRIPTION_PCM_BYTES - BUFFERED_TRANSCRIPTION_STOP_HEADROOM_BYTES;
const BUFFERED_TRANSCRIPTION_FORWARD_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolishFailurePolicy {
    Fail,
    UseRawText,
}

pub struct PipelineDictationEngine {
    recorder: Arc<dyn AudioRecorder>,
    transcription: Arc<dyn TranscriptionEngine>,
    polisher: Arc<dyn TextPolisher>,
    polish_failure_policy: PolishFailurePolicy,
    local_startup_spawner: Option<Arc<dyn crate::TaskSpawner>>,
    sessions: Arc<Mutex<HashMap<SessionId, Arc<PipelineSession>>>>,
    pending_captures: Arc<Mutex<HashMap<u64, Box<dyn PendingAudioCapture>>>>,
}

/// Reuses the existing PCM buffer while capture starts ahead of provider
/// preparation. Preparation still completes before start() reports success,
/// including stable mode; concurrent finish/attach shares the same result.
struct CaptureFirstPreparation {
    engine: Arc<dyn TranscriptionEngine>,
    session_id: SessionId,
    context: Arc<DictationContext>,
    result: Arc<tokio::sync::OnceCell<Result<Arc<dyn PreparedTranscription>, BackendError>>>,
    startup_cancelled: Arc<AtomicBool>,
}

impl CaptureFirstPreparation {
    fn prepare(&self) -> BoxFuture<'static, Result<Arc<dyn PreparedTranscription>, BackendError>> {
        let engine = Arc::clone(&self.engine);
        let session_id = self.session_id;
        let context = Arc::clone(&self.context);
        let result = Arc::clone(&self.result);
        Box::pin(async move {
            result
                .get_or_init(|| engine.prepare(session_id, context))
                .await
                .clone()
        })
    }
}

impl PreparedTranscription for CaptureFirstPreparation {
    fn cancel_start(&self) {
        self.startup_cancelled.store(true, Ordering::Release);
        if let Some(Ok(prepared)) = self.result.get() {
            prepared.cancel_start();
        }
    }

    fn start(
        &self,
        partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        let ready = self.prepare();
        let startup_cancelled = Arc::clone(&self.startup_cancelled);
        Box::pin(async move {
            if startup_cancelled.load(Ordering::Acquire) {
                return Err(cancelled_error("dictation cancelled before provider preparation"));
            }
            let prepared = ready.await?;
            if startup_cancelled.load(Ordering::Acquire) {
                prepared.cancel_start();
                return Err(cancelled_error("dictation cancelled during provider preparation"));
            }
            prepared.start(partials).await
        })
    }
}

struct PipelineSession {
    context: RwLock<Arc<DictationContext>>,
    cancelled: AtomicBool,
    finishing: AtomicBool,
    transcription_finished: AtomicBool,
    transcription_cancelled: AtomicBool,
    polishing: AtomicBool,
    polisher_cancelled: AtomicBool,
    recording_fault: Mutex<Option<BackendError>>,
    retain_failed_recording: AtomicBool,
    resources: Mutex<PipelineResources>,
}

type RecordingStop = Shared<BoxFuture<'static, Result<(), BackendError>>>;

// Early stop, finalization and cancellation must join the same native close.
struct PipelineRecording {
    recording: Option<Box<dyn ActiveRecording>>,
    archive: Option<Arc<dyn RecordingArchive>>,
    stopped: Option<RecordingStop>,
}

impl PipelineRecording {
    fn new(recording: Box<dyn ActiveRecording>) -> Self {
        Self {
            archive: recording.archive(),
            recording: Some(recording),
            stopped: None,
        }
    }

    fn archive(&self) -> Option<Arc<dyn RecordingArchive>> {
        self.archive.clone()
    }

    fn stop_recording(&mut self) -> RecordingStop {
        self.stopped
            .get_or_insert_with(|| {
                self.recording
                    .take()
                    .expect("pipeline recording is available until stop begins")
                    .stop()
                    .shared()
            })
            .clone()
    }

    fn stop(mut self) -> RecordingStop {
        self.stop_recording()
    }
}

#[derive(Default)]
struct PipelineResources {
    recording: Option<PipelineRecording>,
    stop_recording_requested: bool,
    transcription: Option<Arc<dyn TranscriptionSession>>,
    buffered: Option<Arc<BufferedTranscriptionSession>>,
    prepared: Option<Arc<dyn PreparedTranscription>>,
}

impl PipelineSession {
    fn new(context: Arc<DictationContext>) -> Self {
        Self {
            context: RwLock::new(context),
            cancelled: AtomicBool::new(false),
            finishing: AtomicBool::new(false),
            transcription_finished: AtomicBool::new(false),
            transcription_cancelled: AtomicBool::new(false),
            polishing: AtomicBool::new(false),
            polisher_cancelled: AtomicBool::new(false),
            recording_fault: Mutex::new(None),
            retain_failed_recording: AtomicBool::new(false),
            resources: Mutex::new(PipelineResources::default()),
        }
    }

    fn context(&self) -> Arc<DictationContext> {
        Arc::clone(&self.context.read().expect("pipeline context lock poisoned"))
    }

    fn update_context(&self, context: Arc<DictationContext>) -> Result<(), BackendError> {
        if self.finishing.load(Ordering::Acquire) || self.cancelled.load(Ordering::Acquire) {
            return Err(BackendError::new(
                BackendErrorCode::InvalidState,
                "dictation pipeline context can only change before finalization",
            ));
        }
        *self
            .context
            .write()
            .expect("pipeline context lock poisoned") = context;
        Ok(())
    }
}

impl PipelineDictationEngine {
    pub fn new(
        recorder: Arc<dyn AudioRecorder>,
        transcription: Arc<dyn TranscriptionEngine>,
        polisher: Arc<dyn TextPolisher>,
    ) -> Self {
        Self {
            recorder,
            transcription,
            polisher,
            polish_failure_policy: PolishFailurePolicy::UseRawText,
            local_startup_spawner: None,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            pending_captures: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Once capture is running, local model loading must not hold the public
    /// session in Starting: Stop must release the microphone before inference is ready.
    /// Cloud routes and stable (record-first) mode keep their existing behavior.
    pub fn with_local_startup_spawner(mut self, spawner: Arc<dyn crate::TaskSpawner>) -> Self {
        self.local_startup_spawner = Some(spawner);
        self
    }

    pub fn with_polish_failure_policy(mut self, policy: PolishFailurePolicy) -> Self {
        self.polish_failure_policy = policy;
        self
    }
}

impl DictationEngine for PipelineDictationEngine {
    fn arm_audio_capture(
        &self,
        request: CaptureStartRequest,
    ) -> Result<Box<dyn PendingAudioCapture>, BackendError> {
        self.recorder.arm_capture(request)
    }

    fn start_with_audio_capture(
        &self,
        session_id: SessionId,
        context: Arc<DictationContext>,
        progress: Arc<dyn EngineProgressSink>,
        capture: Box<dyn PendingAudioCapture>,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let generation = context.recording.capture_generation;
        let external_audio =
            context.audio_source == crate::dictation_context::DictationAudioSource::External;
        let pending_captures = Arc::clone(&self.pending_captures);
        let start = self.start(session_id, context, progress);
        Box::pin(async move {
            if external_audio {
                let _ = capture.discard().await;
                return start.await;
            }
            let Some(generation) = generation else {
                let _ = capture.discard().await;
                return Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    "provisional capture is missing its physical generation",
                ));
            };
            let replaced = pending_captures
                .lock()
                .expect("pending capture lock poisoned")
                .insert(generation, capture);
            if let Some(replaced) = replaced {
                let _ = replaced.discard().await;
                return Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "a provisional capture already owns this physical generation",
                ));
            }
            let result = start.await;
            if result.is_err() {
                let _ = discard_pending_capture(&pending_captures, generation).await;
            }
            result
        })
    }

    fn start(
        &self,
        session_id: SessionId,
        context: Arc<DictationContext>,
        progress: Arc<dyn EngineProgressSink>,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let recorder = Arc::clone(&self.recorder);
        let transcription_engine = Arc::clone(&self.transcription);
        let sessions = Arc::clone(&self.sessions);
        let pending_captures = Arc::clone(&self.pending_captures);
        let local_startup_spawner = self.local_startup_spawner.clone().filter(|_| {
            crate::experimental_asr::ExperimentalAsrModel::from_provider(&context.asr.provider_type)
                .is_some()
        });
        Box::pin(async move {
            let session = Arc::new(PipelineSession::new(Arc::clone(&context)));
            {
                let mut active = sessions.lock().expect("pipeline session lock poisoned");
                match active.entry(session_id) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(Arc::clone(&session));
                    }
                    std::collections::hash_map::Entry::Occupied(_) => {
                        return Err(BackendError::new(
                            BackendErrorCode::Busy,
                            "dictation pipeline session already exists",
                        ));
                    }
                }
            }

            let preparation = Arc::new(CaptureFirstPreparation {
                engine: transcription_engine,
                session_id,
                context: Arc::clone(&context),
                result: Arc::new(tokio::sync::OnceCell::new()),
                startup_cancelled: Arc::new(AtomicBool::new(false)),
            });
            let prepared: Arc<dyn PreparedTranscription> = preparation.clone();
            if session.cancelled.load(Ordering::Acquire) {
                remove_session(&sessions, session_id, &session);
                return Err(cancelled_error(
                    "dictation cancelled while preparing the provider",
                ));
            }
            let stable = context.recording.transcribe_after_stop;
            let has_local_fallback = context.asr_fallback.is_some();
            let transcript_partials: Arc<dyn TextStreamSink> = if stable {
                Arc::new(DiscardTextStream)
            } else {
                Arc::new(TranscriptProgressForwarder {
                    session_id,
                    progress: Arc::clone(&progress),
                })
            };
            let recording_progress: Arc<dyn RecordingProgressSink> =
                Arc::new(RecordingProgressForwarder {
                    session_id,
                    session: Arc::downgrade(&session),
                    progress: Arc::clone(&progress),
                });
            let buffered = Arc::new(BufferedTranscriptionSession::new(
                prepared,
                transcript_partials,
                Arc::clone(&recording_progress),
            ));
            let registered = {
                let mut resources = session
                    .resources
                    .lock()
                    .expect("pipeline resource lock poisoned");
                if session.cancelled.load(Ordering::Acquire) {
                    false
                } else {
                    let transcription: Arc<dyn TranscriptionSession> = buffered.clone();
                    resources.transcription = Some(transcription);
                    resources.buffered = Some(Arc::clone(&buffered));
                    resources.prepared = Some(buffered.prepared());
                    true
                }
            };
            if !registered {
                let _ = buffered.cancel().await;
                remove_session(&sessions, session_id, &session);
                return Err(cancelled_error(
                    "dictation cancelled before the recorder started",
                ));
            }

            let audio_consumer: Arc<dyn AudioConsumer> = buffered.clone();
            let pending = context.recording.capture_generation.and_then(|generation| {
                pending_captures
                    .lock()
                    .expect("pending capture lock poisoned")
                    .remove(&generation)
            });
            let pending = if context.audio_source
                == crate::dictation_context::DictationAudioSource::External
            {
                if let Some(capture) = pending {
                    let _ = capture.discard().await;
                }
                None
            } else {
                pending
            };
            let recording = match pending {
                Some(capture) => {
                    capture
                        .commit(
                            session_id,
                            Arc::clone(&context),
                            Arc::clone(&audio_consumer),
                            Arc::clone(&recording_progress),
                        )
                        .await
                }
                None => {
                    recorder
                        .start(session_id, context, audio_consumer, recording_progress)
                        .await
                }
            };
            let recording = match recording {
                Ok(recording) => recording,
                Err(error) => {
                    let _ = cancel_transcription_once(&session, Arc::clone(&buffered)).await;
                    remove_session(&sessions, session_id, &session);
                    return Err(error);
                }
            };

            let mut recording = Some(PipelineRecording::new(recording));
            let stopping = {
                let mut resources = session
                    .resources
                    .lock()
                    .expect("pipeline resource lock poisoned");
                if !session.cancelled.load(Ordering::Acquire) {
                    resources.recording = recording.take();
                }
                if resources.stop_recording_requested {
                    resources
                        .recording
                        .as_mut()
                        .map(PipelineRecording::stop_recording)
                } else {
                    None
                }
            };
            if let Some(recording) = recording {
                let stop_result = recording.stop().await;
                let cancel_result =
                    cancel_transcription_once(&session, Arc::clone(&buffered)).await;
                remove_session(&sessions, session_id, &session);
                stop_result?;
                cancel_result?;
                return Err(cancelled_error(
                    "dictation cancelled while the recorder was starting",
                ));
            }
            // No provider preparation, configuration I/O or network work may
            // delay opening/promoting the microphone. The existing bounded
            // transcription buffer retains the captured prefix during prepare.
            let preparation_result = async {
                progress.publish(session_id, EngineProgress::CaptureReady)?;
                if let Some(stopping) = stopping {
                    // finish() retains the archive and reports any native stop failure.
                    let _ = stopping.await;
                }
                preparation.prepare().await
            }
            .await;
            if preparation_result.is_err() || session.cancelled.load(Ordering::Acquire) {
                let recording = session
                    .resources
                    .lock()
                    .expect("pipeline resource lock poisoned")
                    .recording
                    .take();
                if let Some(recording) = recording {
                    let _ = recording.stop().await;
                }
                let _ = cancel_transcription_once(&session, Arc::clone(&buffered)).await;
                remove_session(&sessions, session_id, &session);
                return Err(if session.cancelled.load(Ordering::Acquire) {
                    cancelled_error("dictation cancelled while preparing the provider")
                } else {
                    preparation_result.err().expect("preparation failed")
                });
            }
            if let Some(spawner) = local_startup_spawner.filter(|_| !stable) {
                let attaching = buffered.attach();
                let progress = Arc::clone(&buffered.inner.progress);
                let session = Arc::clone(&session);
                spawner.spawn(Box::pin(async move {
                    if let Err(error) = attaching.await {
                        if !session.cancelled.load(Ordering::Acquire)
                            && !session.finishing.load(Ordering::Acquire)
                        {
                            let _ = progress.publish(crate::ports::RecordingEvent::Fatal(error));
                        }
                    }
                }));
            } else if !stable {
                if let Err(error) = buffered.attach().await {
                    // Keep capturing for the local replay; the buffer retains the cloud error.
                    if has_local_fallback && !session.cancelled.load(Ordering::Acquire) {
                        log::warn!(
                            "[dictation] cloud ASR startup failed; keeping local fallback: {error}"
                        );
                    } else {
                        let recording = session
                            .resources
                            .lock()
                            .expect("pipeline resource lock poisoned")
                            .recording
                            .take();
                        if let Some(recording) = recording {
                            let _ = recording.stop().await;
                        }
                        let _ = cancel_transcription_once(&session, Arc::clone(&buffered)).await;
                        remove_session(&sessions, session_id, &session);
                        return Err(error);
                    }
                }
            }
            if session.cancelled.load(Ordering::Acquire) {
                let recording = session
                    .resources
                    .lock()
                    .expect("pipeline resource lock poisoned")
                    .recording
                    .take();
                if let Some(recording) = recording {
                    let _ = recording.stop().await;
                }
                let _ = cancel_transcription_once(&session, Arc::clone(&buffered)).await;
                remove_session(&sessions, session_id, &session);
                return Err(cancelled_error("dictation cancelled while starting"));
            }
            Ok(())
        })
    }

    fn stop_recording(
        &self,
        session_id: SessionId,
    ) -> BoxFuture<'static, Result<bool, BackendError>> {
        let session = self
            .sessions
            .lock()
            .expect("pipeline session lock poisoned")
            .get(&session_id)
            .cloned();
        let Some(session) = session else {
            return Box::pin(async { Ok(false) });
        };
        let stopping = {
            let mut resources = session
                .resources
                .lock()
                .expect("pipeline resource lock poisoned");
            resources.stop_recording_requested = true;
            resources
                .recording
                .as_mut()
                .map(PipelineRecording::stop_recording)
        };
        Box::pin(async move {
            if let Some(stopping) = stopping {
                stopping.await?;
            }
            Ok(true)
        })
    }

    fn start_transcription(
        &self,
        session_id: SessionId,
        context: Arc<DictationContext>,
        partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        self.transcription.start(session_id, context, partials)
    }

    fn prepare_transcription(
        self: Arc<Self>,
        session_id: SessionId,
        context: Arc<DictationContext>,
    ) -> BoxFuture<'static, Result<Arc<dyn PreparedTranscription>, BackendError>> {
        Arc::clone(&self.transcription).prepare(session_id, context)
    }

    fn start_voice_capture(
        &self,
        session_id: SessionId,
        context: Arc<DictationContext>,
        partials: Arc<dyn TextStreamSink>,
        progress: Arc<dyn RecordingProgressSink>,
        cancel: crate::CancellationToken,
    ) -> BoxFuture<'static, Result<VoiceCapture, BackendError>> {
        let recorder = Arc::clone(&self.recorder);
        let transcription_engine = Arc::clone(&self.transcription);
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error(
                    "voice capture cancelled before recorder startup",
                ));
            }
            let prepared = transcription_engine
                .prepare(session_id, Arc::clone(&context))
                .await?;
            if cancel.is_cancelled() {
                return Err(cancelled_error(
                    "voice capture cancelled while preparing the provider",
                ));
            }
            let stable = context.recording.transcribe_after_stop;
            let partials = if stable {
                Arc::new(DiscardTextStream) as Arc<dyn TextStreamSink>
            } else {
                partials
            };
            let buffered = Arc::new(BufferedTranscriptionSession::new(
                prepared,
                partials,
                Arc::clone(&progress),
            ));
            let consumer: Arc<dyn AudioConsumer> = buffered.clone();
            let recording = recorder
                .start(session_id, context, consumer, progress)
                .await?;
            let transcription: Arc<dyn TranscriptionSession> = buffered.clone();
            if cancel.is_cancelled() {
                let (stop_result, cancel_result) =
                    futures_util::future::join(recording.stop(), transcription.cancel()).await;
                stop_result?;
                cancel_result?;
                return Err(cancelled_error(
                    "voice capture cancelled while recorder was starting",
                ));
            }
            if !stable {
                let attaching = buffered.attach();
                tokio::pin!(attaching);
                tokio::select! {
                    result = &mut attaching => {
                        if let Err(error) = result {
                            let (stop_result, _) = futures_util::future::join(
                                recording.stop(),
                                transcription.cancel(),
                            ).await;
                            let _ = stop_result;
                            return Err(error);
                        }
                    }
                    _ = cancel.cancelled() => {
                        let (stop_result, cancel_result, _) = tokio::join!(
                            recording.stop(),
                            transcription.cancel(),
                            &mut attaching,
                        );
                        stop_result?;
                        cancel_result?;
                        return Err(cancelled_error(
                            "voice capture cancelled while ASR was starting",
                        ));
                    }
                }
            }
            if cancel.is_cancelled() {
                let (stop_result, cancel_result) =
                    futures_util::future::join(recording.stop(), transcription.cancel()).await;
                stop_result?;
                cancel_result?;
                return Err(cancelled_error("voice capture cancelled while starting"));
            }
            Ok(VoiceCapture {
                recording,
                transcription,
            })
        })
    }

    fn start_audio_capture(
        &self,
        session_id: SessionId,
        context: Arc<DictationContext>,
        progress: Arc<dyn RecordingProgressSink>,
        cancel: crate::CancellationToken,
    ) -> BoxFuture<'static, Result<AudioCapture, BackendError>> {
        let recorder = Arc::clone(&self.recorder);
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(cancelled_error(
                    "voice capture cancelled before recorder startup",
                ));
            }
            let pcm = Arc::new(CapturedPcm::default());
            let consumer: Arc<dyn AudioConsumer> = pcm.clone();
            let recording = recorder
                .start(session_id, context, consumer, progress)
                .await?;
            if cancel.is_cancelled() {
                let _ = recording.stop().await;
                return Err(cancelled_error(
                    "voice capture cancelled while recorder was starting",
                ));
            }
            Ok(AudioCapture { recording, pcm })
        })
    }

    fn finish(
        &self,
        session_id: SessionId,
        progress: Arc<dyn EngineProgressSink>,
    ) -> BoxFuture<'static, Result<EngineResult, EngineFailure>> {
        let sessions = Arc::clone(&self.sessions);
        let polisher = Arc::clone(&self.polisher);
        let transcription_engine = Arc::clone(&self.transcription);
        let policy = self.polish_failure_policy;
        Box::pin(async move {
            let session = find_session(&sessions, session_id)?;
            if session.finishing.swap(true, Ordering::AcqRel) {
                return Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "dictation pipeline is already finishing",
                )
                .into());
            }
            if session.cancelled.load(Ordering::Acquire) {
                remove_session(&sessions, session_id, &session);
                return Err(cancelled_error("dictation was cancelled before finishing").into());
            }
            let context = session.context();

            let (recording, transcription, prepared, buffered) = {
                let mut resources = session
                    .resources
                    .lock()
                    .expect("pipeline resource lock poisoned");
                (
                    resources.recording.take(),
                    resources.transcription.clone(),
                    resources.prepared.clone(),
                    resources.buffered.clone(),
                )
            };
            let recording = recording.ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::InvalidState,
                    "dictation recorder has not started",
                )
            })?;
            let transcription = transcription.ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::InvalidState,
                    "transcription session has not started",
                )
            })?;

            let archive = recording.archive();
            let mut has_audio_recording = archive.as_ref().map(|archive| archive.is_available());
            if let Err(error) = recording.stop().await {
                // 录音设备中途掉线（蓝牙麦欠载/节点被挂起时报 "Device disconnected"）
                // 不应丢掉已经流进 ASR 的内容：这里降级为警告继续转写，
                // 由后续「未收到有效音频」守卫决定是否真的没有可识别内容。
                log::warn!(
                    "[dictation] recorder stop failed; transcribing the captured audio anyway: {error}"
                );
            }
            // Freeze only after stop() has joined the native tail callbacks. This
            // replay source is never exposed as a historical recording archive.
            let replay_pcm = match buffered
                .as_ref()
                .map(|buffer| buffer.take_replay_pcm())
                .transpose()
            {
                Ok(pcm) => pcm.unwrap_or_else(|| Arc::new(Vec::new())),
                Err(error) => {
                    let _ = cancel_transcription_once(&session, transcription).await;
                    remove_session(&sessions, session_id, &session);
                    return Err(EngineFailure::new(error, EngineFailureStage::Transcribing));
                }
            };
            if context.output_target == DictationOutputTarget::ForegroundApp
                && context.pipeline_mode == crate::shared_types::PipelineMode::Traditional {
                if let Some(pcm) = crate::recovery::RecoveryPcm::new(Arc::clone(&replay_pcm)) {
                    // This never changes the archive preference or writes audio to disk.
                    progress.publish(session_id, EngineProgress::RecoveryAudio(pcm))?;
                }
            }
            if context.output_target == crate::dictation_context::DictationOutputTarget::QuickNote {
                if let Some(archive) = archive.as_ref() {
                    if let Err(error) = archive.promote_to_quick_note().await {
                        log::error!(
                            "[quick-note] failed to move the archive into permanent storage: {error}"
                        );
                    }
                }
            } else if context.recording.archive_successful_recording {
                if let Some(archive) = archive.as_ref() {
                    if let Err(error) = archive.demote_to_ordinary_recording().await {
                        log::warn!(
                            "[recording] failed to move retained debug archive to ordinary storage: {error}"
                        );
                    }
                }
            }
            if session.cancelled.load(Ordering::Acquire) {
                let _ = cancel_transcription_once(&session, transcription).await;
                remove_session(&sessions, session_id, &session);
                return Err(cancelled_error(
                    "dictation was cancelled before transcription finished",
                )
                .into());
            }

            publish_progress(
                &session,
                session_id,
                &progress,
                EngineProgress::Stage(EngineStage::Transcribing),
            )?;
            let asr_started = std::time::Instant::now();
            let mut asr_call_label = transcription.asr_call_label();
            // With a local fallback configured, the local model stands by on
            // the same recording in case the cloud is slow or fails.
            let automatic_replay = !context.uses_single_prompt_contract();
            let standby =
                (automatic_replay && context.asr_fallback.is_some() && !replay_pcm.is_empty())
                    .then(|| {
                        LocalStandby::new(
                            Arc::clone(&transcription_engine),
                            Arc::clone(&context),
                            Arc::clone(&session),
                            session_id,
                            Arc::clone(&replay_pcm),
                        )
                    });
            let race = match standby {
                Some(standby) => {
                    race_cloud_with_local_standby(transcription.finish(), standby).await
                }
                None => AsrRace::Cloud {
                    result: transcription.finish().await,
                    standby: None,
                },
            };
            asr_call_label = transcription.asr_call_label().or(asr_call_label);
            for notification in transcription.take_progress_notifications() {
                publish_progress(
                    &session,
                    session_id,
                    &progress,
                    EngineProgress::Notification(notification),
                )?;
            }
            // Set when the cloud ASR failed or was too slow and the local
            // fallback produced the transcript: the network is most likely down
            // or weak, so polish is skipped.
            let mut local_fallback_used = false;
            // Set when the local standby simply answered first: the cloud may be
            // healthy, so polish still runs.
            let mut local_won_race = false;
            let mut transcript = match race {
                AsrRace::Local((transcript, label)) => {
                    log::info!(
                        "[dictation] local {} answered before cloud ASR {}; using the local transcript",
                        context.asr_fallback.as_ref().map_or("", |fallback| fallback.provider_type.as_str()),
                        context.asr.provider_type,
                    );
                    let _ = cancel_transcription_once(&session, Arc::clone(&transcription)).await;
                    asr_call_label = label;
                    local_won_race = true;
                    transcript
                }
                AsrRace::Cloud {
                    result: Ok(transcript),
                    standby,
                } => {
                    session
                        .transcription_finished
                        .store(true, Ordering::Release);
                    if transcript.text.trim().is_empty() {
                        if let Some(standby) = standby {
                            if let Some((local, label)) = standby.result().await {
                                log::warn!(
                                    "[dictation] cloud ASR returned an empty transcript; using the local fallback"
                                );
                                asr_call_label = label;
                                local_fallback_used = true;
                                local
                            } else {
                                transcript
                            }
                        } else {
                            transcript
                        }
                    } else {
                        if let Some(standby) = standby {
                            standby.abandon().await;
                        }
                        transcript
                    }
                }
                AsrRace::Cloud {
                    result: Err(first_error),
                    standby,
                } => {
                    let cancelled = session.cancelled.load(Ordering::Acquire);
                    let prepared = prepared.ok_or_else(|| {
                        BackendError::new(
                            BackendErrorCode::Internal,
                            "transcription provider preparation is unavailable",
                        )
                    })?;
                    // The recording is replayed for a cloud retry (retryable
                    // errors only).
                    let retry_pcm = (automatic_replay
                        && !cancelled
                        && first_error.retryable
                        && !replay_pcm.is_empty())
                    .then(|| Arc::clone(&replay_pcm));
                    let _ = cancel_transcription_once(&session, Arc::clone(&transcription)).await;
                    // Local first, on any cloud error — an expired key or
                    // exhausted quota is as much a reason to go local as a dead
                    // network, and on a weak or absent network the cloud retry
                    // would only add its backoff and timeouts before failing.
                    let local = match standby {
                        Some(standby) if !cancelled => {
                            log::warn!(
                                "[dictation] cloud ASR {} failed ({:?}: {}); using the local fallback",
                                context.asr.provider_type,
                                first_error.code,
                                first_error.message,
                            );
                            standby.result().await
                        }
                        Some(standby) => {
                            standby.abandon().await;
                            None
                        }
                        None => None,
                    };
                    if let Some((transcript, label)) = local {
                        asr_call_label = label;
                        local_fallback_used = true;
                        transcript
                    } else {
                        match retry_pcm {
                            Some(pcm) => match retry_transcription(
                                prepared,
                                Arc::clone(&session),
                                session_id,
                                Arc::clone(&progress),
                                pcm,
                                CLOUD_RETRY,
                            )
                            .await
                            {
                                Ok((transcript, label)) => {
                                    asr_call_label = label;
                                    transcript
                                }
                                Err((error, label)) => {
                                    asr_call_label = label.or(asr_call_label);
                                    demote_failed_archive(
                                        archive.as_ref(),
                                        context.output_target,
                                        &mut has_audio_recording,
                                    )
                                    .await;
                                    remove_session(&sessions, session_id, &session);
                                    let mut failure =
                                        EngineFailure::new(error, EngineFailureStage::Transcribing);
                                    failure.asr_ms = Some(asr_started.elapsed().as_millis() as u64);
                                    failure.has_audio_recording = has_audio_recording;
                                    failure.asr_call_label = asr_call_label;
                                    return Err(failure);
                                }
                            },
                            None => {
                                demote_failed_archive(
                                    archive.as_ref(),
                                    context.output_target,
                                    &mut has_audio_recording,
                                )
                                .await;
                                remove_session(&sessions, session_id, &session);
                                let error = if cancelled {
                                    cancelled_error(
                                        "dictation was cancelled while transcription was finishing",
                                    )
                                } else {
                                    first_error
                                };
                                let mut failure =
                                    EngineFailure::new(error, EngineFailureStage::Transcribing);
                                failure.asr_ms = Some(asr_started.elapsed().as_millis() as u64);
                                failure.has_audio_recording = has_audio_recording;
                                failure.asr_call_label = asr_call_label;
                                return Err(failure);
                            }
                        }
                    }
                }
            };
            let asr_elapsed_ms = asr_started.elapsed().as_millis() as u64;
            let asr_ms = Some(asr_elapsed_ms);
            // 「听写很慢」时要能一句话看出慢在 ASR 还是慢在润色。
            log::info!(
                "[asr] session_id={} provider={} label={:?} elapsed_ms={} chars={}",
                session_id,
                context.asr.provider_type,
                asr_call_label,
                asr_elapsed_ms,
                transcript.text.chars().count(),
            );
            if session.cancelled.load(Ordering::Acquire) {
                if !context.recording.archive_successful_recording {
                    discard_ephemeral_archive(archive.as_ref(), &mut has_audio_recording).await;
                }
                remove_session(&sessions, session_id, &session);
                return Err(cancelled_error(
                    "dictation was cancelled after transcription finished",
                )
                .into());
            }
            if let Some(commands) = context.voice_activation.as_ref() {
                transcript.text = commands.clean(&transcript.text);
            }
            let original_asr_text = transcript.text.clone();
            transcript.text = crate::correction::apply_correction_rules(
                &transcript.text,
                &context.correction_rules,
            );
            log::info!(
                "[asr-diagnostics] session_id={} asr_chars={} asr_hash={} asr_near_duplicates={} corrected_chars={} corrected_hash={} corrected_near_duplicates={}",
                session_id,
                original_asr_text.chars().count(),
                crate::output_cleaning::privacy_text_hash(&original_asr_text),
                crate::output_cleaning::find_adjacent_near_duplicates(&original_asr_text).len(),
                transcript.text.chars().count(),
                crate::output_cleaning::privacy_text_hash(&transcript.text),
                crate::output_cleaning::find_adjacent_near_duplicates(&transcript.text).len(),
            );
            let asr_transcript =
                (transcript.text != original_asr_text).then_some(original_asr_text);
            if !context.recording.archive_successful_recording {
                if transcript.text.trim().is_empty() {
                    demote_failed_archive(
                        archive.as_ref(),
                        context.output_target,
                        &mut has_audio_recording,
                    )
                    .await;
                } else {
                    discard_ephemeral_archive(archive.as_ref(), &mut has_audio_recording).await;
                }
            }
            publish_progress(
                &session,
                session_id,
                &progress,
                EngineProgress::TranscriptDelta(TranscriptDelta {
                    text: transcript.text.clone(),
                    offset: 0,
                    is_final: true,
                }),
            )?;
            // Issue #1032: short transcripts skip polish (user-configured threshold).
            let skips_polish_for_short_text = context.skips_polish_for_short_text(&transcript.text);
            // Optional polish may be skipped after fallback; an explicit translation is still required.
            let translation_active = context.polish.translation_active;
            let single_prompt = context.uses_single_prompt_contract();
            let uses_polisher = context.uses_llm_polisher()
                && !(context.voice_activation.is_some() && transcript.text.trim().is_empty())
                && !skips_polish_for_short_text
                && (single_prompt || !local_fallback_used || translation_active);
            log::info!(
                "[polish-diagnostics] session_id={} stage=decision uses_polisher={} short_text_skipped={} composition_input={} translation_active={} mode={:?}",
                session_id,
                uses_polisher,
                skips_polish_for_short_text,
                context.insertion.composition_input,
                translation_active,
                context.polish.mode,
            );
            // Local recognition makes polish optional: when it fails because
            // the network never answered, the raw transcript is the result.
            let local_asr_used = !single_prompt
                && (local_fallback_used
                    || local_won_race
                    || crate::dictation_context::is_local_asr_provider(&context.asr.provider_type));
            let (polish_output, polish_failed, polish_ms) = if uses_polisher {
                publish_progress(
                    &session,
                    session_id,
                    &progress,
                    EngineProgress::Stage(EngineStage::Polishing),
                )?;

                session.polishing.store(true, Ordering::Release);
                if session.cancelled.load(Ordering::Acquire) {
                    let _ = cancel_polisher_once(&session, &polisher, session_id).await;
                    remove_session(&sessions, session_id, &session);
                    return Err(cancelled_error(
                        "dictation was cancelled before polishing started",
                    )
                    .into());
                }
                let polish_partials: Arc<dyn TextStreamSink> = Arc::new(PolishProgressForwarder {
                    session_id,
                    progress: Arc::clone(&progress),
                });
                let polish_started = std::time::Instant::now();
                let output = if let Some(error) = context.deferred_llm_error.clone() {
                    Err(error)
                } else {
                    polisher
                        .polish(
                            session_id,
                            context,
                            transcript.text.clone(),
                            polish_partials,
                        )
                        .await
                };
                let result = match output {
                    Ok(text) => (text, false),
                    // Offline after local recognition: the raw transcript is the
                    // expected output. A rejected key or quota is still reported.
                    Err(error) if !single_prompt && can_fallback_to_raw(policy, &error) => (
                        crate::ports::PolishOutput::text(transcript.text.clone()),
                        !(local_asr_used && error.retryable && !translation_active),
                    ),
                    Err(error) => {
                        let polish_ms = Some(polish_started.elapsed().as_millis() as u64);
                        let cancelled = session.cancelled.load(Ordering::Acquire);
                        let _ = cancel_polisher_once(&session, &polisher, session_id).await;
                        remove_session(&sessions, session_id, &session);
                        let error = if cancelled {
                            cancelled_error("dictation was cancelled while polishing was running")
                        } else {
                            error
                        };
                        let mut failure = EngineFailure::new(error, EngineFailureStage::Polishing);
                        failure.raw_text = Some(transcript.text.clone());
                        failure.duration_ms = Some(transcript.duration_ms);
                        failure.asr_ms = asr_ms;
                        failure.polish_ms = polish_ms;
                        failure.has_audio_recording = has_audio_recording;
                        failure.asr_call_label = asr_call_label.clone();
                        return Err(failure);
                    }
                };
                let polish_ms = Some(polish_started.elapsed().as_millis() as u64);
                session.polishing.store(false, Ordering::Release);
                (result.0, result.1, polish_ms)
            } else {
                (
                    crate::ports::PolishOutput::text(transcript.text.clone()),
                    false,
                    None,
                )
            };
            if session.cancelled.load(Ordering::Acquire) {
                remove_session(&sessions, session_id, &session);
                return Err(
                    cancelled_error("dictation was cancelled after polishing finished").into(),
                );
            }
            // Untouched Raw is ASR passthrough: it never entered Polishing,
            // so emitting a polish event violates the real backend validator.
            // Its final text still travels in EngineResult for one-shot input.
            if uses_polisher {
                publish_progress(
                    &session,
                    session_id,
                    &progress,
                    EngineProgress::PolishDelta(PolishDelta {
                        text: polish_output.text.clone(),
                        offset: 0,
                        is_final: true,
                    }),
                )?;
            }

            if uses_polisher {
                let findings =
                    crate::output_cleaning::find_adjacent_near_duplicates(&polish_output.text);
                let finding_summary = findings
                    .iter()
                    .map(|finding| {
                        format!(
                            "{}x{}:{:.4}/{:.4}",
                            finding.left_chars,
                            finding.right_chars,
                            finding.similarity,
                            finding.length_adjusted_similarity
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                log::info!(
                    "[polish-diagnostics] session_id={} input_chars={} input_hash={} final_chars={} final_hash={} near_duplicate_count={} near_duplicates={} polish_failed={} provider={} model={}",
                    session_id,
                    transcript.text.chars().count(),
                    crate::output_cleaning::privacy_text_hash(&transcript.text),
                    polish_output.text.chars().count(),
                    crate::output_cleaning::privacy_text_hash(&polish_output.text),
                    findings.len(),
                    finding_summary,
                    polish_failed,
                    polish_output
                        .llm_call_label
                        .as_ref()
                        .map_or("", |label| label.provider.as_str()),
                    polish_output
                        .llm_call_label
                        .as_ref()
                        .map_or("", |label| label.model.as_str()),
                );
                if !findings.is_empty() {
                    log::warn!(
                        "[polish-diagnostics] adjacent near-duplicate output detected for session_id={} count={}",
                        session_id,
                        findings.len()
                    );
                }
            }

            remove_session(&sessions, session_id, &session);
            Ok(EngineResult {
                raw_text: transcript.text,
                asr_transcript,
                polished_text: polish_output.text,
                polish_source: polish_output.source_text,
                duration_ms: transcript.duration_ms,
                polish_failed,
                asr_ms,
                polish_ms,
                has_audio_recording,
                asr_call_label,
                llm_call_label: polish_output.llm_call_label,
            })
        })
    }

    fn update_context(
        &self,
        session_id: SessionId,
        context: Arc<DictationContext>,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let session = self
            .sessions
            .lock()
            .expect("pipeline session lock poisoned")
            .get(&session_id)
            .cloned();
        Box::pin(async move {
            let session = session.ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::InvalidState,
                    "dictation pipeline session is not active",
                )
            })?;
            session.update_context(context)
        })
    }

    fn feed_audio(&self, session_id: SessionId, pcm: &[u8]) -> Result<(), BackendError> {
        self.recorder.feed_pcm(session_id, pcm)
    }

    fn retain_failed_recording(&self, session_id: SessionId) -> Option<Arc<dyn RecordingArchive>> {
        let session = self
            .sessions
            .lock()
            .expect("pipeline session lock poisoned")
            .get(&session_id)
            .cloned()?;
        if session.context().output_target == DictationOutputTarget::CloudNote {
            return None;
        }
        session
            .retain_failed_recording
            .store(true, Ordering::Release);
        let resources = session
            .resources
            .lock()
            .expect("pipeline resource lock poisoned");
        resources
            .recording
            .as_ref()
            .and_then(PipelineRecording::archive)
    }

    fn cancel(&self, session_id: SessionId) -> BoxFuture<'static, Result<(), BackendError>> {
        let sessions = Arc::clone(&self.sessions);
        let polisher = Arc::clone(&self.polisher);
        let pending_captures = Arc::clone(&self.pending_captures);
        Box::pin(async move {
            let Some(session) = sessions
                .lock()
                .expect("pipeline session lock poisoned")
                .get(&session_id)
                .cloned()
            else {
                return Ok(());
            };
            if session.cancelled.swap(true, Ordering::AcqRel) {
                return Ok(());
            }
            let preserve_quick_note_archive = session.context().output_target
                == crate::dictation_context::DictationOutputTarget::QuickNote;
            let capture_generation = session.context().recording.capture_generation;

            let (recording, transcription, buffered) = {
                let mut resources = session
                    .resources
                    .lock()
                    .expect("pipeline resource lock poisoned");
                (
                    resources.recording.take(),
                    resources.transcription.clone(),
                    resources.buffered.take(),
                )
            };
            let mut first_error = None;
            if let Some(generation) = capture_generation {
                retain_first_error(
                    &mut first_error,
                    discard_pending_capture(&pending_captures, generation).await,
                );
            }
            if let Some(recording) = recording {
                let archive = recording.archive();
                retain_first_error(&mut first_error, recording.stop().await);
                if session.retain_failed_recording.load(Ordering::Acquire) {
                    let mut available = None;
                    demote_failed_archive(
                        archive.as_ref(),
                        session.context().output_target,
                        &mut available,
                    )
                    .await;
                } else if !preserve_quick_note_archive {
                    if let Some(archive) = archive {
                        retain_first_error(&mut first_error, archive.discard().await);
                    }
                }
            }
            if let Some(buffered) = buffered {
                retain_first_error(
                    &mut first_error,
                    buffered.cancel_without_waiting_for_start().await,
                );
            } else if let Some(transcription) = transcription {
                retain_first_error(
                    &mut first_error,
                    cancel_transcription_once(&session, transcription).await,
                );
            }
            if session.polishing.load(Ordering::Acquire) {
                retain_first_error(
                    &mut first_error,
                    cancel_polisher_once(&session, &polisher, session_id).await,
                );
            }
            remove_session(&sessions, session_id, &session);
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }
}

async fn discard_ephemeral_archive(
    archive: Option<&Arc<dyn RecordingArchive>>,
    has_audio_recording: &mut Option<bool>,
) {
    let Some(archive) = archive else {
        return;
    };
    if archive.is_available() {
        if let Err(error) = archive.discard().await {
            log::warn!("[recording] failed to discard ephemeral archive: {error}");
        }
    }
    *has_audio_recording = Some(archive.is_available());
}

async fn demote_failed_archive(
    archive: Option<&Arc<dyn RecordingArchive>>,
    output_target: DictationOutputTarget,
    has_audio_recording: &mut Option<bool>,
) {
    if output_target == DictationOutputTarget::CloudNote {
        discard_ephemeral_archive(archive, has_audio_recording).await;
        return;
    }
    if output_target == DictationOutputTarget::QuickNote {
        return;
    }
    let Some(archive) = archive else {
        return;
    };
    if archive.is_available() {
        if let Err(error) = archive.demote_to_ordinary_recording().await {
            log::warn!("[recording] failed to demote failed archive: {error}");
        }
    }
    *has_audio_recording = Some(archive.is_available());
}

fn find_session(
    sessions: &Arc<Mutex<HashMap<SessionId, Arc<PipelineSession>>>>,
    session_id: SessionId,
) -> Result<Arc<PipelineSession>, BackendError> {
    sessions
        .lock()
        .expect("pipeline session lock poisoned")
        .get(&session_id)
        .cloned()
        .ok_or_else(|| {
            BackendError::new(
                BackendErrorCode::InvalidState,
                "dictation pipeline session is not active",
            )
        })
}

async fn discard_pending_capture(
    pending_captures: &Arc<Mutex<HashMap<u64, Box<dyn PendingAudioCapture>>>>,
    generation: u64,
) -> Result<(), BackendError> {
    let capture = pending_captures
        .lock()
        .expect("pending capture lock poisoned")
        .remove(&generation);
    match capture {
        Some(capture) => capture.discard().await,
        None => Ok(()),
    }
}

fn remove_session(
    sessions: &Arc<Mutex<HashMap<SessionId, Arc<PipelineSession>>>>,
    session_id: SessionId,
    expected: &Arc<PipelineSession>,
) {
    let mut sessions = sessions.lock().expect("pipeline session lock poisoned");
    if sessions
        .get(&session_id)
        .is_some_and(|current| Arc::ptr_eq(current, expected))
    {
        sessions.remove(&session_id);
    }
}

/// How a recorded-audio replay is attempted: the cloud retry backs off and
/// tries twice.
#[derive(Clone, Copy)]
struct ReplayPlan {
    attempts: u64,
    backoff: bool,
}

const CLOUD_RETRY: ReplayPlan = ReplayPlan {
    attempts: 2,
    backoff: true,
};

type AsrAttempt = (
    crate::ports::TranscriptOutput,
    Option<crate::auxiliary::AsrCallLabel>,
);

/// The outcome of racing the cloud ASR against the local standby.
enum AsrRace {
    /// The cloud answered first (or the local model had nothing usable).
    /// `standby` is the local transcription still pending, if any, for the
    /// caller to use after a cloud error or to abandon.
    Cloud {
        result: Result<crate::ports::TranscriptOutput, BackendError>,
        standby: Option<LocalStandby>,
    },
    /// The local model finished first with a usable transcript.
    Local(AsrAttempt),
}

/// Runs the cloud ASR and the local standby side by side once recording has
/// stopped; whichever returns a transcript first is used. The cloud wins a tie,
/// and a failed local run leaves the cloud to finish on its own.
async fn race_cloud_with_local_standby(
    mut cloud: BoxFuture<'static, Result<crate::ports::TranscriptOutput, BackendError>>,
    mut standby: LocalStandby,
) -> AsrRace {
    tokio::select! {
        biased;
        result = &mut cloud => AsrRace::Cloud {
            result,
            standby: Some(standby),
        },
        local = &mut standby.run => match local {
            Some(local) => AsrRace::Local(local),
            None => AsrRace::Cloud {
                result: cloud.await,
                standby: None,
            },
        },
    }
}

/// The session's local fallback model transcribing the frozen recording,
/// outside the pipeline's registered resources so that it can run alongside
/// the cloud call. Yields None when there is no usable result — the caller then
/// carries on with the cloud's outcome, so a missing or broken local model never
/// replaces the error the user's provider actually gave.
struct LocalStandby {
    run: BoxFuture<'static, Option<AsrAttempt>>,
    /// The started local session until it finishes, so that an abandoned
    /// standby can still release its model.
    started: Arc<Mutex<Option<Arc<dyn TranscriptionSession>>>>,
}

impl LocalStandby {
    fn new(
        engine: Arc<dyn TranscriptionEngine>,
        context: Arc<DictationContext>,
        session: Arc<PipelineSession>,
        session_id: SessionId,
        pcm: Arc<Vec<u8>>,
    ) -> Self {
        let started: Arc<Mutex<Option<Arc<dyn TranscriptionSession>>>> = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&started);
        let run = Box::pin(async move {
            let transcribe = async {
                let fallback = context.asr_fallback.clone()?;
                let mut local = (*context).clone();
                local.asr = fallback;
                local.asr_fallback = None;
                let prepared = match engine.prepare(session_id, Arc::new(local)).await {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        log::warn!(
                            "[dictation] local ASR standby unavailable: {}",
                            error.message
                        );
                        return None;
                    }
                };
                // Partials stay private: the cloud may still win.
                let transcription = match prepared.start(Arc::new(DiscardedTextStream)).await {
                    Ok(transcription) => transcription,
                    Err(error) => {
                        log::warn!(
                            "[dictation] local ASR standby failed to start: {}",
                            error.message
                        );
                        return None;
                    }
                };
                *slot.lock().expect("local standby lock poisoned") =
                    Some(Arc::clone(&transcription));
                let label = transcription.asr_call_label();
                transcription.consume_pcm_chunk(&pcm);
                let result = transcription.finish().await;
                slot.lock().expect("local standby lock poisoned").take();
                match result {
                    Ok(output) if output.text.trim().is_empty() => {
                        log::warn!("[dictation] local ASR standby returned an empty transcript");
                        None
                    }
                    Ok(output) => Some((output, label)),
                    Err(error) => {
                        log::warn!("[dictation] local ASR standby failed: {}", error.message);
                        None
                    }
                }
            };
            tokio::select! {
                result = transcribe => result,
                _ = wait_until_cancelled(&session) => {
                    let started = slot.lock().expect("local standby lock poisoned").take();
                    if let Some(transcription) = started {
                        let _ = transcription.cancel().await;
                    }
                    None
                }
            }
        });
        Self { run, started }
    }

    async fn result(self) -> Option<AsrAttempt> {
        self.run.await
    }

    /// Stops a standby whose result is no longer needed and releases its model.
    async fn abandon(self) {
        drop(self.run);
        let started = self
            .started
            .lock()
            .expect("local standby lock poisoned")
            .take();
        if let Some(transcription) = started {
            let _ = transcription.cancel().await;
        }
    }
}

async fn wait_until_cancelled(session: &PipelineSession) {
    while !session.cancelled.load(Ordering::Acquire) {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

struct DiscardedTextStream;

impl TextStreamSink for DiscardedTextStream {
    fn publish(&self, _chunk: TextStreamChunk) -> Result<(), BackendError> {
        Ok(())
    }
}

async fn retry_transcription(
    prepared: Arc<dyn PreparedTranscription>,
    session: Arc<PipelineSession>,
    session_id: SessionId,
    progress: Arc<dyn EngineProgressSink>,
    pcm: Arc<Vec<u8>>,
    plan: ReplayPlan,
) -> Result<
    (
        crate::ports::TranscriptOutput,
        Option<crate::auxiliary::AsrCallLabel>,
    ),
    (BackendError, Option<crate::auxiliary::AsrCallLabel>),
> {
    let mut last_label = None;
    for attempt in 1..=plan.attempts {
        if plan.backoff {
            if let Err(error) =
                cancellable_backoff(&session, std::time::Duration::from_millis(500 * attempt)).await
            {
                return Err((error, last_label));
            }
        }
        let partials: Arc<dyn TextStreamSink> = Arc::new(TranscriptProgressForwarder {
            session_id,
            progress: Arc::clone(&progress),
        });
        let transcription = match prepared.start(partials).await {
            Ok(transcription) => transcription,
            Err(_) if session.cancelled.load(Ordering::Acquire) => {
                return Err((
                    cancelled_error("dictation was cancelled while retry ASR was starting"),
                    last_label,
                ));
            }
            Err(error) if error.retryable && attempt < plan.attempts => continue,
            Err(error) => return Err((error, last_label)),
        };
        last_label = transcription.asr_call_label();
        let registered = {
            let mut resources = session
                .resources
                .lock()
                .expect("pipeline resource lock poisoned");
            // Cancellation may have removed the pipeline while the provider
            // was creating this retry. Publish the new resource and reset its
            // once-only flags under the same lock used by cancel(), so that
            // cancel either owns this retry or the late-start path cleans it.
            if session.cancelled.load(Ordering::Acquire) {
                false
            } else {
                session
                    .transcription_cancelled
                    .store(false, Ordering::Release);
                session
                    .transcription_finished
                    .store(false, Ordering::Release);
                resources.transcription = Some(Arc::clone(&transcription));
                resources.buffered = None;
                true
            }
        };
        if !registered {
            // The global once flag belongs to the previous attempt. This
            // unregistered resource must be cancelled directly, never fed.
            let _ = transcription.cancel().await;
            return Err((
                cancelled_error("dictation was cancelled while retry ASR was starting"),
                last_label,
            ));
        }
        if session.cancelled.load(Ordering::Acquire) {
            let _ = cancel_transcription_once(&session, transcription).await;
            return Err((
                cancelled_error("dictation was cancelled before retry audio replay"),
                last_label,
            ));
        }
        transcription.consume_pcm_chunk(&pcm);
        let transcription_result = transcription.finish().await;
        for notification in transcription.take_progress_notifications() {
            if let Err(error) = publish_progress(
                &session,
                session_id,
                &progress,
                EngineProgress::Notification(notification),
            ) {
                return Err((error, last_label));
            }
        }
        match transcription_result {
            Ok(output) => {
                session
                    .transcription_finished
                    .store(true, Ordering::Release);
                return Ok((output, last_label));
            }
            Err(error) => {
                let _ = cancel_transcription_once(&session, transcription).await;
                if !error.retryable || attempt == plan.attempts {
                    return Err((error, last_label));
                }
            }
        }
    }
    unreachable!("retry loop always returns")
}

async fn cancellable_backoff(
    session: &PipelineSession,
    duration: std::time::Duration,
) -> Result<(), BackendError> {
    let deadline = tokio::time::Instant::now() + duration;
    loop {
        if session.cancelled.load(Ordering::Acquire) {
            return Err(cancelled_error(
                "dictation was cancelled during ASR retry backoff",
            ));
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        tokio::time::sleep(remaining.min(std::time::Duration::from_millis(25))).await;
    }
}

async fn cancel_transcription_once<T>(
    session: &Arc<PipelineSession>,
    transcription: Arc<T>,
) -> Result<(), BackendError>
where
    T: TranscriptionSession + ?Sized,
{
    if session.transcription_finished.load(Ordering::Acquire)
        || session.transcription_cancelled.swap(true, Ordering::AcqRel)
    {
        return Ok(());
    }
    transcription.cancel().await
}

async fn cancel_polisher_once(
    session: &Arc<PipelineSession>,
    polisher: &Arc<dyn TextPolisher>,
    session_id: SessionId,
) -> Result<(), BackendError> {
    if session.polisher_cancelled.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    polisher.cancel(session_id).await
}

fn publish_progress(
    session: &Arc<PipelineSession>,
    session_id: SessionId,
    progress: &Arc<dyn EngineProgressSink>,
    event: EngineProgress,
) -> Result<(), BackendError> {
    if session.cancelled.load(Ordering::Acquire) {
        return Err(cancelled_error(
            "dictation progress arrived after cancellation",
        ));
    }
    progress.publish(session_id, event)
}

fn can_fallback_to_raw(policy: PolishFailurePolicy, error: &BackendError) -> bool {
    policy == PolishFailurePolicy::UseRawText
        && matches!(
            error.code,
            BackendErrorCode::Provider | BackendErrorCode::Unsupported
        )
}

fn cancelled_error(message: &'static str) -> BackendError {
    BackendError::new(BackendErrorCode::Cancelled, message)
}

fn retain_first_error(first_error: &mut Option<BackendError>, result: Result<(), BackendError>) {
    if first_error.is_none() {
        if let Err(error) = result {
            *first_error = Some(error);
        }
    }
}

pub(crate) fn buffered_transcription_session(
    prepared: Arc<dyn PreparedTranscription>,
    context: Arc<DictationContext>,
    partials: Arc<dyn TextStreamSink>,
    progress: Arc<dyn RecordingProgressSink>,
    task_spawner: Arc<dyn crate::TaskSpawner>,
) -> Arc<dyn TranscriptionSession> {
    let partials = if context.recording.transcribe_after_stop {
        Arc::new(DiscardTextStream) as Arc<dyn TextStreamSink>
    } else {
        partials
    };
    let buffered = Arc::new(BufferedTranscriptionSession::new(
        prepared, partials, progress,
    ));
    if !context.recording.transcribe_after_stop {
        buffered.attach_in_background(task_spawner);
    }
    buffered
}

struct BufferedTranscriptionSession {
    inner: Arc<BufferedTranscriptionInner>,
}

struct BufferedTranscriptionInner {
    prepared: Arc<dyn PreparedTranscription>,
    partials: Arc<dyn TextStreamSink>,
    progress: Arc<dyn RecordingProgressSink>,
    limit_notified: AtomicBool,
    has_nonzero_pcm: AtomicBool,
    limit_threshold_bytes: usize,
    state: Mutex<BufferedTranscriptionState>,
    replay: Mutex<SessionReplayPcm>,
}

#[derive(Default)]
struct SessionReplayPcm {
    pcm: Vec<u8>,
    closed: bool,
    overflowed: bool,
}

enum BufferedTranscriptionState {
    Buffering(Vec<u8>),
    Attaching {
        pcm: Vec<u8>,
        waiter: Arc<tokio::sync::Notify>,
    },
    Direct(Arc<dyn TranscriptionSession>),
    Failed(BackendError),
    Cancelled,
}

impl BufferedTranscriptionSession {
    fn new(
        prepared: Arc<dyn PreparedTranscription>,
        partials: Arc<dyn TextStreamSink>,
        progress: Arc<dyn RecordingProgressSink>,
    ) -> Self {
        Self::new_with_limit(
            prepared,
            partials,
            progress,
            BUFFERED_TRANSCRIPTION_STOP_THRESHOLD_BYTES,
        )
    }

    fn new_with_limit(
        prepared: Arc<dyn PreparedTranscription>,
        partials: Arc<dyn TextStreamSink>,
        progress: Arc<dyn RecordingProgressSink>,
        limit_threshold_bytes: usize,
    ) -> Self {
        Self {
            inner: Arc::new(BufferedTranscriptionInner {
                prepared,
                partials,
                progress,
                limit_notified: AtomicBool::new(false),
                has_nonzero_pcm: AtomicBool::new(false),
                limit_threshold_bytes,
                state: Mutex::new(BufferedTranscriptionState::Buffering(Vec::new())),
                replay: Mutex::new(SessionReplayPcm::default()),
            }),
        }
    }

    fn attach(&self) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        let waiter = Arc::new(tokio::sync::Notify::new());
        let start = {
            let mut state = self
                .inner
                .state
                .lock()
                .expect("buffered transcription lock poisoned");
            match &mut *state {
                BufferedTranscriptionState::Buffering(pcm) => {
                    let pcm = std::mem::take(pcm);
                    *state = BufferedTranscriptionState::Attaching {
                        pcm: Vec::new(),
                        waiter: Arc::clone(&waiter),
                    };
                    Some(pcm)
                }
                BufferedTranscriptionState::Direct(session) => {
                    let session = Arc::clone(session);
                    return Box::pin(async move { Ok(session) });
                }
                BufferedTranscriptionState::Failed(error) => {
                    let error = error.clone();
                    return Box::pin(async move { Err(error) });
                }
                BufferedTranscriptionState::Cancelled => {
                    return Box::pin(async {
                        Err(cancelled_error("transcription buffer was cancelled"))
                    });
                }
                BufferedTranscriptionState::Attaching { .. } => {
                    let waiter = match &*state {
                        BufferedTranscriptionState::Attaching { waiter, .. } => Arc::clone(waiter),
                        _ => unreachable!("buffer state changed while it was locked"),
                    };
                    let inner = Arc::clone(&self.inner);
                    return Box::pin(async move {
                        waiter.notified().await;
                        match &*inner
                            .state
                            .lock()
                            .expect("buffered transcription lock poisoned")
                        {
                            BufferedTranscriptionState::Direct(session) => Ok(Arc::clone(session)),
                            BufferedTranscriptionState::Failed(error) => Err(error.clone()),
                            BufferedTranscriptionState::Cancelled => {
                                Err(cancelled_error("transcription buffer was cancelled"))
                            }
                            BufferedTranscriptionState::Buffering(_)
                            | BufferedTranscriptionState::Attaching { .. } => {
                                Err(BackendError::new(
                                    BackendErrorCode::Internal,
                                    "transcription attachment did not settle",
                                ))
                            }
                        }
                    });
                }
            }
        };
        let inner = Arc::clone(&self.inner);
        Box::pin(async move {
            attach_buffered_transcription(inner, start.expect("buffer attach must start"), waiter)
                .await
        })
    }

    fn attach_in_background(&self, task_spawner: Arc<dyn crate::TaskSpawner>) {
        let attaching = self.attach();
        task_spawner.spawn(Box::pin(async move {
            if let Err(error) = attaching.await {
                log::warn!("provider-only transcription startup failed: {error}");
            }
        }));
    }

    fn prepared(&self) -> Arc<dyn PreparedTranscription> {
        Arc::clone(&self.inner.prepared)
    }

    fn downstream(&self) -> Option<Arc<dyn TranscriptionSession>> {
        match &*self
            .inner
            .state
            .lock()
            .expect("buffered transcription lock poisoned")
        {
            BufferedTranscriptionState::Direct(session) => Some(Arc::clone(session)),
            _ => None,
        }
    }
}

fn attach_buffered_transcription(
    inner: Arc<BufferedTranscriptionInner>,
    pcm: Vec<u8>,
    waiter: Arc<tokio::sync::Notify>,
) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
    Box::pin(async move {
        let _notify = NotifyOnDrop { waiter };
        if matches!(
            *inner
                .state
                .lock()
                .expect("buffered transcription lock poisoned"),
            BufferedTranscriptionState::Cancelled
        ) {
            return Err(cancelled_error(
                "transcription cancelled before provider startup",
            ));
        }
        let downstream = match inner.prepared.start(Arc::clone(&inner.partials)).await {
            Ok(session) => session,
            Err(error) => {
                let mut state = inner
                    .state
                    .lock()
                    .expect("buffered transcription lock poisoned");
                if matches!(*state, BufferedTranscriptionState::Cancelled) {
                    return Err(cancelled_error(
                        "transcription buffer was cancelled while ASR was starting",
                    ));
                }
                *state = BufferedTranscriptionState::Failed(error.clone());
                return Err(error);
            }
        };

        let mut first_chunk = Some(pcm);

        loop {
            let chunk = if let Some(chunk) = first_chunk.take().filter(|chunk| !chunk.is_empty()) {
                if matches!(
                    &*inner
                        .state
                        .lock()
                        .expect("buffered transcription lock poisoned"),
                    BufferedTranscriptionState::Cancelled
                ) {
                    Err(cancelled_error(
                        "transcription buffer was cancelled while ASR was starting",
                    ))
                } else {
                    Ok(chunk)
                }
            } else {
                let mut state = inner
                    .state
                    .lock()
                    .expect("buffered transcription lock poisoned");
                match &mut *state {
                    BufferedTranscriptionState::Attaching { pcm, .. } if pcm.is_empty() => {
                        *state = BufferedTranscriptionState::Direct(Arc::clone(&downstream));
                        return Ok(downstream);
                    }
                    BufferedTranscriptionState::Attaching { pcm, .. } => Ok(std::mem::take(pcm)),
                    BufferedTranscriptionState::Cancelled => Err(cancelled_error(
                        "transcription buffer was cancelled while ASR was starting",
                    )),
                    BufferedTranscriptionState::Failed(error) => Err(error.clone()),
                    BufferedTranscriptionState::Direct(session) => return Ok(Arc::clone(session)),
                    BufferedTranscriptionState::Buffering(_) => unreachable!(
                        "buffered transcription cannot return to buffering while attaching"
                    ),
                }
            };
            match chunk {
                Ok(chunk) => {
                    for chunk in chunk.chunks(BUFFERED_TRANSCRIPTION_FORWARD_CHUNK_BYTES) {
                        downstream.consume_pcm_chunk(chunk);
                    }
                }
                Err(error) => {
                    let _ = downstream.cancel().await;
                    return Err(error);
                }
            }
        }
    })
}

struct NotifyOnDrop {
    waiter: Arc<tokio::sync::Notify>,
}

impl Drop for NotifyOnDrop {
    fn drop(&mut self) {
        self.waiter.notify_waiters();
        self.waiter.notify_one();
    }
}

impl AudioConsumer for BufferedTranscriptionSession {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        let (downstream, limit_reached, overflow) = {
            let mut state = self
                .inner
                .state
                .lock()
                .expect("buffered transcription lock poisoned");
            if matches!(
                &*state,
                BufferedTranscriptionState::Failed(_) | BufferedTranscriptionState::Cancelled
            ) {
                return;
            }
            let mut replay = self.inner.replay.lock().expect("replay PCM lock poisoned");
            if replay.closed || replay.overflowed {
                return;
            }
            if pcm.len() > MAX_BUFFERED_TRANSCRIPTION_PCM_BYTES.saturating_sub(replay.pcm.len()) {
                replay.overflowed = true;
                replay.pcm = Vec::new();
                // Refuse the entire over-limit session, never return truncated speech.
                (None, false, true)
            } else {
                append_bounded_pcm(&mut replay.pcm, pcm);
                if pcm.iter().any(|byte| *byte != 0) {
                    self.inner.has_nonzero_pcm.store(true, Ordering::Release);
                }
                let limit = replay.pcm.len() >= self.inner.limit_threshold_bytes;
                match &mut *state {
                    BufferedTranscriptionState::Buffering(buffer)
                    | BufferedTranscriptionState::Attaching { pcm: buffer, .. } => {
                        append_bounded_pcm(buffer, pcm);
                        (None, limit, false)
                    }
                    BufferedTranscriptionState::Direct(session) => {
                        (Some(Arc::clone(session)), limit, false)
                    }
                    _ => unreachable!(),
                }
            }
        };
        if overflow {
            let _ = self
                .inner
                .progress
                .publish(crate::ports::RecordingEvent::Fatal(replay_limit_error()));
            return;
        }
        if let Some(downstream) = downstream {
            downstream.consume_pcm_chunk(pcm);
        }
        if limit_reached
            && self
                .inner
                .limit_notified
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            if let Err(error) = self
                .inner
                .progress
                .publish(crate::ports::RecordingEvent::LimitReached)
            {
                log::warn!("failed to request recording stop at PCM limit: {error}");
            }
        }
    }
}

fn append_bounded_pcm(buffer: &mut Vec<u8>, pcm: &[u8]) {
    let needed = buffer.len() + pcm.len();
    if needed > buffer.capacity() {
        let capacity = needed
            .max(buffer.capacity().max(4096).saturating_mul(2))
            .min(MAX_BUFFERED_TRANSCRIPTION_PCM_BYTES);
        buffer.reserve_exact(capacity - buffer.len());
    }
    buffer.extend_from_slice(pcm);
}

fn replay_limit_error() -> BackendError {
    BackendError::new(
        BackendErrorCode::InvalidArgument,
        "录音达到 5 分钟上限且设备未及时停止；本次未提交截断文字，请重新录音",
    )
}

impl TranscriptionSession for BufferedTranscriptionSession {
    fn asr_call_label(&self) -> Option<crate::auxiliary::AsrCallLabel> {
        self.downstream()
            .and_then(|session| session.asr_call_label())
    }

    fn take_progress_notifications(&self) -> Vec<crate::types::NotificationPayload> {
        self.downstream()
            .map_or_else(Vec::new, |session| session.take_progress_notifications())
    }

    fn finish(&self) -> BoxFuture<'static, Result<crate::ports::TranscriptOutput, BackendError>> {
        // Inspect after the caller stops capture. Cancellation remains independent
        // of audio validity, and quiet non-zero samples do not trip a speech threshold.
        if self
            .inner
            .replay
            .lock()
            .expect("replay PCM lock poisoned")
            .overflowed
        {
            return Box::pin(async { Err(replay_limit_error()) });
        }
        let terminal = matches!(
            &*self
                .inner
                .state
                .lock()
                .expect("buffered transcription lock poisoned"),
            BufferedTranscriptionState::Failed(_) | BufferedTranscriptionState::Cancelled
        );
        if !terminal && !self.inner.has_nonzero_pcm.load(Ordering::Acquire) {
            return Box::pin(async {
                Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    "未收到有效音频，请检查麦克风输入设备后重试",
                ))
            });
        }
        let attaching = self.attach();
        Box::pin(async move {
            let downstream = attaching.await?;
            downstream.finish().await
        })
    }

    fn cancel(&self) -> BoxFuture<'static, Result<(), BackendError>> {
        let (downstream, waiter) = self.take_cancel_state();
        Box::pin(async move {
            if let Some(waiter) = waiter {
                waiter.notified().await;
            }
            match downstream {
                Some(session) => session.cancel().await,
                None => Ok(()),
            }
        })
    }
}

impl BufferedTranscriptionSession {
    fn take_replay_pcm(&self) -> Result<Arc<Vec<u8>>, BackendError> {
        let mut replay = self.inner.replay.lock().expect("replay PCM lock poisoned");
        replay.closed = true;
        if replay.overflowed {
            return Err(replay_limit_error());
        }
        Ok(Arc::new(std::mem::take(&mut replay.pcm)))
    }

    fn take_cancel_state(
        &self,
    ) -> (
        Option<Arc<dyn TranscriptionSession>>,
        Option<Arc<tokio::sync::Notify>>,
    ) {
        let mut state = self
            .inner
            .state
            .lock()
            .expect("buffered transcription lock poisoned");
        {
            let mut replay = self.inner.replay.lock().expect("replay PCM lock poisoned");
            replay.closed = true;
            replay.pcm = Vec::new();
        }
        let waiter = match &*state {
            BufferedTranscriptionState::Attaching { waiter, .. } => Some(Arc::clone(waiter)),
            _ => None,
        };
        let startup_pending = matches!(
            &*state,
            BufferedTranscriptionState::Buffering(_) | BufferedTranscriptionState::Attaching { .. }
        );
        let downstream = match std::mem::replace(&mut *state, BufferedTranscriptionState::Cancelled)
        {
            BufferedTranscriptionState::Direct(session) => Some(session),
            _ => None,
        };
        drop(state);
        // Settled-session cleanup may precede replay from the same preparation.
        // Only an actual pending startup should receive a cancellation signal.
        if startup_pending {
            self.inner.prepared.cancel_start();
        }
        (downstream, waiter)
    }

    fn cancel_without_waiting_for_start(&self) -> BoxFuture<'static, Result<(), BackendError>> {
        let (downstream, _) = self.take_cancel_state();
        Box::pin(async move {
            match downstream {
                Some(session) => session.cancel().await,
                None => Ok(()),
            }
        })
    }
}

struct DiscardTextStream;

impl TextStreamSink for DiscardTextStream {
    fn publish(&self, _chunk: TextStreamChunk) -> Result<(), BackendError> {
        Ok(())
    }
}

struct RecordingProgressForwarder {
    session_id: SessionId,
    session: std::sync::Weak<PipelineSession>,
    progress: Arc<dyn EngineProgressSink>,
}

impl RecordingProgressSink for RecordingProgressForwarder {
    fn publish_level(&self, elapsed_ms: u64, level: f32) -> Result<(), BackendError> {
        self.progress.publish(
            self.session_id,
            EngineProgress::RecordingLevel {
                elapsed_ms,
                level: level.clamp(0.0, 1.0),
            },
        )
    }

    fn publish(&self, event: crate::ports::RecordingEvent) -> Result<(), BackendError> {
        match event {
            crate::ports::RecordingEvent::Level { elapsed_ms, level } => {
                self.publish_level(elapsed_ms, level)
            }
            crate::ports::RecordingEvent::LimitReached => self
                .progress
                .publish(self.session_id, EngineProgress::RecordingLimitReached),
            crate::ports::RecordingEvent::Fatal(error) => {
                if let Some(session) = self.session.upgrade() {
                    *session
                        .recording_fault
                        .lock()
                        .expect("recording fault lock poisoned") = Some(error.clone());
                }
                self.progress
                    .publish(self.session_id, EngineProgress::RecordingFault(error))
            }
        }
    }
}

struct TranscriptProgressForwarder {
    session_id: SessionId,
    progress: Arc<dyn EngineProgressSink>,
}

impl TextStreamSink for TranscriptProgressForwarder {
    fn publish(&self, chunk: TextStreamChunk) -> Result<(), BackendError> {
        // 流式转写每来一块就一条；它属于逐事件仪表，走 debug，
        // 否则一次长听写就能把 info 层刷满。
        log::debug!(
            "[transcript] partial emitted session={} offset={} chars={}",
            self.session_id,
            chunk.offset,
            chunk.text.chars().count(),
        );
        self.progress.publish(
            self.session_id,
            EngineProgress::TranscriptDelta(TranscriptDelta {
                text: chunk.text,
                offset: chunk.offset,
                is_final: false,
            }),
        )
    }
}

struct PolishProgressForwarder {
    session_id: SessionId,
    progress: Arc<dyn EngineProgressSink>,
}

impl TextStreamSink for PolishProgressForwarder {
    fn publish(&self, chunk: TextStreamChunk) -> Result<(), BackendError> {
        self.progress.publish(
            self.session_id,
            EngineProgress::PolishDelta(PolishDelta {
                text: chunk.text,
                offset: chunk.offset,
                is_final: false,
            }),
        )
    }
}

#[cfg(test)]
#[path = "dictation_engine_tests.rs"]
mod tests;
