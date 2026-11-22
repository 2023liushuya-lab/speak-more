mod cloud_note;
use futures_util::future::BoxFuture;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::activity::ActivityDay;
use crate::coding_agent::{
    normalize_coding_agent_executable, normalize_coding_agent_workdir,
    normalize_less_computer_permission_mode, resolve_coding_agent_model, CodingAgentProvider,
};
use crate::config::{BackendConfig, BackendDependencies, Clock, SystemClock, TaskSpawner};
use crate::correction::apply_correction_rules;
use crate::credentials::{
    ChannelKind, ChannelMutation, ChannelMutationResult, ChannelSummary, CredentialKey,
    CredentialStore, ProviderSlot, SecretValue,
};
use crate::dictation_context::{
    DictationAudioSource, DictationContext, DictationOutputTarget, DictationProviderInvocations,
    DictationStartOptions, DictationStopOptions,
};
use crate::domains::{LessComputerRunRequest, LessComputerRunResult};
use crate::errors::{BackendError, BackendErrorCode};
use crate::events::{
    BackendEventKind, BackendEventPublisher, EventBus, EventReplay, EventSubscription,
};
use crate::ports::{
    ActiveRecording, AudioConsumer, CaptureStartRequest, CapturedPcm, CommitTargetCapture, EditObservationSink,
    EngineFailureStage, EngineProgress, EngineProgressSink, EngineStage, HostAction,
    HostContextAdapter, InsertOutcome, PendingAudioCapture, StopTargetCapture, TextInserter, TextInsertionSession,
    TextStreamChunk, TextStreamSink, TranscriptionSession,
};
use crate::shared_types::{
    CredentialsStatus, PendingCorrection, UserPreferences, LEARNED_VOCAB_NOTE,
    MAX_PENDING_CORRECTIONS,
};
use crate::style_pack_store::sync_style_pack_preferences;
use crate::style_packs::StylePack;
use crate::types::{
    CorrectionRule, DictationPhase, DictationResult, DictationSession, DictationStateSnapshot,
    DictionaryEntry, HistoryChange, HistoryInsertStatus, HistorySource, PreferencesChange,
    SessionId, StylePackChange, TranscriptAccumulator, VocabPresetStore, VocabularyChange,
};
use crate::vocabulary::DictionaryStore;
use crate::{ActivityStore, CorrectionRuleStore, HistoryStore, PreferencesStore, StylePackStore};

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendSnapshot {
    pub running: bool,
    pub dictation: DictationStateSnapshot,
    #[serde(default)]
    pub vocabulary_revision: u64,
    #[serde(default)]
    pub history_revision: u64,
    #[serde(default)]
    pub style_pack_revision: u64,
    #[serde(default)]
    pub preferences_revision: u64,
    #[serde(default)]
    pub credentials: CredentialsStatus,
}

/// Session-bound translation picker. Working languages come from the frozen recording context.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationTranslationTarget {
    pub session_id: SessionId,
    pub target_language: String,
    pub working_languages: Vec<String>,
    pub mutable: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupSnapshot {
    pub contract_version: String,
    pub backend: BackendSnapshot,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum CliDispatchOutcome {
    DictationStarted(SessionId),
    DictationCompleted(DictationResult),
    QaToggled,
    DictationCancelled,
    Noop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationHotkeyEdge {
    Pressed {
        press_id: u64,
        at: std::time::Instant,
    },
    Released {
        press_id: u64,
        at: std::time::Instant,
    },
    Combined {
        press_id: u64,
        at: std::time::Instant,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LessComputerHotkeyAction {
    Start,
    Finish,
    Cancel,
    Noop,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DictationHotkeyDispatchOptions {
    pub start: DictationStartOptions,
    pub stop: DictationStopOptions,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DictationContextPurpose {
    Dictation,
    /// Selection Voice + Less Computer: respect `effective_pipeline_mode`, but
    /// skip resolving an unused LLM at capture time (intent/EditPlan/Agent run
    /// later). Replaces the old `AsrOnly` force-Traditional gate (#1119 B).
    AuxiliaryVoice,
    QaText,
    QaVoice,
}

struct DictationReservation {
    session_id: SessionId,
    resources: Arc<crate::voice_session::VoiceResourceHold>,
    inserter: Arc<dyn TextInserter>,
    host_context: Arc<dyn HostContextAdapter>,
    capture_generation: Option<u64>,
    pending_capture: Option<Box<dyn PendingAudioCapture>>,
}

struct StopRequestAbortGuard<'a> {
    backend: &'a OpenLessBackend,
    session_id: SessionId,
    armed: bool,
    rebound: bool,
    binding_in_progress: Arc<AtomicBool>,
}
impl Drop for StopRequestAbortGuard<'_> {
    fn drop(&mut self) {
        if !self.armed { return; }
        let owns_claim = {
            let mut state = self.backend.state.write().expect("backend state lock poisoned");
            if state.dictation.session_id != Some(self.session_id)
                || state.dictation_stop_claim != Some(self.session_id) { return; }
            if !self.rebound || !self.binding_in_progress.load(Ordering::Acquire) {
                // Legacy adapters retain their owned early-stop request. A
                // dropped waiter may later resume stop for this same session.
                state.dictation_stop_claim = None;
                return;
            }
            // While binding_in_progress is true even Inserting is pre-commit:
            // no native final write has been posted and an abandoned caller
            // must release preparation. Posted writes set it false first.
            true
        };
        if !owns_claim { return; }
        // The cleanup future takes its native resource hold synchronously.
        // Resetting the logical session cannot let a successor overlap cleanup.
        let cleanup = self.backend.cancel_session_adapters(self.session_id);
        let _ = self.backend.hide_dictation_feedback(self.session_id);
        self.backend.reset_dictation_session(self.session_id);
        self.backend.deps.task_spawner.spawn(Box::pin(async move { let _ = cleanup.await; }));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PendingAudioCaptureKey {
    Hotkey(u64),
    VoiceActivation(u64),
}

/// Removes a provisional capture if the async hotkey dispatch is aborted before
/// it transfers ownership to a session reservation.
struct PendingAudioCaptureAbortGuard {
    captures: Arc<Mutex<HashMap<PendingAudioCaptureKey, Box<dyn PendingAudioCapture>>>>,
    task_spawner: Arc<dyn TaskSpawner>,
    key: PendingAudioCaptureKey,
}

impl Drop for PendingAudioCaptureAbortGuard {
    fn drop(&mut self) {
        let capture = self
            .captures
            .lock()
            .expect("pending audio capture lock poisoned")
            .remove(&self.key);
        let Some(capture) = capture else {
            return;
        };
        self.task_spawner.spawn(Box::pin(async move {
            let _ = capture.discard().await;
        }));
    }
}

/// Core-owned audio-to-Agent session shared by native hosts.
///
/// Hosts feed only canonical PCM and observe the existing `TranscriptDelta` /
/// `LessComputerEvent` stream. Provider/model selection, cancellation and Agent
/// submission stay inside Core so Tauri and Linux cannot drift apart.
pub struct LessComputerVoiceSession {
    session_id: SessionId,
    control: Arc<VoiceCaptureControl>,
    controls: Arc<Mutex<HashMap<SessionId, Arc<VoiceCaptureControl>>>>,
    less_computer: Arc<dyn crate::domains::LessComputerApi>,
    request: crate::domains::LessComputerRunRequest,
    partials: Arc<VoiceTranscriptSink>,
    archive_successful_recording: bool,
    mode: crate::events::LessComputerVoiceMode,
    feedback: Arc<LessVoiceFeedback>,
}

/// Start options for a Core-owned Less Computer voice capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LessComputerVoiceOptions {
    pub mode: crate::events::LessComputerVoiceMode,
    /// Hotkey captures surface start failures in the conversation stream. A
    /// panel request receives the error from its command and shows it inline.
    pub publish_start_error: bool,
}

impl Default for LessComputerVoiceOptions {
    fn default() -> Self {
        Self {
            mode: crate::events::LessComputerVoiceMode::Submit,
            publish_start_error: true,
        }
    }
}

/// How a finished Less Computer capture was delivered.
#[derive(Debug, Clone, PartialEq)]
pub enum LessComputerVoiceFinish {
    /// The transcript became an Agent turn (hotkey / voice-mode semantics).
    Submitted(crate::domains::LessComputerRunResult),
    /// Dictation only: the transcript was published for the host composer.
    /// An empty transcript means nothing was recognized.
    Dictated { transcript: String },
}

pub struct VoiceTranscriptionSession {
    session_id: SessionId,
    /// Traditional ASR session. Absent when multimodal Omni will produce text.
    transcription: Option<Arc<dyn TranscriptionSession>>,
    /// Multimodal PCM buffer filled by `start_audio_capture` (or host feed).
    pcm: Option<Arc<CapturedPcm>>,
    /// Credentials + context + prompt for Omni finish. Present with `pcm`.
    omni: Option<AuxiliaryOmniFinish>,
    recording: Mutex<Option<Box<dyn crate::ports::ActiveRecording>>>,
    partials: Arc<VoiceTranscriptSink>,
    lifecycle: Arc<VoiceCaptureLifecycle>,
    task_spawner: Arc<dyn TaskSpawner>,
}

/// Shared Omni finish inputs for Selection Voice / Less Computer multimodal.
#[derive(Clone)]
struct AuxiliaryOmniFinish {
    credentials: Arc<dyn CredentialStore>,
    context: Arc<DictationContext>,
    system_prompt: String,
}

pub struct QaVoiceCaptureSession {
    context: Arc<DictationContext>,
    recording: Mutex<Option<Box<dyn ActiveRecording>>>,
    transcription: Option<Arc<dyn TranscriptionSession>>,
    pcm: Option<Arc<CapturedPcm>>,
    recording_progress: Arc<QaRecordingProgress>,
    lifecycle: Arc<VoiceCaptureLifecycle>,
    task_spawner: Arc<dyn TaskSpawner>,
}

#[derive(Default, PartialEq, Eq)]
enum VoiceCapturePhase {
    #[default]
    Recording,
    Finishing,
    Completed,
    Cancelled,
}

/// Stopping the microphone begins provider finalization; it does not close
/// the cancellation window. Both voice entry points retain this shared state
/// until the provider result is committed or cancellation wins.
#[derive(Default)]
struct VoiceCaptureLifecycle {
    phase: Mutex<VoiceCapturePhase>,
    resources: Mutex<Option<Arc<crate::voice_session::VoiceResourceHold>>>,
}

impl VoiceCaptureLifecycle {
    fn with_resources(resources: Arc<crate::voice_session::VoiceResourceHold>) -> Self {
        Self {
            phase: Mutex::default(),
            resources: Mutex::new(Some(resources)),
        }
    }

    fn resources(&self) -> Option<Arc<crate::voice_session::VoiceResourceHold>> {
        self.resources
            .lock()
            .expect("voice resource lock poisoned")
            .clone()
    }

    fn release_resources(&self) {
        self.resources
            .lock()
            .expect("voice resource lock poisoned")
            .take();
    }

    fn begin_finish(&self) -> Result<(), BackendError> {
        let mut phase = self
            .phase
            .lock()
            .expect("voice capture lifecycle lock poisoned");
        match *phase {
            VoiceCapturePhase::Recording => {
                *phase = VoiceCapturePhase::Finishing;
                Ok(())
            }
            VoiceCapturePhase::Cancelled => Err(Self::cancelled_error()),
            _ => Err(BackendError::new(
                BackendErrorCode::InvalidState,
                "voice capture is already finishing or completed",
            )),
        }
    }

    fn is_cancelled(&self) -> bool {
        *self
            .phase
            .lock()
            .expect("voice capture lifecycle lock poisoned")
            == VoiceCapturePhase::Cancelled
    }

    /// The winner alone owns provider cancellation. Recorder ownership is
    /// independently transferred with take(), so concurrent finish/cancel can
    /// never stop the native recorder or discard its archive twice.
    fn claim_cancel(&self) -> bool {
        let mut phase = self
            .phase
            .lock()
            .expect("voice capture lifecycle lock poisoned");
        if matches!(
            *phase,
            VoiceCapturePhase::Completed | VoiceCapturePhase::Cancelled
        ) {
            return false;
        }
        *phase = VoiceCapturePhase::Cancelled;
        true
    }

    fn settle<T>(&self, result: Result<T, BackendError>) -> (Result<T, BackendError>, bool) {
        let mut phase = self
            .phase
            .lock()
            .expect("voice capture lifecycle lock poisoned");
        if *phase == VoiceCapturePhase::Cancelled {
            return (Err(Self::cancelled_error()), false);
        }
        let cancel_provider = result.is_err();
        *phase = if cancel_provider {
            VoiceCapturePhase::Cancelled
        } else {
            VoiceCapturePhase::Completed
        };
        (result, cancel_provider)
    }

    fn cancelled_error() -> BackendError {
        BackendError::new(BackendErrorCode::Cancelled, "voice capture was cancelled")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QaVoiceCaptureResult {
    pub transcript: Option<String>,
    pub audio_wav: Option<Vec<u8>>,
    pub duration_ms: u64,
}

/// Core-side recording observer for Selection Voice.
///
/// The audio adapter reports only measurements and typed faults. This observer
/// owns the silence state machine and asks the host to close its opaque capture
/// only after Core has chosen the product-level Stop/Cancel outcome.
struct SelectionVoiceRecordingProgress {
    session_id: SessionId,
    selection_voice: Arc<dyn crate::domains::SelectionVoiceApi>,
    control: Arc<dyn crate::ports::RecordingControlSink>,
    events: BackendEventPublisher,
    task_spawner: Arc<dyn TaskSpawner>,
    started_at: std::time::Instant,
    silence: Mutex<Option<crate::silence_auto_stop::SilenceAutoStop>>,
}

/// Voice entries without a product-specific level surface intentionally drop
/// meter updates; their capture/session state is still owned by Core.
#[cfg(test)]
struct VoiceRecordingProgress;

#[cfg(test)]
impl crate::ports::RecordingProgressSink for VoiceRecordingProgress {
    fn publish_level(&self, _elapsed_ms: u64, _level: f32) -> Result<(), BackendError> {
        Ok(())
    }
}

/// Core policy wrapper for Less Computer capture. As with Selection Voice,
/// Stop/Cancel are decisions; closing the platform-owned capture is a narrow
/// host effect requested through `RecordingControlSink`.
struct LessComputerRecordingProgress {
    session_id: SessionId,
    less_computer: Arc<dyn crate::domains::LessComputerApi>,
    control: Arc<dyn crate::ports::RecordingControlSink>,
    task_spawner: Arc<dyn TaskSpawner>,
    started_at: std::time::Instant,
    silence: Mutex<Option<crate::silence_auto_stop::SilenceAutoStop>>,
    feedback: Arc<LessVoiceFeedback>,
}

impl crate::ports::RecordingProgressSink for LessComputerRecordingProgress {
    fn publish_level(&self, elapsed_ms: u64, level: f32) -> Result<(), BackendError> {
        if self.less_computer.capture_cancelled(self.session_id) {
            return Ok(());
        }
        self.feedback.level(elapsed_ms, level);
        let decision = self
            .silence
            .lock()
            .expect("Less Computer silence lock poisoned")
            .as_mut()
            .and_then(|detector| {
                let now = self
                    .started_at
                    .checked_add(std::time::Duration::from_millis(elapsed_ms))
                    .unwrap_or_else(std::time::Instant::now);
                detector.on_level(level, now)
            });
        let Some(decision) = decision else {
            return Ok(());
        };

        let session_id = self.session_id;
        let less_computer = Arc::clone(&self.less_computer);
        let control = Arc::clone(&self.control);
        self.task_spawner.spawn(Box::pin(async move {
            if less_computer.capture_cancelled(session_id) {
                return;
            }
            let action = match decision {
                crate::silence_auto_stop::SilenceDecision::Stop => {
                    crate::events::RecordingControlAction::Stop
                }
                crate::silence_auto_stop::SilenceDecision::Cancel => {
                    if let Err(error) = less_computer.cancel(Some(session_id)).await {
                        log::warn!("failed to cancel silent Less Computer capture: {error}");
                    }
                    crate::events::RecordingControlAction::Cancel
                }
            };
            if let Err(error) = control.request(session_id, action) {
                log::warn!("failed to apply Less Computer recording directive: {error}");
            }
        }));
        Ok(())
    }

    fn publish(&self, event: crate::ports::RecordingEvent) -> Result<(), BackendError> {
        match event {
            crate::ports::RecordingEvent::Level { elapsed_ms, level } => {
                self.publish_level(elapsed_ms, level)
            }
            crate::ports::RecordingEvent::LimitReached => {
                let session_id = self.session_id;
                let less_computer = Arc::clone(&self.less_computer);
                let control = Arc::clone(&self.control);
                self.task_spawner.spawn(Box::pin(async move {
                    if less_computer.capture_cancelled(session_id) {
                        return;
                    }
                    if let Err(error) =
                        control.request(session_id, crate::events::RecordingControlAction::Stop)
                    {
                        log::warn!("failed to stop Less Computer capture at PCM limit: {error}");
                    }
                }));
                Ok(())
            }
            crate::ports::RecordingEvent::Fatal(error) => {
                let session_id = self.session_id;
                let less_computer = Arc::clone(&self.less_computer);
                let control = Arc::clone(&self.control);
                self.task_spawner.spawn(Box::pin(async move {
                    match less_computer.capture_fault(session_id, error).await {
                        Ok(()) => {
                            if let Err(error) = control
                                .request(session_id, crate::events::RecordingControlAction::Cancel)
                            {
                                log::warn!(
                                    "failed to close faulted Less Computer capture: {error}"
                                );
                            }
                        }
                        Err(error) if error.code == BackendErrorCode::Cancelled => {}
                        Err(error) => {
                            log::warn!("failed to record Less Computer capture fault: {error}")
                        }
                    }
                }));
                Ok(())
            }
        }
    }
}

/// Core policy wrapper for a QA microphone stream. Meter rendering remains a
/// Host effect delegated to `progress`; fault, silence and terminal routing do
/// not leave Core and therefore cannot drift between desktop frontends.
struct QaRecordingProgress {
    session_id: SessionId,
    qa: Arc<dyn crate::domains::QaApi>,
    progress: Arc<dyn crate::ports::RecordingProgressSink>,
    task_spawner: Arc<dyn TaskSpawner>,
    started_at: std::time::Instant,
    silence: Mutex<Option<crate::silence_auto_stop::SilenceAutoStop>>,
    terminal: Mutex<QaRecordingTerminalState>,
}

enum QaRecordingTerminal {
    Stop,
    Cancel,
    Fault(BackendError),
}

#[derive(Default)]
struct QaRecordingTerminalState {
    armed: bool,
    dispatched: bool,
    pending: Option<QaRecordingTerminal>,
}

impl QaRecordingProgress {
    fn submit_terminal(&self, terminal: QaRecordingTerminal) {
        {
            let mut state = self.terminal.lock().expect("QA terminal lock poisoned");
            if state.dispatched {
                return;
            }
            if !state.armed {
                // The recorder may fail while `start_qa_voice_capture` is
                // still returning. Keep the first terminal until the Host has
                // installed the capture handle that the Core action will use.
                state.pending.get_or_insert(terminal);
                return;
            }
            state.dispatched = true;
        }
        self.spawn_terminal(terminal);
    }

    fn arm(&self) {
        let pending = {
            let mut state = self.terminal.lock().expect("QA terminal lock poisoned");
            state.armed = true;
            let pending = state.pending.take();
            if pending.is_some() {
                state.dispatched = true;
            }
            pending
        };
        if let Some(terminal) = pending {
            self.spawn_terminal(terminal);
        }
    }

    fn spawn_terminal(&self, terminal: QaRecordingTerminal) {
        let session_id = self.session_id;
        let qa = Arc::clone(&self.qa);
        self.task_spawner.spawn(Box::pin(async move {
            let result = match terminal {
                QaRecordingTerminal::Stop => qa.stop_recording(session_id).await,
                QaRecordingTerminal::Cancel => qa.cancel(Some(session_id)).await,
                QaRecordingTerminal::Fault(error) => qa.recording_fault(session_id, error).await,
            };
            if let Err(error) = result {
                if error.code != BackendErrorCode::Cancelled {
                    log::warn!("failed to apply QA recording terminal: {error}");
                }
            }
        }));
    }
}

impl crate::ports::RecordingProgressSink for QaRecordingProgress {
    fn publish_level(&self, elapsed_ms: u64, level: f32) -> Result<(), BackendError> {
        self.progress.publish_level(elapsed_ms, level)?;
        let decision = self
            .silence
            .lock()
            .expect("QA silence lock poisoned")
            .as_mut()
            .and_then(|detector| {
                // Recorder elapsed time is monotonic and testable; anchoring it
                // here also avoids wall-clock adjustments changing silence
                // semantics midway through a capture.
                let now = self
                    .started_at
                    .checked_add(std::time::Duration::from_millis(elapsed_ms))
                    .unwrap_or_else(std::time::Instant::now);
                detector.on_level(level, now)
            });
        let Some(decision) = decision else {
            return Ok(());
        };

        // `Stop` performs the ordinary finish/transcribe/answer path. A
        // ten-second no-speech result is cancellation, so it must never
        // manufacture an empty QA question.
        self.submit_terminal(match decision {
            crate::silence_auto_stop::SilenceDecision::Stop => QaRecordingTerminal::Stop,
            crate::silence_auto_stop::SilenceDecision::Cancel => QaRecordingTerminal::Cancel,
        });
        Ok(())
    }

    fn publish(&self, event: crate::ports::RecordingEvent) -> Result<(), BackendError> {
        match event {
            crate::ports::RecordingEvent::Level { elapsed_ms, level } => {
                self.publish_level(elapsed_ms, level)
            }
            crate::ports::RecordingEvent::LimitReached => {
                self.submit_terminal(QaRecordingTerminal::Stop);
                Ok(())
            }
            crate::ports::RecordingEvent::Fatal(error) => {
                self.submit_terminal(QaRecordingTerminal::Fault(error));
                Ok(())
            }
        }
    }
}

impl crate::ports::RecordingProgressSink for SelectionVoiceRecordingProgress {
    fn publish_level(&self, elapsed_ms: u64, level: f32) -> Result<(), BackendError> {
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Shared capsule (Siri / bars) needs live meter updates; silence policy
        // alone previously swallowed every level and left the waveform flat.
        self.events.publish(
            Some(self.session_id),
            BackendEventKind::SelectionVoiceLevel(crate::events::SelectionVoiceRecordingLevel {
                session_id: self.session_id.to_string(),
                level,
                elapsed_ms,
            }),
        );
        let decision = self
            .silence
            .lock()
            .expect("selection voice silence lock poisoned")
            .as_mut()
            .and_then(|detector| {
                let now = self
                    .started_at
                    .checked_add(std::time::Duration::from_millis(elapsed_ms))
                    .unwrap_or_else(std::time::Instant::now);
                detector.on_level(level, now)
            });
        let Some(decision) = decision else {
            return Ok(());
        };

        let session_id = self.session_id;
        let selection_voice = Arc::clone(&self.selection_voice);
        let control = Arc::clone(&self.control);
        self.task_spawner.spawn(Box::pin(async move {
            let action = match decision {
                crate::silence_auto_stop::SilenceDecision::Stop => {
                    crate::events::RecordingControlAction::Stop
                }
                crate::silence_auto_stop::SilenceDecision::Cancel => {
                    // No-speech is a Core terminal state. Publish it before
                    // telling the host to tear down capture so a late native
                    // callback cannot revive the same generation.
                    if let Err(error) = selection_voice.cancel(Some(session_id)).await {
                        log::warn!("failed to cancel silent selection voice session: {error}");
                    }
                    return;
                }
            };
            if let Err(error) = control.request(session_id, action) {
                log::warn!("failed to apply selection voice recording directive: {error}");
            }
        }));
        Ok(())
    }

    fn publish(&self, event: crate::ports::RecordingEvent) -> Result<(), BackendError> {
        match event {
            crate::ports::RecordingEvent::Level { elapsed_ms, level } => {
                self.publish_level(elapsed_ms, level)
            }
            crate::ports::RecordingEvent::LimitReached => {
                let session_id = self.session_id;
                let control = Arc::clone(&self.control);
                self.task_spawner.spawn(Box::pin(async move {
                    if let Err(error) =
                        control.request(session_id, crate::events::RecordingControlAction::Stop)
                    {
                        log::warn!("failed to stop selection voice at PCM limit: {error}");
                    }
                }));
                Ok(())
            }
            crate::ports::RecordingEvent::Fatal(error) => {
                let session_id = self.session_id;
                let selection_voice = Arc::clone(&self.selection_voice);
                self.task_spawner.spawn(Box::pin(async move {
                    // The service owns both the terminal state and its one
                    // registered Host cleanup callback, including cold starts.
                    match selection_voice.recording_fault(session_id, error).await {
                        Ok(()) => {}
                        Err(error) if error.code == BackendErrorCode::Cancelled => {}
                        Err(error) => {
                            log::warn!("failed to record selection voice capture fault: {error}")
                        }
                    }
                }));
                Ok(())
            }
        }
    }
}

struct VoiceTranscriptSink {
    publisher: crate::events::BackendEventPublisher,
    session_id: SessionId,
    transcript: Mutex<crate::types::TranscriptAccumulator>,
    /// Less Computer mirrors the accumulated transcript into its voice
    /// projection; other voice surfaces only publish `TranscriptDelta`.
    feedback: Option<Arc<LessVoiceFeedback>>,
}

struct VoiceCaptureControl {
    transcription: Option<Arc<dyn TranscriptionSession>>,
    pcm: Option<Arc<CapturedPcm>>,
    omni: Option<AuxiliaryOmniFinish>,
    recording: Mutex<Option<Box<dyn crate::ports::ActiveRecording>>>,
    closed: std::sync::atomic::AtomicBool,
    resources: Mutex<Option<Arc<crate::voice_session::VoiceResourceHold>>>,
    task_spawner: Arc<dyn TaskSpawner>,
    feedback: Mutex<Option<LessVoiceFeedbackGuard>>,
}

struct LessVoiceFeedback {
    publisher: BackendEventPublisher,
    session_id: SessionId,
    mode: crate::events::LessComputerVoiceMode,
    state: Mutex<LessVoiceFeedbackState>,
}

struct LessVoiceFeedbackState {
    phase: crate::events::LessComputerVoicePhase,
    elapsed_ms: u64,
    level: f32,
    transcript: String,
    outcome: Option<crate::events::LessComputerVoiceOutcome>,
}

impl LessVoiceFeedbackState {
    fn new(phase: crate::events::LessComputerVoicePhase) -> Self {
        Self {
            phase,
            elapsed_ms: 0,
            level: 0.0,
            transcript: String::new(),
            outcome: None,
        }
    }
}

impl LessVoiceFeedback {
    fn new(
        publisher: BackendEventPublisher,
        session_id: SessionId,
        mode: crate::events::LessComputerVoiceMode,
        phase: crate::events::LessComputerVoicePhase,
    ) -> Self {
        Self {
            publisher,
            session_id,
            mode,
            state: Mutex::new(LessVoiceFeedbackState::new(phase)),
        }
    }

    fn phase(&self, phase: crate::events::LessComputerVoicePhase) {
        let mut state = self.state.lock().expect("voice feedback lock poisoned");
        if state.phase == crate::events::LessComputerVoicePhase::Idle {
            return;
        }
        state.phase = phase;
        state.level = 0.0;
        // Only a delivered transcript survives into the terminal snapshot;
        // cancelled or failed captures must not leave partial text behind.
        if phase == crate::events::LessComputerVoicePhase::Idle
            && !matches!(
                state.outcome,
                Some(
                    crate::events::LessComputerVoiceOutcome::Committed
                        | crate::events::LessComputerVoiceOutcome::Submitted
                )
            )
        {
            state.transcript.clear();
        }
        self.emit(&state);
    }

    fn level(&self, elapsed_ms: u64, level: f32) {
        let mut state = self.state.lock().expect("voice feedback lock poisoned");
        if !matches!(
            state.phase,
            crate::events::LessComputerVoicePhase::Starting
                | crate::events::LessComputerVoicePhase::Recording
        ) {
            return;
        }
        // AudioRecorder reports levels only after consuming a non-empty PCM
        // frame. A native start receipt alone cannot make capture look ready.
        state.phase = crate::events::LessComputerVoicePhase::Recording;
        state.elapsed_ms = elapsed_ms;
        state.level = level.clamp(0.0, 1.0);
        self.emit(&state);
    }

    /// Mirror the accumulated live transcript while the capture is still open.
    fn transcript(&self, text: &str) {
        let mut state = self.state.lock().expect("voice feedback lock poisoned");
        if state.phase == crate::events::LessComputerVoicePhase::Idle || state.transcript == text {
            return;
        }
        state.transcript = text.to_string();
        self.emit(&state);
    }

    /// Record how the capture ends. The terminal `idle` snapshot emitted when
    /// the feedback guard drops carries it; the first recorded outcome wins.
    fn settle(&self, outcome: crate::events::LessComputerVoiceOutcome, transcript: Option<String>) {
        let mut state = self.state.lock().expect("voice feedback lock poisoned");
        if state.phase == crate::events::LessComputerVoicePhase::Idle || state.outcome.is_some() {
            return;
        }
        state.outcome = Some(outcome);
        if let Some(transcript) = transcript {
            state.transcript = transcript;
        }
    }

    fn emit(&self, state: &LessVoiceFeedbackState) {
        let idle = state.phase == crate::events::LessComputerVoicePhase::Idle;
        self.publisher.publish(
            Some(self.session_id),
            BackendEventKind::LessComputerEvent(crate::events::LessComputerEvent {
                seq: None,
                kind: crate::events::LessComputerEventKind::VoiceState {
                    session_id: self.session_id,
                    phase: state.phase,
                    level: state.level,
                    elapsed_ms: state.elapsed_ms,
                    mode: self.mode,
                    transcript: state.transcript.clone(),
                    outcome: if idle { state.outcome } else { None },
                },
            }),
        );
    }
}

struct LessVoiceFeedbackGuard(Arc<LessVoiceFeedback>);
impl Drop for LessVoiceFeedbackGuard {
    fn drop(&mut self) {
        self.0.phase(crate::events::LessComputerVoicePhase::Idle);
    }
}

/// Committed native effects outlive the caller waiting on their reply. In
/// particular, dropping an IPC future cannot release a hold while a native
/// spawn_blocking recorder stop or decoder is still running.
fn own_voice_effect<T: Send + 'static>(
    spawner: &Arc<dyn TaskSpawner>,
    effect: futures_util::future::BoxFuture<'static, Result<T, BackendError>>,
) -> futures_util::future::BoxFuture<'static, Result<T, BackendError>> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    spawner.spawn(Box::pin(async move {
        let _ = sender.send(effect.await);
    }));
    Box::pin(async move {
        receiver.await.map_err(|_| {
            BackendError::new(
                BackendErrorCode::Internal,
                "voice task did not return a result",
            )
        })?
    })
}

async fn own_voice_start<T: Send + 'static>(
    spawner: &Arc<dyn TaskSpawner>,
    resources: Arc<crate::voice_session::VoiceResourceHold>,
    start: futures_util::future::BoxFuture<'static, Result<T, BackendError>>,
    cleanup: impl FnOnce(T) -> futures_util::future::BoxFuture<'static, Result<(), BackendError>>
        + Send
        + 'static,
) -> Result<T, BackendError> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let (claimed, claim) = tokio::sync::oneshot::channel();
    let slot = Arc::new(Mutex::new(None));
    let task_slot = Arc::clone(&slot);
    let cancel = resources.cancel.clone();
    spawner.spawn(Box::pin(async move {
        if resources.cancel.is_cancelled() {
            let _ = sender.send(Err(VoiceCaptureLifecycle::cancelled_error()));
            return;
        }
        let result = start.await;
        // Even an adapter which cannot interrupt initialization must close a
        // late handle. The resource hold remains live through this cleanup.
        if resources.cancel.is_cancelled() {
            if let Ok(resource) = result {
                let _ = cleanup(resource).await;
            }
            let _ = sender.send(Err(VoiceCaptureLifecycle::cancelled_error()));
        } else {
            match result {
                Ok(resource) => {
                    *task_slot
                        .lock()
                        .expect("voice startup handoff lock poisoned") = Some(resource);
                    // Keep the native handle here until the caller actually
                    // claims it. Sending a handle through oneshot directly can
                    // drop it without stop() if the reply is never consumed.
                    if sender.send(Ok(())).is_err() || claim.await.is_err() {
                        let resource = task_slot
                            .lock()
                            .expect("voice startup handoff lock poisoned")
                            .take();
                        if let Some(resource) = resource {
                            let _ = cleanup(resource).await;
                        }
                    }
                }
                Err(error) => {
                    let _ = sender.send(Err(error));
                }
            }
        }
        drop(resources);
    }));
    receiver.await.map_err(|_| {
        BackendError::new(
            BackendErrorCode::Internal,
            "voice startup task did not return a result",
        )
    })??;
    if cancel.is_cancelled() {
        return Err(VoiceCaptureLifecycle::cancelled_error());
    }
    let resource = slot
        .lock()
        .expect("voice startup handoff lock poisoned")
        .take()
        .ok_or_else(|| {
            BackendError::new(
                BackendErrorCode::Internal,
                "voice startup handle is unavailable",
            )
        })?;
    let _ = claimed.send(());
    Ok(resource)
}

fn discard_voice_capture(
    capture: crate::ports::VoiceCapture,
) -> futures_util::future::BoxFuture<'static, Result<(), BackendError>> {
    Box::pin(async move {
        let stopped = capture.recording.stop().await;
        let cancelled = capture.transcription.cancel().await;
        stopped.and(cancelled)
    })
}

async fn fail_less_voice_capture(
    less_computer: &Arc<dyn crate::domains::LessComputerApi>,
    session_id: SessionId,
    error: BackendError,
) -> BackendError {
    if error.code == BackendErrorCode::Cancelled {
        let _ = less_computer.abort_capture(session_id);
        return VoiceCaptureLifecycle::cancelled_error();
    }
    // Use the service's atomic terminal claim, shared with native faults and
    // user cancellation. Never expose provider URLs, headers or raw errors.
    let public = BackendError::new(error.code, crate::less_computer::VOICE_CAPTURE_FAILED)
        .retryable(error.retryable);
    match less_computer
        .capture_fault(session_id, public.clone())
        .await
    {
        Err(error) if error.code == BackendErrorCode::Cancelled => {
            VoiceCaptureLifecycle::cancelled_error()
        }
        _ => public,
    }
}

impl VoiceCaptureControl {
    fn take_recording(&self) -> Option<Box<dyn crate::ports::ActiveRecording>> {
        self.recording
            .lock()
            .expect("voice recording lock poisoned")
            .take()
    }

    fn cancel_resources(
        self: &Arc<Self>,
    ) -> futures_util::future::BoxFuture<'static, Result<(), BackendError>> {
        self.closed.store(true, Ordering::Release);
        let control = Arc::clone(self);
        let resources = self
            .resources
            .lock()
            .expect("voice resource lock poisoned")
            .take();
        own_voice_effect(
            &self.task_spawner,
            Box::pin(async move {
                let _resources = resources;
                let recording = match control.take_recording() {
                    Some(recording) => recording.stop().await,
                    None => Ok(()),
                };
                let transcription = match control.transcription.as_ref() {
                    Some(transcription) => transcription.cancel().await,
                    None => Ok(()),
                };
                control
                    .feedback
                    .lock()
                    .expect("voice feedback lock poisoned")
                    .take();
                recording.and(transcription)
            }),
        )
    }
}

struct VoiceControlGuard {
    session_id: SessionId,
    control: Arc<VoiceCaptureControl>,
    controls: Arc<Mutex<HashMap<SessionId, Arc<VoiceCaptureControl>>>>,
}

impl Drop for VoiceControlGuard {
    fn drop(&mut self) {
        // Release the hold first: observers of the terminal idle snapshot may
        // immediately start another capture or text turn.
        self.control
            .resources
            .lock()
            .expect("voice resource lock poisoned")
            .take();
        self.control
            .feedback
            .lock()
            .expect("voice feedback lock poisoned")
            .take();
        let mut controls = self.controls.lock().expect("voice control lock poisoned");
        if controls
            .get(&self.session_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.control))
        {
            controls.remove(&self.session_id);
        }
    }
}

impl TextStreamSink for VoiceTranscriptSink {
    fn publish(&self, chunk: TextStreamChunk) -> Result<(), BackendError> {
        let delta = crate::types::TranscriptDelta {
            text: chunk.text,
            offset: chunk.offset,
            is_final: false,
        };
        let mut transcript = self
            .transcript
            .lock()
            .expect("voice transcript lock poisoned");
        transcript.apply(&delta)?;
        if let Some(feedback) = &self.feedback {
            feedback.transcript(transcript.text());
        }
        drop(transcript);
        self.publisher.publish(
            Some(self.session_id),
            BackendEventKind::TranscriptDelta(delta),
        );
        Ok(())
    }
}

impl VoiceTranscriptSink {
    fn publish_final(&self, transcript: String) -> Result<(), BackendError> {
        let mut current = self
            .transcript
            .lock()
            .expect("voice transcript lock poisoned");
        let (offset, text) = match transcript.strip_prefix(current.text()) {
            Some(suffix) => (current.text().chars().count() as u64, suffix.to_string()),
            None => (0, transcript),
        };
        let delta = crate::types::TranscriptDelta {
            text,
            offset,
            is_final: true,
        };
        current.apply(&delta)?;
        drop(current);
        self.publisher.publish(
            Some(self.session_id),
            BackendEventKind::TranscriptDelta(delta),
        );
        Ok(())
    }
}

impl LessComputerVoiceSession {
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Feed one 16 kHz / mono / signed 16-bit little-endian PCM frame.
    pub fn feed_pcm(&self, pcm: &[u8]) -> Result<(), BackendError> {
        if self
            .control
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(BackendError::new(
                BackendErrorCode::InvalidState,
                "Less Computer voice session is closed",
            ));
        }
        if self.less_computer.capture_cancelled(self.session_id) {
            return Err(BackendError::new(
                BackendErrorCode::Cancelled,
                "Less Computer voice session was cancelled",
            ));
        }
        if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "Less Computer PCM must be non-empty and contain complete 16-bit samples",
            ));
        }
        if let Some(transcription) = self.control.transcription.as_ref() {
            transcription.consume_pcm_chunk(pcm);
        }
        if let Some(buffer) = self.control.pcm.as_ref() {
            buffer.consume_pcm_chunk(pcm);
        }
        Ok(())
    }

    pub fn cancel(&self) -> futures_util::future::BoxFuture<'static, Result<(), BackendError>> {
        if self
            .control
            .closed
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return Box::pin(async { Ok(()) });
        }
        self.feedback
            .settle(crate::events::LessComputerVoiceOutcome::Cancelled, None);
        let control = Arc::clone(&self.control);
        let controls = Arc::clone(&self.controls);
        let less_computer = Arc::clone(&self.less_computer);
        let session_id = self.session_id;
        own_voice_effect(
            &self.control.task_spawner,
            Box::pin(async move {
                let _guard = VoiceControlGuard {
                    session_id,
                    control: Arc::clone(&control),
                    controls,
                };
                let service_result = less_computer.cancel(Some(session_id)).await;
                let resource_result = control.cancel_resources().await;
                let _ = less_computer.abort_capture(session_id);
                resource_result.and(service_result)
            }),
        )
    }

    pub fn mode(&self) -> crate::events::LessComputerVoiceMode {
        self.mode
    }

    /// Stop capture and deliver the transcript according to the session mode:
    /// `Submit` starts an Agent turn, `Dictate` only publishes the text.
    pub fn finish(
        self,
    ) -> futures_util::future::BoxFuture<'static, Result<LessComputerVoiceFinish, BackendError>>
    {
        use crate::events::{LessComputerVoiceMode, LessComputerVoiceOutcome};
        if self
            .control
            .closed
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return Box::pin(async {
                Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "Less Computer voice session has already been finalized",
                ))
            });
        }
        let control = Arc::clone(&self.control);
        let controls = Arc::clone(&self.controls);
        let transcription = control.transcription.clone();
        let pcm = control.pcm.clone();
        let omni = control.omni.clone();
        let recording = control.take_recording();
        let archive = recording.as_ref().and_then(|recording| recording.archive());
        let archive_successful_recording = self.archive_successful_recording;
        let less_computer = Arc::clone(&self.less_computer);
        let request = self.request;
        let partials = Arc::clone(&self.partials);
        let session_id = self.session_id;
        let mode = self.mode;
        let feedback = Arc::clone(&self.feedback);
        let resources = control
            .resources
            .lock()
            .expect("voice resource lock poisoned")
            .clone();
        let task_spawner = Arc::clone(&control.task_spawner);
        let omni_task_spawner = Arc::clone(&task_spawner);
        if let Some(feedback) = control
            .feedback
            .lock()
            .expect("voice feedback lock poisoned")
            .as_ref()
        {
            feedback
                .0
                .phase(crate::events::LessComputerVoicePhase::Transcribing);
        }
        own_voice_effect(
            &task_spawner,
            Box::pin(async move {
                let resources = resources;
                let _guard = VoiceControlGuard {
                    session_id,
                    control,
                    controls,
                };
                if less_computer.capture_cancelled(session_id) {
                    feedback.settle(LessComputerVoiceOutcome::Cancelled, None);
                    if let Some(recording) = recording {
                        let _ = recording.stop().await;
                    }
                    if let Some(transcription) = transcription.as_ref() {
                        let _ = transcription.cancel().await;
                    }
                    let _ = less_computer.abort_capture(session_id);
                    return Err(BackendError::new(
                        BackendErrorCode::Cancelled,
                        "Less Computer voice session was cancelled",
                    ));
                }
                if let Some(recording) = recording {
                    if let Err(error) = recording.stop().await {
                        if let Some(transcription) = transcription.as_ref() {
                            let _ = transcription.cancel().await;
                        }
                        return Err(fail_less_voice_finish(
                            &less_computer,
                            session_id,
                            &feedback,
                            mode,
                            error,
                        )
                        .await);
                    }
                }
                let transcript = match (&transcription, &pcm, &omni) {
                    (Some(transcription), _, _) => match transcription.finish().await {
                        Ok(output) => output.text,
                        Err(error) => {
                            let _ = transcription.cancel().await;
                            return Err(fail_less_voice_finish(
                                &less_computer,
                                session_id,
                                &feedback,
                                mode,
                                error,
                            )
                            .await);
                        }
                    },
                    (None, Some(pcm), Some(omni)) => {
                        let wav = match crate::audio::encode_dictation_wav(&pcm.snapshot()) {
                            Ok(wav) => wav,
                            Err(error) => {
                                return Err(fail_less_voice_finish(
                                    &less_computer,
                                    session_id,
                                    &feedback,
                                    mode,
                                    error,
                                )
                                .await);
                            }
                        };
                        match crate::cloud_providers::complete_omni_instruction_from_wav(
                            omni.credentials.as_ref(),
                            omni.context.as_ref(),
                            &wav,
                            &omni.system_prompt,
                            omni_task_spawner,
                        )
                        .await
                        {
                            Ok(text) => text,
                            Err(error) => {
                                return Err(fail_less_voice_finish(
                                    &less_computer,
                                    session_id,
                                    &feedback,
                                    mode,
                                    error,
                                )
                                .await);
                            }
                        }
                    }
                    _ => {
                        return Err(fail_less_voice_finish(
                            &less_computer,
                            session_id,
                            &feedback,
                            mode,
                            BackendError::new(
                                BackendErrorCode::Internal,
                                "Less Computer voice capture has an invalid pipeline shape",
                            ),
                        )
                        .await);
                    }
                };
                if less_computer.capture_cancelled(session_id) {
                    feedback.settle(LessComputerVoiceOutcome::Cancelled, None);
                    if let Some(transcription) = transcription.as_ref() {
                        let _ = transcription.cancel().await;
                    }
                    let _ = less_computer.abort_capture(session_id);
                    return Err(BackendError::new(
                        BackendErrorCode::Cancelled,
                        "Less Computer voice session was cancelled while transcribing",
                    ));
                }
                let transcript = transcript.trim().to_string();
                if transcript.is_empty() {
                    if mode == LessComputerVoiceMode::Dictate {
                        // Silence is not an error for dictation; the composer shows a hint.
                        feedback.settle(LessComputerVoiceOutcome::Empty, Some(String::new()));
                        let _ = less_computer.abort_capture(session_id);
                        drop(resources);
                        drop(_guard);
                        return Ok(LessComputerVoiceFinish::Dictated {
                            transcript: String::new(),
                        });
                    }
                    return Err(fail_less_voice_finish(
                        &less_computer,
                        session_id,
                        &feedback,
                        mode,
                        BackendError::new(
                            BackendErrorCode::Provider,
                            "transcription provider returned an empty transcript",
                        ),
                    )
                    .await);
                }
                // Preserve failed/debug audio, but successful voice-agent ASR obeys
                // the same retention switch as ordinary 1.x dictation. Agent failure
                // after this point is not an ASR failure and must not retain the WAV.
                if !archive_successful_recording {
                    if let Some(archive) = archive.filter(|archive| archive.is_available()) {
                        if let Err(error) = archive.discard().await {
                            log::warn!(
                                "failed to discard successful Less Computer recording: {error}"
                            );
                        }
                    }
                }
                if less_computer.capture_cancelled(session_id) {
                    feedback.settle(LessComputerVoiceOutcome::Cancelled, None);
                    return Err(VoiceCaptureLifecycle::cancelled_error());
                }
                if let Err(error) = partials.publish_final(transcript.clone()) {
                    feedback.settle(LessComputerVoiceOutcome::Failed, None);
                    if mode == LessComputerVoiceMode::Dictate {
                        let _ = less_computer.abort_capture(session_id);
                    }
                    return Err(error);
                }
                if mode == LessComputerVoiceMode::Dictate {
                    // Release the capture before the terminal snapshot so a text
                    // submit triggered by the composer never observes it as busy.
                    let _ = less_computer.abort_capture(session_id);
                    drop(resources);
                    feedback.settle(
                        LessComputerVoiceOutcome::Committed,
                        Some(transcript.clone()),
                    );
                    drop(_guard);
                    return Ok(LessComputerVoiceFinish::Dictated { transcript });
                }
                feedback.settle(
                    LessComputerVoiceOutcome::Submitted,
                    Some(transcript.clone()),
                );
                drop(_guard);
                // Keep the hold through capture -> run promotion. If cancellation
                // won immediately before submit, acquire() must reject this old id
                // instead of treating its removed capture as a fresh text request.
                let _resources = resources;
                let mut request = request;
                request.transcript = transcript;
                match less_computer.submit(request).await {
                    Ok(result) => Ok(LessComputerVoiceFinish::Submitted(result)),
                    Err(error) => {
                        let _ = less_computer.abort_capture(session_id);
                        Err(error)
                    }
                }
            }),
        )
    }
}

/// Terminal failure while finishing a capture. Agent-bound captures keep the
/// existing conversation error; dictation never became a turn, so it only
/// releases the capture and reports through its idle snapshot.
async fn fail_less_voice_finish(
    less_computer: &Arc<dyn crate::domains::LessComputerApi>,
    session_id: SessionId,
    feedback: &LessVoiceFeedback,
    mode: crate::events::LessComputerVoiceMode,
    error: BackendError,
) -> BackendError {
    use crate::events::LessComputerVoiceOutcome;
    if mode == crate::events::LessComputerVoiceMode::Dictate {
        let cancelled = error.code == BackendErrorCode::Cancelled
            || less_computer.capture_cancelled(session_id);
        feedback.settle(
            if cancelled {
                LessComputerVoiceOutcome::Cancelled
            } else {
                LessComputerVoiceOutcome::Failed
            },
            None,
        );
        let _ = less_computer.abort_capture(session_id);
        return if cancelled {
            VoiceCaptureLifecycle::cancelled_error()
        } else {
            BackendError::new(error.code, crate::less_computer::VOICE_CAPTURE_FAILED)
                .retryable(error.retryable)
        };
    }
    let public = fail_less_voice_capture(less_computer, session_id, error).await;
    feedback.settle(
        if public.code == BackendErrorCode::Cancelled {
            LessComputerVoiceOutcome::Cancelled
        } else {
            LessComputerVoiceOutcome::Failed
        },
        None,
    );
    public
}

impl VoiceTranscriptionSession {
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    pub fn finish(&self) -> futures_util::future::BoxFuture<'static, Result<String, BackendError>> {
        if let Err(error) = self.lifecycle.begin_finish() {
            return Box::pin(async move { Err(error) });
        }
        let recording = self
            .recording
            .lock()
            .expect("voice transcription recording lock poisoned")
            .take();
        let transcription = self.transcription.clone();
        let pcm = self.pcm.clone();
        let omni = self.omni.clone();
        let partials = Arc::clone(&self.partials);
        let lifecycle = Arc::clone(&self.lifecycle);
        let resources = lifecycle.resources();
        let omni_task_spawner = Arc::clone(&self.task_spawner);
        own_voice_effect(
            &self.task_spawner,
            Box::pin(async move {
                let _resources = resources;
                let result = async {
                    if let Some(recording) = recording {
                        stop_and_discard_recording(recording).await?;
                    }
                    if lifecycle.is_cancelled() {
                        return Err(VoiceCaptureLifecycle::cancelled_error());
                    }
                    let transcript = match (&transcription, &pcm, &omni) {
                        (Some(transcription), _, _) => {
                            transcription.finish().await?.text.trim().to_string()
                        }
                        (None, Some(pcm), Some(omni)) => {
                            // #1119 B: multimodal first stage — Omni audio→instruction text.
                            // Host keeps finish() -> String so selection_voice_session stays thin.
                            let wav = crate::audio::encode_dictation_wav(&pcm.snapshot())?;
                            crate::cloud_providers::complete_omni_instruction_from_wav(
                                omni.credentials.as_ref(),
                                omni.context.as_ref(),
                                &wav,
                                &omni.system_prompt,
                                omni_task_spawner,
                            )
                            .await?
                        }
                        _ => {
                            return Err(BackendError::new(
                                BackendErrorCode::Internal,
                                "voice transcription capture has an invalid pipeline shape",
                            ));
                        }
                    };
                    if transcript.is_empty() {
                        return Err(BackendError::new(
                            BackendErrorCode::Provider,
                            "transcription provider returned an empty transcript",
                        ));
                    }
                    Ok(transcript)
                }
                .await;
                let (result, cancel_provider) = lifecycle.settle(result);
                if cancel_provider {
                    if let Some(transcription) = transcription.as_ref() {
                        let _ = transcription.cancel().await;
                    }
                }
                lifecycle.release_resources();
                let transcript = result?;
                partials.publish_final(transcript.clone())?;
                Ok(transcript)
            }),
        )
    }

    pub fn cancel(&self) -> futures_util::future::BoxFuture<'static, Result<(), BackendError>> {
        if !self.lifecycle.claim_cancel() {
            return Box::pin(async { Ok(()) });
        }
        let recording = self
            .recording
            .lock()
            .expect("voice transcription recording lock poisoned")
            .take();
        let transcription = self.transcription.clone();
        let lifecycle = Arc::clone(&self.lifecycle);
        let resources = lifecycle.resources();
        own_voice_effect(
            &self.task_spawner,
            Box::pin(async move {
                let _resources = resources;
                let (recording_result, transcription_result) = futures_util::future::join(
                    async move {
                        match recording {
                            Some(recording) => stop_and_discard_recording(recording).await,
                            None => Ok(()),
                        }
                    },
                    async move {
                        match transcription {
                            Some(transcription) => transcription.cancel().await,
                            None => Ok(()),
                        }
                    },
                )
                .await;
                lifecycle.release_resources();
                recording_result.and(transcription_result)
            }),
        )
    }
}

impl QaVoiceCaptureSession {
    pub fn context(&self) -> Arc<DictationContext> {
        Arc::clone(&self.context)
    }

    /// Allow queued silence/fault decisions to enter the QA state machine only
    /// after the Host has installed this capture in its session registry.
    #[doc(hidden)]
    pub fn arm_recording_progress(&self) {
        self.recording_progress.arm();
    }

    pub fn finish(
        &self,
    ) -> futures_util::future::BoxFuture<'static, Result<QaVoiceCaptureResult, BackendError>> {
        if let Err(error) = self.lifecycle.begin_finish() {
            return Box::pin(async move { Err(error) });
        }
        let recording = self
            .recording
            .lock()
            .expect("QA voice recording lock poisoned")
            .take();
        let transcription = self.transcription.clone();
        let pcm = self.pcm.clone();
        let lifecycle = Arc::clone(&self.lifecycle);
        let resources = lifecycle.resources();
        own_voice_effect(
            &self.task_spawner,
            Box::pin(async move {
                let _resources = resources;
                let result = async {
                    if let Some(recording) = recording {
                        stop_and_discard_recording(recording).await?;
                    }
                    if lifecycle.is_cancelled() {
                        return Err(VoiceCaptureLifecycle::cancelled_error());
                    }
                    match (&transcription, pcm) {
                        (Some(transcription), None) => {
                            let output = transcription.finish().await?;
                            let transcript = output.text.trim().to_string();
                            if transcript.is_empty() {
                                return Err(BackendError::new(
                                    BackendErrorCode::Provider,
                                    "transcription provider returned an empty transcript",
                                ));
                            }
                            Ok(QaVoiceCaptureResult {
                                transcript: Some(transcript),
                                audio_wav: None,
                                duration_ms: output.duration_ms,
                            })
                        }
                        (None, Some(pcm)) => Ok(QaVoiceCaptureResult {
                            transcript: None,
                            audio_wav: Some(crate::audio::encode_dictation_wav(&pcm.snapshot())?),
                            duration_ms: pcm.duration_ms(),
                        }),
                        _ => Err(BackendError::new(
                            BackendErrorCode::Internal,
                            "QA voice capture has an invalid pipeline shape",
                        )),
                    }
                }
                .await;
                let (result, cancel_provider) = lifecycle.settle(result);
                if cancel_provider {
                    if let Some(transcription) = transcription {
                        let _ = transcription.cancel().await;
                    }
                }
                lifecycle.release_resources();
                result
            }),
        )
    }

    pub fn cancel(&self) -> futures_util::future::BoxFuture<'static, Result<(), BackendError>> {
        if !self.lifecycle.claim_cancel() {
            return Box::pin(async { Ok(()) });
        }
        let recording = self
            .recording
            .lock()
            .expect("QA voice recording lock poisoned")
            .take();
        let transcription = self.transcription.clone();
        let lifecycle = Arc::clone(&self.lifecycle);
        let resources = lifecycle.resources();
        own_voice_effect(
            &self.task_spawner,
            Box::pin(async move {
                let _resources = resources;
                let (recording_result, transcription_result) = futures_util::future::join(
                    async move {
                        match recording {
                            Some(recording) => stop_and_discard_recording(recording).await,
                            None => Ok(()),
                        }
                    },
                    async move {
                        match transcription {
                            Some(transcription) => transcription.cancel().await,
                            None => Ok(()),
                        }
                    },
                )
                .await;
                lifecycle.release_resources();
                recording_result.and(transcription_result)
            }),
        )
    }
}

async fn stop_and_discard_recording(
    recording: Box<dyn ActiveRecording>,
) -> Result<(), BackendError> {
    let archive = recording.archive();
    let stop_result = recording.stop().await;
    let discard_result = match archive.filter(|archive| archive.is_available()) {
        Some(archive) => archive.discard().await,
        None => Ok(()),
    };
    stop_result.and(discard_result)
}

struct DiscardTextStream;

impl TextStreamSink for DiscardTextStream {
    fn publish(&self, _chunk: TextStreamChunk) -> Result<(), BackendError> {
        Ok(())
    }
}

impl AudioConsumer for LessComputerVoiceSession {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        let _ = self.feed_pcm(pcm);
    }
}

/// Repository bundle shared by every host-facing facade in one process.
///
/// Tauri's compatibility coordinator and the new core facade must use the same
/// instances; opening the same JSON files twice would create divergent
/// in-memory snapshots even though the paths are identical.
#[derive(Clone)]
pub struct BackendRepositories {
    pub preferences: Arc<PreferencesStore>,
    pub history: Arc<HistoryStore>,
    pub activity: Arc<ActivityStore>,
    pub vocabulary: Arc<DictionaryStore>,
    pub correction_rules: Arc<CorrectionRuleStore>,
    pub style_packs: Arc<StylePackStore>,
}

impl BackendRepositories {
    pub fn open(data_dir: &std::path::Path) -> Result<Self, BackendError> {
        let preferences = Arc::new(PreferencesStore::open(data_dir.join("preferences.json"))?);
        let style_packs = Arc::new(
            StylePackStore::at_data_dir_with_preferences(data_dir, &preferences.get())
                .unwrap_or_else(|_| StylePackStore::in_memory()),
        );
        let mut preference_snapshot = preferences.get();
        if !crate::cloud_sync_e2ee_store::gate::recovery_pending_for_path(
            &data_dir.join("preferences.json"),
        ) && sync_style_pack_preferences(&mut preference_snapshot, &style_packs.list()?)
        {
            preferences.set(preference_snapshot)?;
        }
        Ok(Self {
            preferences,
            history: Arc::new(HistoryStore::at_data_dir(data_dir)),
            activity: Arc::new(
                ActivityStore::at_data_dir(data_dir).unwrap_or_else(|_| ActivityStore::in_memory()),
            ),
            vocabulary: Arc::new(DictionaryStore::at_data_dir(data_dir)),
            correction_rules: Arc::new(CorrectionRuleStore::at_data_dir(data_dir)),
            style_packs,
        })
    }
}

struct MutableState {
    running: bool,
    dictation: DictationStateSnapshot,
    dictation_context: Option<Arc<DictationContext>>,
    /// The requested output target is published before async context capture
    /// completes, so a second quick-note hotkey edge can still resolve the
    /// Starting session instead of being swallowed.
    dictation_start_output_target: Option<DictationOutputTarget>,
    /// Session-local intent, including a modifier pressed while AX/credentials
    /// are still being captured. The accepted request is applied before finish
    /// by every stop entry; no Host latch survives into the next session.
    dictation_translation_requested: Option<bool>,
    dictation_destination_changed: bool,
    dictation_stop_claim: Option<SessionId>,
    dictation_start_insert_text: bool,
    credentials: CredentialsStatus,
    transcripts: HashMap<SessionId, crate::types::TranscriptAccumulator>,
    recording_fault_cleanup: Option<SessionId>,
    silence_monitor: Option<SilenceMonitor>,
}

struct SilenceMonitor {
    session_id: SessionId,
    started_at: std::time::Instant,
    detector: crate::silence_auto_stop::SilenceAutoStop,
}

// Preparation itself can switch a native input source. Register one shared
// future before polling it so cancellation can join and restore even when the
// original start caller is dropped. Synchronous progress only sees ready values.
type TextInsertionPreparation = futures_util::future::Shared<
    futures_util::future::BoxFuture<'static, Result<Arc<ActiveTextInsertion>, BackendError>>,
>;

struct ActiveTextInsertion {
    session_id: SessionId,
    insert_attempts: AtomicU64,
    platform: Arc<dyn TextInsertionSession>,
    streaming: bool,
    script: crate::shared_types::ChineseScriptPreference,
    save_streamed_text_to_clipboard: bool,
    /// Live ASR partials are shown as an in-place composition in the target.
    composition_input: bool,
    state: Mutex<ActiveTextInsertionState>,
    drained: tokio::sync::Notify,
    task_spawner: Arc<dyn TaskSpawner>,
    _resources: Mutex<Option<Arc<crate::voice_session::VoiceResourceHold>>>,
    cancel_result: Mutex<Option<Result<(), BackendError>>>,
    /// Only one native-cleanup retry worker may operate on an insertion at a time. The resource
    /// hold remains retained until native cleanup succeeds, while the worker keeps retrying with
    /// a bounded backoff rather than leaving the session with no cleanup path.
    cleanup_retry_running: AtomicBool,
    // 0: open, 1: native finalization in flight, 2: cancellation owns cleanup,
    // 3: native finalization settled, 4: cancellation cleanup settled.
    // Cancellation must join state 1 or 2 rather
    // than release the next voice session while its committed input continues.
    terminal: AtomicU8,
}

#[derive(Default)]
struct ActiveTextInsertionState {
    stream: crate::streaming_insert::StreamingInsertState,
    scheduled: bool,
    /// Newest transcript partial not yet sent as a composition update.
    partial_pending: Option<String>,
    partial_running: bool,
    /// A composition update failed; the host can no longer show partials.
    partial_failed: bool,
    /// The dictation is finishing or cancelling; no further partials are sent.
    partial_closed: bool,
}

impl ActiveTextInsertion {
    fn new(
        session_id: SessionId,
        platform: Arc<dyn TextInsertionSession>,
        context: &DictationContext,
        task_spawner: Arc<dyn TaskSpawner>,
        resources: Arc<crate::voice_session::VoiceResourceHold>,
    ) -> Arc<Self> {
        let windows_non_streaming = cfg!(target_os = "windows")
            && context.insertion.windows_insertion_mode
                != crate::shared_types::WindowsInsertionMode::SendInput;
        let platform_streaming = platform.supports_streaming();
        // Composition already owns the target text until finish replaces it. Streaming
        // polish chunks would type alongside (or into) that composition and leave the
        // raw transcript behind, so the two paths are mutually exclusive.
        let composition_input = context.insertion.composition_input;
        Arc::new(Self {
            session_id,
            insert_attempts: AtomicU64::new(0),
            platform,
            streaming: !composition_input
                && context.uses_llm_polisher()
                && platform_streaming
                && crate::streaming_insert::streaming_insert_eligible(
                    context.insertion.streaming,
                    context.polish.translation_active,
                    context.polish.chinese_script_preference
                        == crate::shared_types::ChineseScriptPreference::Traditional,
                    windows_non_streaming,
                ),
            script: context.polish.chinese_script_preference,
            save_streamed_text_to_clipboard: context.insertion.save_streamed_text_to_clipboard,
            composition_input,
            state: Mutex::new(ActiveTextInsertionState::default()),
            drained: tokio::sync::Notify::new(),
            task_spawner,
            _resources: Mutex::new(Some(resources)),
            cancel_result: Mutex::new(None),
            cleanup_retry_running: AtomicBool::new(false),
            terminal: AtomicU8::new(0),
        })
    }

    fn try_start_cleanup_retry(&self) -> bool {
        self.cleanup_retry_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn finish_cleanup_retry(&self) {
        self.cleanup_retry_running.store(false, Ordering::Release);
    }

    fn abandon_cleanup_retry(&self) {
        // The target can disappear permanently (for example, after its process exits). Release
        // this insertion's resource hold once the bounded cleanup window is exhausted; retaining
        // it forever would make every later dictation appear busy until restart.
        self._resources
            .lock()
            .expect("text insertion resources lock poisoned")
            .take();
        self.finish_cleanup_retry();
    }

    fn begin_insert_attempt(&self, operation: &str, text: &str) -> u64 {
        let attempt = self.insert_attempts.fetch_add(1, Ordering::Relaxed) + 1;
        log::info!(
            "[insert-diagnostics] session_id={} attempt={} operation={} chars={} hash={}",
            self.session_id,
            attempt,
            operation,
            text.chars().count(),
            crate::output_cleaning::privacy_text_hash(text),
        );
        attempt
    }

    async fn write_text(
        &self,
        text: String,
        operation: &str,
    ) -> Result<crate::ports::InsertWriteResult, BackendError> {
        let attempt = self.begin_insert_attempt(operation, &text);
        let result = self.platform.write(text).await;
        log::info!(
            "[insert-diagnostics] session_id={} attempt={} operation={} result={:?}",
            self.session_id,
            attempt,
            operation,
            result
                .as_ref()
                .map(|written| written.written_chars)
                .map_err(|error| error.code),
        );
        result
    }

    async fn finish_platform(&self, text: String) -> Result<InsertOutcome, BackendError> {
        let operation = if text.is_empty() {
            "finalize"
        } else {
            "insert_final"
        };
        let attempt = self.begin_insert_attempt(operation, &text);
        let result = self.platform.finish(text).await;
        log::info!(
            "[insert-diagnostics] session_id={} attempt={} operation={} result={:?}",
            self.session_id,
            attempt,
            operation,
            result.as_ref().map_err(|error| error.code),
        );
        result
    }

    fn push(self: &Arc<Self>, delta: &crate::types::PolishDelta) {
        if !self.streaming || delta.is_final {
            return;
        }
        let text =
            crate::streaming_insert::apply_chinese_script_preference(&delta.text, self.script);
        let should_spawn = {
            let mut state = self.state.lock().expect("text insertion lock poisoned");
            state.stream.push_delta(delta.offset, &text);
            if state.scheduled || state.stream.pending.is_empty() || state.stream.failed.is_some() {
                false
            } else {
                state.scheduled = true;
                true
            }
        };
        if should_spawn {
            let insertion = Arc::clone(self);
            self.task_spawner
                .spawn(Box::pin(async move { insertion.flush_loop().await }));
        }
    }

    fn has_written_text(&self) -> bool {
        !self
            .state
            .lock()
            .expect("text insertion lock poisoned")
            .stream
            .typed_text
            .is_empty()
    }

    async fn flush_loop(self: Arc<Self>) {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(
                crate::streaming_insert::STREAMING_FLUSH_INTERVAL_MS,
            ))
            .await;
            let delta = {
                let mut state = self.state.lock().expect("text insertion lock poisoned");
                if state.stream.failed.is_some() {
                    state.scheduled = false;
                    self.drained.notify_waiters();
                    return;
                }
                let delta = state.stream.take_ready_prefix();
                if delta.is_empty() {
                    // Whitespace alone waits for another delta, not another timer
                    // tick. Final reconciliation will flush a trailing suffix.
                    state.scheduled = false;
                    self.drained.notify_waiters();
                    return;
                }
                delta
            };
            let expected = delta.chars().count();
            let result = if delta.is_empty() {
                Ok(crate::ports::InsertWriteResult { written_chars: 0 })
            } else {
                self.write_text(delta.clone(), "stream").await
            };
            let mut state = self.state.lock().expect("text insertion lock poisoned");
            match result {
                Ok(result) if result.written_chars >= expected => {
                    state.stream.typed_text.push_str(&delta);
                }
                Ok(result) => {
                    let written = crate::streaming_insert::append_typed_prefix(
                        &mut state.stream.typed_text,
                        &delta,
                        result.written_chars,
                    );
                    state.stream.failed = Some(format!(
                        "host inserted only {written}/{expected} characters"
                    ));
                }
                Err(error) => state.stream.failed = Some(error.to_string()),
            }
            if state.stream.failed.is_some() || state.stream.pending.is_empty() {
                state.scheduled = false;
                self.drained.notify_waiters();
                return;
            }
        }
    }

    /// Coalesces transcript partials: only the newest one matters, so a slow host
    /// never builds a backlog of stale compositions.
    fn push_partial(self: &Arc<Self>, text: String) {
        let chars = text.chars().count();
        if !self.composition_input {
            log::debug!("[insertion] partial ignored composition_disabled chars={chars}");
            return;
        }
        let should_spawn = {
            let mut state = self.state.lock().expect("text insertion lock poisoned");
            if state.partial_closed || state.partial_failed {
                log::warn!(
                    "[insertion] partial ignored closed={} failed={} chars={chars}",
                    state.partial_closed,
                    state.partial_failed,
                );
                return;
            }
            state.partial_pending = Some(text);
            if state.partial_running {
                false
            } else {
                state.partial_running = true;
                true
            }
        };
        log::info!("[insertion] partial accepted chars={chars} scheduled={should_spawn}");
        if should_spawn {
            let insertion = Arc::clone(self);
            self.task_spawner
                .spawn(Box::pin(async move { insertion.partial_loop().await }));
        }
    }

    async fn partial_loop(self: Arc<Self>) {
        loop {
            let next = {
                let mut state = self.state.lock().expect("text insertion lock poisoned");
                let next = if state.partial_closed {
                    None
                } else {
                    state.partial_pending.take()
                };
                match next {
                    Some(text) => text,
                    None => {
                        state.partial_pending = None;
                        state.partial_running = false;
                        self.drained.notify_waiters();
                        return;
                    }
                }
            };
            let chars = next.chars().count();
            log::info!("[insertion] composition update begin chars={chars}");
            if let Err(error) = self.platform.update_composition(next).await {
                log::warn!("[insertion] composition update stopped chars={chars}: {error}");
                let mut state = self.state.lock().expect("text insertion lock poisoned");
                state.partial_failed = true;
                state.partial_pending = None;
                state.partial_running = false;
                self.drained.notify_waiters();
                return;
            }
            log::info!("[insertion] composition update complete chars={chars}");
        }
    }

    fn close_partials(&self) {
        let mut state = self.state.lock().expect("text insertion lock poisoned");
        state.partial_closed = true;
        state.partial_pending = None;
    }

    async fn wait_for_partial_drain(&self) {
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self
                .state
                .lock()
                .expect("text insertion lock poisoned")
                .partial_running
            {
                break;
            }
            notified.await;
        }
    }

    async fn wait_for_stream_drain(&self) {
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self
                .state
                .lock()
                .expect("text insertion lock poisoned")
                .scheduled
            {
                break;
            }
            notified.await;
        }
    }

    async fn finish(self: &Arc<Self>, final_text: String) -> Result<InsertOutcome, BackendError> {
        self.wait_for_stream_drain().await;
        // The final text must replace the composition only after the last
        // partial update has landed, or that update would overwrite it.
        self.close_partials();
        self.wait_for_partial_drain().await;
        self.terminal
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                BackendError::new(
                    BackendErrorCode::Cancelled,
                    "text insertion session was cancelled before completion",
                )
            })?;
        // Once native finalization is committed, a dropped IPC/stop future
        // must not abandon its input-source restoration or leave terminal=1
        // forever. The host executor owns this effect until it settles; the
        // caller only owns its response, and cancel() joins the same operation.
        let insertion = Arc::clone(self);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        self.task_spawner.spawn(Box::pin(async move {
            let result = insertion.finish_committed(final_text).await;
            // Only Windows TSF can retain a composition after failed finalization. Other hosts
            // have already settled cleanup and may cache the delivery error in their terminal.
            insertion.terminal.store(
                if cfg!(target_os = "windows") && result.is_err() {
                    0
                } else {
                    3
                },
                Ordering::Release,
            );
            insertion.drained.notify_waiters();
            let _ = result_tx.send(result);
        }));
        result_rx.await.map_err(|_| {
            BackendError::new(
                BackendErrorCode::Internal,
                "native insertion finalization task did not return a result",
            )
        })?
    }

    async fn finish_committed(&self, final_text: String) -> Result<InsertOutcome, BackendError> {
        let reconciliation = self
            .state
            .lock()
            .expect("text insertion lock poisoned")
            .stream
            .reconcile_final(&final_text);
        use crate::streaming_insert::FinalReconciliation;
        match reconciliation {
            FinalReconciliation::InsertFinal(text) => self.finish_platform(text).await,
            FinalReconciliation::WriteTail(tail) => {
                let expected = tail.chars().count();
                let written = self.write_text(tail, "tail").await;
                let complete = matches!(written, Ok(result) if result.written_chars >= expected);
                if complete {
                    if self.save_streamed_text_to_clipboard {
                        if let Err(error) = self.platform.copy(final_text).await {
                            log::warn!("failed to preserve streamed text on clipboard: {error}");
                        }
                    }
                    self.finish_platform(String::new()).await
                } else {
                    self.finish_with_fallback(final_text).await
                }
            }
            FinalReconciliation::Complete => {
                if self.save_streamed_text_to_clipboard {
                    if let Err(error) = self.platform.copy(final_text).await {
                        log::warn!("failed to preserve streamed text on clipboard: {error}");
                    }
                }
                self.finish_platform(String::new()).await
            }
            FinalReconciliation::CopyFallback(text) => self.finish_with_fallback(text).await,
        }
    }

    async fn finish_with_fallback(&self, text: String) -> Result<InsertOutcome, BackendError> {
        let copied = self.platform.copy(text).await;
        log::info!(
            "[insert-diagnostics] session_id={} operation=copy_fallback result={:?}",
            self.session_id,
            copied.as_ref().map_err(|error| error.code),
        );
        let closed = self.finish_platform(String::new()).await;
        copied?;
        closed?;
        Ok(InsertOutcome::CopiedFallback)
    }

    async fn cancel(self: &Arc<Self>) -> Result<(), BackendError> {
        self.close_partials();
        {
            let mut state = self.state.lock().expect("text insertion lock poisoned");
            state.stream.pending.clear();
            state.stream.failed = Some("text insertion session was cancelled".to_string());
        }
        // A late starter and an explicit cancel can reach this same session.
        // Both must await the single cleanup; treating the second call as an
        // immediate success would admit B while A still restores its source.
        // A failed finalization returns terminal to 0, so cancellation must
        // retry ownership instead of treating that transition as success.
        let mut cleanup_retries = 0;
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.terminal.load(Ordering::Acquire) {
                0 => {
                    if self
                        .terminal
                        .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        let insertion = Arc::clone(self);
                        self.task_spawner.spawn(Box::pin(async move {
                            insertion.wait_for_stream_drain().await;
                            // An in-flight composition update must land before the cancel clears
                            // the composition, or it would leave the transcript behind.
                            insertion.wait_for_partial_drain().await;
                            let result = insertion.platform.cancel().await;
                            log::info!(
                                "[insert-diagnostics] session_id={} operation=cancel attempts={} result={:?}",
                                insertion.session_id,
                                insertion.insert_attempts.load(Ordering::Relaxed),
                                result.as_ref().map_err(|error| error.code),
                            );
                            *insertion
                                .cancel_result
                                .lock()
                                .expect("cancel result lock poisoned") = Some(result);
                            insertion.terminal.store(4, Ordering::Release);
                            insertion.drained.notify_waiters();
                        }));
                    }
                }
                1 | 2 => notified.await,
                3 => return Ok(()),
                4 => {
                    let mut cancel_result = self
                        .cancel_result
                        .lock()
                        .expect("cancel result lock poisoned");
                    let Some(result) = cancel_result.clone() else {
                        continue;
                    };
                    match result {
                        Ok(()) => return Ok(()),
                        Err(_error) if cfg!(target_os = "windows") && cleanup_retries < 2 => {
                            if self
                                .terminal
                                .compare_exchange(4, 0, Ordering::AcqRel, Ordering::Acquire)
                                .is_ok()
                            {
                                cleanup_retries += 1;
                                *cancel_result = None;
                            }
                        }
                        Err(error) => return Err(error),
                    }
                }
                _ => return Ok(()),
            }
        }
    }
}

struct BackendEngineProgress {
    recovery: Arc<Mutex<crate::recovery::RecoveryStore>>,
    task_spawner: Arc<dyn TaskSpawner>,
    events: Arc<EventBus>,
    state: Arc<RwLock<MutableState>>,
    phase_changed: Arc<tokio::sync::Notify>,
    text_insertions: Arc<Mutex<HashMap<SessionId, TextInsertionPreparation>>>,
    raw_transcripts: Mutex<HashMap<SessionId, TranscriptAccumulator>>,
}

impl EngineProgressSink for BackendEngineProgress {
    fn publish(&self, session_id: SessionId, progress: EngineProgress) -> Result<(), BackendError> {
        match progress {
            EngineProgress::RecoveryAudio(pcm) => {
                let state = self.state.read().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                if let Some(context) = state.dictation_context.as_ref() {
                    self.recovery.lock().unwrap().audio(session_id, pcm, Arc::clone(context));
                    recovery_api::schedule_expiry(Arc::clone(&self.recovery), Arc::clone(&self.task_spawner));
                }
            }
            EngineProgress::CaptureReady => {
                let state = self.state.read().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                self.phase_changed.notify_waiters();
            }
            EngineProgress::RecordingLevel { elapsed_ms, level } => {
                let mut state = self.state.write().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                if !matches!(
                    state.dictation.phase,
                    DictationPhase::Starting | DictationPhase::Recording
                ) {
                    return Err(BackendError::new(
                        BackendErrorCode::InvalidState,
                        "recording progress arrived after recording stopped",
                    ));
                }
                let level = if level.is_finite() {
                    level.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let silence_decision = state
                    .silence_monitor
                    .as_mut()
                    .filter(|monitor| monitor.session_id == session_id)
                    .and_then(|monitor| {
                        monitor.detector.on_level(
                            level,
                            monitor.started_at + std::time::Duration::from_millis(elapsed_ms),
                        )
                    });
                if !state.dictation.recording_ready
                    || state.dictation.elapsed_ms != elapsed_ms
                    || state.dictation.level != level
                {
                    // A silent first frame at 0 ms is still proof that capture
                    // is live. Do not deduplicate it against initial zeroes.
                    state.dictation.recording_ready = true;
                    state.dictation.elapsed_ms = elapsed_ms;
                    state.dictation.level = level;
                    self.events.publish(
                        Some(session_id),
                        BackendEventKind::DictationStateChanged(state.dictation.clone()),
                    );
                }
                drop(state);
                if let Some(decision) = silence_decision {
                    let action = match decision {
                        crate::silence_auto_stop::SilenceDecision::Stop => {
                            crate::events::RecordingControlAction::Stop
                        }
                        crate::silence_auto_stop::SilenceDecision::Cancel => {
                            crate::events::RecordingControlAction::Cancel
                        }
                    };
                    self.events.publish(
                        Some(session_id),
                        BackendEventKind::RecordingControlRequested(
                            crate::events::RecordingControlRequest { session_id, action },
                        ),
                    );
                }
            }
            EngineProgress::RecordingLimitReached => {
                let state = self.state.read().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                if !matches!(
                    state.dictation.phase,
                    DictationPhase::Starting | DictationPhase::Recording
                ) {
                    return Err(BackendError::new(
                        BackendErrorCode::InvalidState,
                        "recording limit arrived after recording stopped",
                    ));
                }
                drop(state);
                self.events.publish(
                    Some(session_id),
                    BackendEventKind::RecordingControlRequested(
                        crate::events::RecordingControlRequest {
                            session_id,
                            action: crate::events::RecordingControlAction::Stop,
                        },
                    ),
                );
            }
            EngineProgress::RecordingFault(error) => {
                let mut state = self.state.write().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                state.dictation.failure_stage = Some(state.dictation.phase);
                state.dictation.failure_reason = Some(error.diagnostic_reason().into());
                state.dictation.phase = DictationPhase::Failed;
                state.dictation.message = Some(error.message);
                self.events.publish(
                    Some(session_id),
                    BackendEventKind::DictationStateChanged(state.dictation.clone()),
                );
                self.phase_changed.notify_waiters();
            }
            EngineProgress::Notification(notification) => {
                let state = self.state.read().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                drop(state);
                self.events.publish(
                    Some(session_id),
                    BackendEventKind::Notification(notification),
                );
            }
            EngineProgress::Stage(stage) => {
                let mut state = self.state.write().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                let phase = match stage {
                    EngineStage::Transcribing => DictationPhase::Transcribing,
                    EngineStage::Polishing => DictationPhase::Polishing,
                };
                if state.dictation.phase != phase {
                    state.dictation.phase = phase;
                    self.events.publish(
                        Some(session_id),
                        BackendEventKind::DictationStateChanged(state.dictation.clone()),
                    );
                    self.phase_changed.notify_waiters();
                }
            }
            EngineProgress::TranscriptDelta(mut delta) => {
                let mut state = self.state.write().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                if !matches!(
                    state.dictation.phase,
                    DictationPhase::Starting
                        | DictationPhase::Recording
                        | DictationPhase::Transcribing
                ) {
                    return Err(BackendError::new(
                        BackendErrorCode::InvalidState,
                        "transcript delta arrived after transcription completed",
                    ));
                }
                // Traditional final text was cleaned before correction and polishing.
                let activation_phrases = state
                    .dictation_context
                    .as_ref()
                    .filter(|context| {
                        !delta.is_final
                            || context.pipeline_mode
                                == crate::shared_types::PipelineMode::Multimodal
                    })
                    .and_then(|context| context.voice_activation.clone());
                if let Some(commands) = activation_phrases {
                    let mut raw_transcripts = self
                        .raw_transcripts
                        .lock()
                        .expect("raw transcript lock poisoned");
                    let raw_transcript = raw_transcripts.entry(session_id).or_insert_with(|| {
                        let mut transcript = TranscriptAccumulator::default();
                        if let Some(existing) = state.transcripts.get(&session_id) {
                            let seed = crate::types::TranscriptDelta {
                                text: existing.text().to_string(),
                                offset: 0,
                                is_final: false,
                            };
                            let _ = transcript.apply(&seed);
                        }
                        transcript
                    });
                    raw_transcript.apply(&delta)?;
                    let cleaned = commands.clean(raw_transcript.text());
                    delta = crate::types::TranscriptDelta {
                        text: cleaned,
                        offset: 0,
                        is_final: delta.is_final,
                    };
                }
                let transcript = {
                    let accumulator = state.transcripts.entry(session_id).or_default();
                    accumulator.apply(&delta)?;
                    accumulator.text().to_string()
                };
                let is_partial = !delta.is_final;
                let transcript_chars = transcript.chars().count();
                drop(state);
                if is_partial {
                    let insertion = self
                        .text_insertions
                        .lock()
                        .expect("text insertion registry lock poisoned")
                        .get(&session_id)
                        .and_then(|preparation| preparation.peek())
                        .and_then(|result| result.as_ref().ok())
                        .cloned();
                    log::info!(
                        "[transcript] partial routed session={} offset={} delta_chars={} accumulated_chars={} insertion_ready={}",
                        session_id,
                        delta.offset,
                        delta.text.chars().count(),
                        transcript_chars,
                        insertion.is_some(),
                    );
                    if let Some(insertion) = insertion {
                        insertion.push_partial(transcript);
                    }
                }
                self.events
                    .publish(Some(session_id), BackendEventKind::TranscriptDelta(delta));
            }
            EngineProgress::PolishDelta(delta) => {
                let state = self.state.read().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                if state.dictation.phase != DictationPhase::Polishing {
                    return Err(BackendError::new(
                        BackendErrorCode::InvalidState,
                        "polish delta arrived outside the polishing phase",
                    ));
                }
                drop(state);
                if let Some(insertion) = self
                    .text_insertions
                    .lock()
                    .expect("text insertion registry lock poisoned")
                    .get(&session_id)
                    .and_then(|preparation| preparation.peek())
                    .and_then(|result| result.as_ref().ok())
                    .cloned()
                {
                    insertion.push(&delta);
                }
                self.events
                    .publish(Some(session_id), BackendEventKind::PolishDelta(delta));
            }
        }
        Ok(())
    }
}

/// Which kind of recognizer the next dictation uses — see OpenLessBackend::asr_route().
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AsrRoute {
    Cloud,
    Local,
    /// Local recognition with no usable polish channel: the raw transcript
    /// is the output (see capture_dictation_context_with_host).
    LocalRaw,
    /// No usable channel: the next dictation would fail to start.
    Unavailable,
}

/// Which recognizer produced the dictations in history — see
/// OpenLessBackend::asr_usage().
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AsrUsage {
    pub local: u64,
    pub cloud: u64,
    /// Whether the latest dictation was recognized locally; None without history.
    pub last_local: Option<bool>,
}

pub struct OpenLessBackend {
    config: BackendConfig,
    startup_error: Option<BackendError>,
    deps: BackendDependencies,
    clock: Arc<dyn Clock>,
    events: Arc<EventBus>,
    state: Arc<RwLock<MutableState>>,
    phase_changed: Arc<tokio::sync::Notify>,
    hotkey: Mutex<crate::hotkey_interpreter::HotkeyInterpreter>,
    hotkey_dispatch_gate: tokio::sync::Mutex<()>,
    pending_audio_captures:
        Arc<Mutex<HashMap<PendingAudioCaptureKey, Box<dyn PendingAudioCapture>>>>,
    less_computer_hotkey_press_at: Mutex<Option<std::time::Instant>>,
    vocabulary: Arc<DictionaryStore>,
    correction_rules: Arc<CorrectionRuleStore>,
    vocabulary_revision: Arc<AtomicU64>,
    history: Arc<HistoryStore>,
    temporary_results: Mutex<crate::temporary_results::TemporaryResults>,
    recovery: Arc<Mutex<crate::recovery::RecoveryStore>>,
    history_revision: Arc<AtomicU64>,
    activity: Arc<ActivityStore>,
    style_packs: Arc<StylePackStore>,
    style_pack_revision: Arc<AtomicU64>,
    preferences: Arc<PreferencesStore>,
    preferences_revision: Arc<AtomicU64>,
    settings_write_gate: Arc<Mutex<()>>,
    // Serialize channel ownership changes through runtime cleanup, not status reads.
    local_asr_channel_gate: tokio::sync::Mutex<()>,
    cloud_sync: Option<crate::cloud_sync::CloudSyncService>,
    encrypted_sync: Option<crate::cloud_sync_e2ee::EncryptedSyncService>,
    encrypted_sync_store: Option<Arc<crate::cloud_sync_e2ee_store::CoreSyncStore>>,
    local_migration_store: Arc<crate::cloud_sync_e2ee_store::CoreSyncStore>,
    pending_corrections: Arc<Mutex<Vec<PendingCorrection>>>,
    edit_observation_generation: Arc<AtomicU64>,
    text_insertions: Arc<Mutex<HashMap<SessionId, TextInsertionPreparation>>>,
    voice_sessions: Arc<crate::voice_session::VoiceSessionGate>,
    runtime_start_work: Arc<crate::voice_session::RuntimeActivityGate>,
    less_computer_voice_controls: Arc<Mutex<HashMap<SessionId, Arc<VoiceCaptureControl>>>>,
    voice_activation_handle: Arc<Mutex<Option<Arc<dyn crate::ports::VoiceActivationHandle>>>>,
    voice_activation_generation: Arc<AtomicU64>,
    voice_activation_handoff_generation: AtomicU64,
    voice_activation_configure_gate: tokio::sync::Mutex<()>,
    backend_lifecycle_gate: tokio::sync::Mutex<()>,
    backend_shutdown_requested: AtomicBool,
    voice_activation_session: Arc<Mutex<Option<crate::voice_activation::VoiceActivationSession>>>,
}

struct VoiceActivationHandoffGuard {
    backend: Arc<OpenLessBackend>,
    generation: u64,
}

impl Drop for VoiceActivationHandoffGuard {
    fn drop(&mut self) {
        let _ = self
            .backend
            .voice_activation_handoff_generation
            .compare_exchange(self.generation, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

#[path = "cloud_sync_e2ee/api.rs"]
mod encrypted_sync_api;
#[path = "recovery/api.rs"]
mod recovery_api;
#[path = "github_private_sync/backend.rs"]
mod private_sync_api;

struct HistoryProviderAttribution {
    asr_provider: Option<String>,
    asr_model: Option<String>,
    llm_provider: Option<String>,
    llm_model: Option<String>,
    asr_ms: Option<u64>,
    polish_ms: Option<u64>,
}

struct CoreEditObservationSink {
    session_id: SessionId,
    vocabulary: Arc<DictionaryStore>,
    vocabulary_revision: Arc<AtomicU64>,
    settings_write_gate: Arc<Mutex<()>>,
    settings: crate::shared_types::VocabularyLearningSettings,
    expected_generation: u64,
    generation: Arc<AtomicU64>,
    typed_text: String,
    pending: Arc<Mutex<Vec<PendingCorrection>>>,
    events: Arc<EventBus>,
}

impl EditObservationSink for CoreEditObservationSink {
    fn session_id(&self) -> Option<SessionId> {
        Some(self.session_id)
    }

    fn observation_duration(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.settings.observation_seconds as u64)
    }

    fn publish(&self, edit: crate::host_document::EditPair) -> bool {
        // Dropping the native watcher is asynchronous on macOS: a queued AX
        // callback may still arrive after the next session starts. The Core
        // generation is therefore the authoritative stale-report barrier.
        if self.generation.load(Ordering::Acquire) != self.expected_generation {
            return false;
        }
        if crate::host_document::learning_contains_sensitive_context(&edit) {
            return false;
        }
        let rules = crate::host_document::learned_rules_with_max_chars(
            &edit,
            self.settings.max_phrase_chars as usize,
        );
        let single_word_change = rules.len() == 1;
        let mut published = false;
        for rule in rules {
            // Validate the recovered word, not a lone changed character (or
            // an empty spelling insertion). Reject words absent from this insertion.
            if !self.typed_text.contains(&rule.pattern) {
                log::debug!("observed vocabulary candidate outside inserted text");
                continue;
            }
            if self.settings.auto_add
                && single_word_change
                && crate::host_document::automatic_learning_is_safe(&edit, &rule)
            {
                // Serialize auto-save with opt-out/settings changes, and recheck
                // the stale-session barrier immediately before persistence.
                let _settings = self
                    .settings_write_gate
                    .lock()
                    .expect("settings write gate poisoned");
                if self.generation.load(Ordering::Acquire) != self.expected_generation {
                    return published;
                }
                match self
                    .vocabulary
                    .add_if_absent(rule.replacement, Some(LEARNED_VOCAB_NOTE.to_owned()))
                {
                    Ok(added) => {
                        published = true;
                        if let Some(entry) = added {
                            let revision =
                                self.vocabulary_revision.fetch_add(1, Ordering::AcqRel) + 1;
                            self.events.publish(
                                None,
                                BackendEventKind::VocabularyChanged(VocabularyChange { revision }),
                            );
                            self.events.publish(
                                Some(self.session_id),
                                BackendEventKind::VocabularyLearned { entry_id: entry.id },
                            );
                        }
                    }
                    Err(_) => log::warn!("automatic vocabulary persistence failed"),
                }
                continue;
            }
            if self.settings.auto_add {
                // Ambiguous rewrites are not collected or silently converted into rules.
                continue;
            }
            match queue_pending_correction_state(
                &self.pending,
                &self.events,
                rule.pattern,
                rule.replacement,
                Some((&self.generation, self.expected_generation)),
                self.settings.suggestion_seconds,
            ) {
                Ok(_) => published = true,
                Err(error) => log::warn!("failed to queue observed correction: {error}"),
            }
        }
        if !published {
            log::debug!("observed edit produced no eligible vocabulary candidate");
        }
        published
    }
}

fn queue_pending_correction_state(
    pending: &Arc<Mutex<Vec<PendingCorrection>>>,
    events: &Arc<EventBus>,
    pattern: String,
    replacement: String,
    generation: Option<(&AtomicU64, u64)>,
    suggestion_seconds: u32,
) -> Result<Option<PendingCorrection>, BackendError> {
    if pattern.trim().is_empty() || replacement.trim().is_empty() {
        return Err(BackendError::new(
            BackendErrorCode::InvalidArgument,
            "correction pattern and replacement are required",
        ));
    }
    let (suggestion, snapshot) = {
        let mut pending = pending.lock().expect("pending correction lock poisoned");
        if generation.is_some_and(|(current, expected)| current.load(Ordering::Acquire) != expected)
        {
            return Ok(None);
        }
        let now = chrono::Utc::now().timestamp_millis();
        pending.retain(|item| item.expires_at_ms > now);
        if pending
            .iter()
            .any(|item| item.pattern == pattern && item.replacement == replacement)
        {
            return Ok(None);
        }
        if pending.len() >= MAX_PENDING_CORRECTIONS {
            pending.remove(0);
        }
        let suggestion = PendingCorrection {
            id: uuid::Uuid::new_v4().to_string(),
            expires_at_ms: now + i64::from(suggestion_seconds.clamp(5, 60)) * 1000,
            pattern,
            replacement,
        };
        pending.push(suggestion.clone());
        (suggestion, pending.clone())
    };
    events.publish(
        None,
        BackendEventKind::VocabularySuggestionsChanged(snapshot),
    );
    Ok(Some(suggestion))
}

fn settings_transaction_error(
    mut primary: BackendError,
    compensation_errors: Vec<BackendError>,
) -> BackendError {
    if compensation_errors.is_empty() {
        return primary;
    }
    primary.details = Some(serde_json::json!({
        "primaryError": primary.clone(),
        "compensationErrors": compensation_errors,
    }));
    primary
}

impl HistoryProviderAttribution {
    fn from_context(
        context: &DictationContext,
        llm_used: bool,
        asr_ms: Option<u64>,
        polish_ms: Option<u64>,
        asr_call_label: Option<&crate::auxiliary::AsrCallLabel>,
        llm_call_label: Option<&crate::polish::LlmCallLabel>,
    ) -> Self {
        match context.pipeline_mode {
            crate::shared_types::PipelineMode::Traditional => Self {
                asr_provider: Some(
                    asr_call_label
                        .map(|label| label.provider.clone())
                        .unwrap_or_else(|| context.asr.provider_id.clone()),
                ),
                asr_model: asr_call_label
                    .and_then(|label| label.model.clone())
                    .or_else(|| context.asr.model.clone()),
                llm_provider: llm_used.then(|| {
                    llm_call_label
                        .map(|label| label.provider.clone())
                        .unwrap_or_else(|| context.llm.provider_id.clone())
                }),
                llm_model: llm_used
                    .then(|| {
                        llm_call_label
                            .map(|label| label.model.clone())
                            .or_else(|| context.llm.model.clone())
                    })
                    .flatten(),
                asr_ms,
                polish_ms,
            },
            crate::shared_types::PipelineMode::Multimodal => Self {
                asr_provider: None,
                asr_model: None,
                llm_provider: Some(context.omni.provider_id.clone()),
                llm_model: context.omni.model.clone(),
                asr_ms: None,
                polish_ms,
            },
        }
    }
}

struct CoreVoiceActivationSink {
    events: Arc<EventBus>,
}

impl crate::ports::VoiceActivationSink for CoreVoiceActivationSink {
    fn publish(
        &self,
        signal: crate::voice_activation::VoiceActivationSignal,
    ) -> Result<(), BackendError> {
        use crate::voice_activation::{VoiceActivationPhase, VoiceActivationSignal};
        let (generation, phase, session_id) = match signal {
            VoiceActivationSignal::WakeDetected {
                activation_generation,
            } => (
                activation_generation,
                VoiceActivationPhase::WakeDetected,
                None,
            ),
            VoiceActivationSignal::FinishDetected {
                activation_generation,
                session_id,
            } => (
                activation_generation,
                VoiceActivationPhase::Finishing,
                Some(session_id),
            ),
            VoiceActivationSignal::RuntimeStateChanged {
                activation_generation,
                phase,
            } => (activation_generation, phase, None),
        };
        self.events.publish(
            None,
            BackendEventKind::VoiceActivationStateChanged(
                crate::voice_activation::VoiceActivationStateSnapshot {
                    phase,
                    activation_generation: generation,
                    session_id,
                    message: None,
                },
            ),
        );
        Ok(())
    }
}

fn map_voice_activation_error(error: crate::ports::VoiceActivationError) -> BackendError {
    let (code, message) = match error {
        crate::ports::VoiceActivationError::Unsupported => (
            BackendErrorCode::Unsupported,
            "voice activation is unsupported".into(),
        ),
        crate::ports::VoiceActivationError::ModelMissing => (
            BackendErrorCode::InvalidState,
            "voice activation model is not installed".into(),
        ),
        crate::ports::VoiceActivationError::PermissionDenied => (
            BackendErrorCode::PermissionDenied,
            "microphone permission was denied".into(),
        ),
        crate::ports::VoiceActivationError::MicBusy => (
            BackendErrorCode::Busy,
            "microphone is already in use".into(),
        ),
        crate::ports::VoiceActivationError::InvalidConfig(message)
        | crate::ports::VoiceActivationError::Runtime(message) => {
            (BackendErrorCode::InvalidState, message)
        }
    };
    BackendError::new(code, message)
}

fn voice_activation_failure_phase(
    code: BackendErrorCode,
) -> crate::voice_activation::VoiceActivationPhase {
    match code {
        BackendErrorCode::Unsupported => crate::voice_activation::VoiceActivationPhase::Unavailable,
        BackendErrorCode::PermissionDenied => {
            crate::voice_activation::VoiceActivationPhase::PermissionDenied
        }
        BackendErrorCode::Busy => crate::voice_activation::VoiceActivationPhase::MicBusy,
        _ => crate::voice_activation::VoiceActivationPhase::Failed,
    }
}

impl OpenLessBackend {
    /// Construct an explicitly unavailable Core so the native shell can show
    /// its startup error instead of panicking before any window is visible.
    /// This path never opens the user's files or a credential store.
    pub fn blocked_startup(mut config: BackendConfig, error: BackendError) -> Self {
        // A blocked backend must never touch the caller's failed data path. Use
        // an isolated temporary store solely to satisfy the normal constructor.
        config.data_dir =
            std::env::temp_dir().join(format!("openless-startup-blocked-{}", uuid::Uuid::new_v4()));
        let repositories = BackendRepositories {
            preferences: Arc::new(PreferencesStore::in_memory()),
            history: Arc::new(HistoryStore::at_path(std::path::PathBuf::new())),
            activity: Arc::new(ActivityStore::in_memory()),
            vocabulary: Arc::new(DictionaryStore::at_path(std::path::PathBuf::new())),
            correction_rules: Arc::new(CorrectionRuleStore::at_path(std::path::PathBuf::new())),
            style_packs: Arc::new(StylePackStore::in_memory()),
        };
        let denied = error.clone();
        let guard: crate::domains::RuntimeRestoreGuard = Arc::new(move || Err(denied.clone()));
        // The constructor binds the runtime guard for every runtime entry point.
        // Supply the blocked guard during construction so it is not replaced after
        // the OnceLock-based bindings have already been initialized.
        let mut backend = Self::new_with_repositories_and_clock_and_restore_guard(
            config,
            BackendDependencies::unsupported(),
            repositories,
            Arc::new(SystemClock),
            Some(Arc::clone(&guard)),
        )
        .expect("memory-only blocked backend is constructible");
        backend.startup_error = Some(error);
        backend
    }

    pub fn startup_error(&self) -> Option<BackendError> {
        self.startup_error.clone()
    }

    pub fn bind_restore_runtime_effects(
        &self,
        effects: Arc<dyn crate::config::RestoreRuntimeEffects>,
    ) -> Result<(), BackendError> {
        self.local_migration_store
            .bind_runtime_effects(effects)
            .map_err(|_| {
                BackendError::new(
                    BackendErrorCode::InvalidState,
                    "restore runtime effects binding failed",
                )
            })?;
        Ok(())
    }

    /// Called after a complete journal target has reached its Host effects.
    /// This resets ephemeral interpreters only; it never writes repositories.
    pub fn reset_restored_runtime_preferences(&self) {
        self.hotkey
            .lock()
            .expect("hotkey interpreter lock poisoned")
            .reset();
        self.disarm_edit_observation();
    }

    pub fn new(config: BackendConfig, deps: BackendDependencies) -> Result<Self, BackendError> {
        if config.data_dir.as_os_str().is_empty() {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "data directory is required",
            ));
        }
        let repositories = BackendRepositories::open(&config.data_dir)?;
        Self::new_with_repositories_and_clock(config, deps, repositories, Arc::new(SystemClock))
    }

    pub fn new_with_clock(
        config: BackendConfig,
        deps: BackendDependencies,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, BackendError> {
        if config.data_dir.as_os_str().is_empty() {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "data directory is required",
            ));
        }
        let repositories = BackendRepositories::open(&config.data_dir)?;
        Self::new_with_repositories_and_clock(config, deps, repositories, clock)
    }

    pub fn new_with_repositories(
        config: BackendConfig,
        deps: BackendDependencies,
        repositories: BackendRepositories,
    ) -> Result<Self, BackendError> {
        Self::new_with_repositories_and_clock(config, deps, repositories, Arc::new(SystemClock))
    }

    pub fn new_with_repositories_and_clock(
        config: BackendConfig,
        deps: BackendDependencies,
        repositories: BackendRepositories,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, BackendError> {
        Self::new_with_repositories_and_clock_and_restore_guard(
            config,
            deps,
            repositories,
            clock,
            None,
        )
    }

    fn new_with_repositories_and_clock_and_restore_guard(
        config: BackendConfig,
        mut deps: BackendDependencies,
        repositories: BackendRepositories,
        clock: Arc<dyn Clock>,
        restore_guard: Option<crate::domains::RuntimeRestoreGuard>,
    ) -> Result<Self, BackendError> {
        if config.data_dir.as_os_str().is_empty() {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "data directory is required",
            ));
        }
        let events = Arc::new(EventBus::new(256));
        // 保留裁剪与「最近 N 分钟」必须跟着注入的时钟走：同一个后端里
        // `created_at` 已经用 `clock` 生成，裁剪却偷读系统时钟的话，测试/
        // 回放的固定时钟下刚写入的条目会在写入瞬间被判超期。
        repositories.history.attach_clock(Arc::clone(&clock));
        let preferences_revision = Arc::new(AtomicU64::new(0));
        let style_pack_revision = Arc::new(AtomicU64::new(0));
        let history_revision = Arc::new(AtomicU64::new(0));
        let vocabulary_revision = Arc::new(AtomicU64::new(0));
        let settings_write_gate = Arc::new(Mutex::new(()));
        deps.services.less_computer.bind_testing_features(
            Arc::clone(&repositories.preferences),
            Arc::clone(&settings_write_gate),
        );
        let voice_sessions = Arc::clone(&deps.services.voice_sessions);
        let runtime_start_work = Arc::new(crate::voice_session::RuntimeActivityGate::default());
        if repositories.preferences.has_host_projection() {
            voice_sessions.bind_configuration_starts(&runtime_start_work);
            if let Some(service) = &deps.services.experimental_asr { service.bind_configuration_gate(Arc::clone(&voice_sessions)); }
        }
        deps.services.selection_voice =
            Arc::new(crate::selection_voice_service::SelectionVoiceService::new(
                BackendEventPublisher::new(Arc::clone(&events)),
                Arc::clone(&repositories.preferences),
                Arc::clone(&repositories.history),
                Arc::clone(&history_revision),
                Arc::clone(&clock),
                Arc::clone(&repositories.vocabulary),
                Arc::clone(&vocabulary_revision),
                Arc::clone(&repositories.correction_rules),
                Arc::clone(&repositories.activity),
                Arc::clone(&deps.credential_store),
                Arc::clone(&repositories.style_packs),
                deps.selection_polisher.clone(),
                Arc::clone(&voice_sessions),
            ));
        if let Some(process) = deps.services.take_coding_agent_process() {
            let runner = Arc::new(crate::coding_agent::CodingAgentRunner::new(Arc::clone(
                &process,
            )));
            deps.services.less_computer.bind_runner(Arc::clone(&runner));
            deps.services.coding_agent = Arc::new(crate::coding_agent::CodingAgentService::new(
                runner,
                process,
                Arc::clone(&deps.services.less_computer),
                BackendEventPublisher::new(Arc::clone(&events)),
                Arc::clone(&repositories.preferences),
                Arc::clone(&settings_write_gate),
            ));
        }
        if let Some(runtime) = deps.local_asr_runtime.take() {
            let model_store = match deps.services.model_store.clone() {
                Some(store) => store,
                None => {
                    let store = Arc::new(crate::model_store::ModelStore::new(
                        crate::model_store::ModelStoreConfig::new(config.data_dir.join("models"))?,
                    )?);
                    deps.services.configure_model_store(Arc::clone(&store));
                    store
                }
            };
            let legacy_root = config.data_dir.join("models");
            model_store.migrate_legacy_root(&legacy_root)?;
            let current_root = model_store.models_root_dir();
            if current_root != legacy_root {
                model_store.migrate_legacy_root(&current_root)?;
            }
            let model_events = BackendEventPublisher::new(Arc::clone(&events));
            model_store.set_progress_sink(Arc::new(
                move |progress: crate::ModelDownloadProgress| {
                    model_events.publish(
                        None,
                        BackendEventKind::LocalAsrDownloadProgress(
                            crate::events::LocalAsrDownloadProgress {
                                runtime: match progress.runtime {
                                    crate::LocalAsrRuntime::Generic => {
                                        crate::events::LocalAsrRuntimeKind::Generic
                                    }
                                    crate::LocalAsrRuntime::Foundry => {
                                        crate::events::LocalAsrRuntimeKind::Foundry
                                    }
                                    crate::LocalAsrRuntime::SherpaOnnx => {
                                        crate::events::LocalAsrRuntimeKind::SherpaOnnx
                                    }
                                },
                                model_id: progress.model_id,
                                file: progress.file,
                                file_index: progress.file_index,
                                file_count: progress.file_count,
                                bytes_downloaded: progress.bytes_downloaded,
                                bytes_total: progress.bytes_total,
                                phase: match progress.phase {
                                    crate::ModelDownloadPhase::Started => {
                                        crate::events::LocalAsrDownloadPhase::Started
                                    }
                                    crate::ModelDownloadPhase::Progress => {
                                        crate::events::LocalAsrDownloadPhase::Progress
                                    }
                                    crate::ModelDownloadPhase::Finished => {
                                        crate::events::LocalAsrDownloadPhase::Finished
                                    }
                                    crate::ModelDownloadPhase::Cancelled => {
                                        crate::events::LocalAsrDownloadPhase::Cancelled
                                    }
                                    crate::ModelDownloadPhase::Failed => {
                                        crate::events::LocalAsrDownloadPhase::Failed
                                    }
                                },
                                error: progress.error,
                            },
                        ),
                    );
                },
            ));
            deps.services.local_asr = Arc::new(crate::local_asr_service::LocalAsrService::new(
                Arc::clone(&repositories.preferences),
                runtime,
                model_store,
                config.data_dir.join("models"),
                BackendEventPublisher::new(Arc::clone(&events)),
                Arc::clone(&preferences_revision),
                Arc::clone(&deps.credential_store),
            ));
        }
        let mut encrypted_sync = None;
        let mut encrypted_sync_store = None;
        let cloud_sync = if let Some(mut marketplace_config) = deps.marketplace_config.take() {
            let github_client_id = marketplace_config.github_client_id.clone();
            let sync_config = marketplace_config.encrypted_sync_config.take();
            let marketplace = Arc::new(crate::marketplace::MarketplaceService::new(
                marketplace_config,
                Arc::clone(&deps.credential_store),
                Arc::clone(&repositories.preferences),
                Arc::clone(&repositories.style_packs),
                BackendEventPublisher::new(Arc::clone(&events)),
                Arc::clone(&style_pack_revision),
            )?);
            deps.services.marketplace = marketplace.clone();
            if let Some(sync_config) = sync_config {
                let (service, store) = crate::cloud_sync_e2ee::build(
                    sync_config,
                    &config.data_dir,
                    repositories.clone(),
                    Arc::clone(&deps.credential_store),
                    Arc::clone(&marketplace),
                    github_client_id,
                    BackendEventPublisher::new(Arc::clone(&events)),
                    Arc::clone(&deps.task_spawner),
                )?;
                encrypted_sync = Some(service);
                encrypted_sync_store = Some(store);
            }
            Some(crate::cloud_sync::CloudSyncService::new(
                marketplace,
                repositories.clone(),
                Arc::clone(&settings_write_gate),
                encrypted_sync.is_none(),
            ))
        } else {
            None
        };
        let local_migration_store = if let Some(store) = &encrypted_sync_store {
            Arc::clone(store)
        } else {
            crate::cloud_sync_e2ee::build_local_store(
                &config.data_dir,
                repositories.clone(),
                Arc::clone(&deps.credential_store),
                env!("CARGO_PKG_VERSION").into(),
                Arc::clone(&deps.task_spawner),
            )?
        };
        match (
            deps.selection_runtime.take(),
            deps.selection_polisher.take(),
        ) {
            (Some(runtime), Some(polisher)) => {
                deps.services.selection =
                    Arc::new(crate::selection_service::SelectionService::new(
                        crate::selection_service::SelectionServiceDependencies {
                            preferences: Arc::clone(&repositories.preferences),
                            style_packs: Arc::clone(&repositories.style_packs),
                            runtime,
                            polisher,
                            host_actions: Arc::clone(&deps.host_actions),
                            events: BackendEventPublisher::new(Arc::clone(&events)),
                            history: Arc::clone(&repositories.history),
                            history_revision: Arc::clone(&history_revision),
                            clock: Arc::clone(&clock),
                            vocabulary: Arc::clone(&repositories.vocabulary),
                            vocabulary_revision: Arc::clone(&vocabulary_revision),
                            correction_rules: Arc::clone(&repositories.correction_rules),
                            activity: Arc::clone(&repositories.activity),
                            credential_store: Arc::clone(&deps.credential_store),
                        },
                    ));
            }
            (None, None) => {}
            _ => {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    "selection runtime and polisher must be configured together",
                ));
            }
        }
        if let Some(runtime) = deps.qa_runtime.take() {
            deps.services.qa = Arc::new(crate::qa_service::QaService::new_with_persistence(
                runtime,
                Arc::clone(&deps.host_actions),
                crate::qa_service::QaPersistence::new(
                    Arc::clone(&repositories.preferences),
                    Arc::clone(&repositories.history),
                    Arc::clone(&history_revision),
                    Arc::clone(&clock),
                ),
                Arc::clone(&deps.services.selection_voice),
                Arc::clone(&voice_sessions),
            ));
        }
        deps.services
            .selection_voice
            .bind_qa(Arc::downgrade(&deps.services.qa));
        if let Some((polisher, transcription)) = deps.services.take_auxiliary_runtime() {
            deps.services.auxiliary = Arc::new(crate::auxiliary::AuxiliaryService::new(
                Arc::clone(&repositories.preferences),
                Arc::clone(&repositories.style_packs),
                Arc::clone(&repositories.vocabulary),
                Arc::clone(&deps.credential_store),
                polisher,
                transcription,
                Arc::clone(&deps.task_spawner),
            ));
        }
        deps.services
            .qa
            .bind_event_publisher(BackendEventPublisher::new(Arc::clone(&events)));
        deps.services
            .less_computer
            .bind_event_publisher(BackendEventPublisher::new(Arc::clone(&events)));
        deps.services
            .remote_input
            .bind_event_publisher(BackendEventPublisher::new(Arc::clone(&events)));
        {
            let store = &local_migration_store;
            let guard: crate::domains::RuntimeRestoreGuard = restore_guard.unwrap_or_else(|| {
                let weak_store = Arc::downgrade(&local_migration_store);
                Arc::new(move || {
                    let store = weak_store.upgrade().ok_or_else(|| {
                        BackendError::new(
                            BackendErrorCode::InvalidState,
                            "runtime restore source is unavailable",
                        )
                    })?;
                    store.ensure_runtime_available().map_err(|_| {
                        BackendError::new(
                            BackendErrorCode::Busy,
                            "encrypted sync restore must finish before starting runtime work",
                        )
                    })
                })
            });
            voice_sessions.bind_restore_guard(Arc::clone(&guard))?;
            runtime_start_work.bind(Arc::clone(&guard), Arc::clone(&deps.task_spawner))?;
            deps.services
                .qa
                .bind_runtime_restore_guard(Arc::clone(&guard), Arc::clone(&deps.task_spawner))?;
            deps.services
                .selection
                .bind_runtime_restore_guard(Arc::clone(&guard), Arc::clone(&deps.task_spawner))?;
            deps.services
                .selection_voice
                .bind_runtime_restore_guard(guard, Arc::clone(&deps.task_spawner))?;
            let voice = Arc::downgrade(&voice_sessions);
            let starts = Arc::downgrade(&runtime_start_work);
            let qa = Arc::downgrade(&deps.services.qa);
            let selection = Arc::downgrade(&deps.services.selection);
            let selection_voice = Arc::downgrade(&deps.services.selection_voice);
            // Each probe releases its lock before the next one. Starts check
            // Store's already-raised flag while holding the matching lock.
            // Both directions are weak, so neither binding owns the backend.
            store
                .bind_runtime_idle_probe(Arc::new(move || {
                    voice
                        .upgrade()
                        .is_some_and(|gate| gate.runtime_restore_idle())
                        && starts
                            .upgrade()
                            .is_some_and(|gate| gate.runtime_restore_idle())
                        && qa
                            .upgrade()
                            .is_some_and(|service| service.runtime_restore_idle())
                        && selection
                            .upgrade()
                            .is_some_and(|service| service.runtime_restore_idle())
                        && selection_voice
                            .upgrade()
                            .is_some_and(|service| service.runtime_restore_idle())
                }))
                .map_err(|_| {
                    BackendError::new(
                        BackendErrorCode::InvalidState,
                        "failed to bind encrypted sync runtime barrier",
                    )
                })?;
        }
        Ok(Self {
            config,
            startup_error: None,
            deps,
            clock,
            events,
            state: Arc::new(RwLock::new(MutableState {
                running: false,
                dictation: DictationStateSnapshot::default(),
                dictation_context: None,
                dictation_start_output_target: None,
                dictation_translation_requested: None,
                dictation_destination_changed: false,
                dictation_stop_claim: None,
                dictation_start_insert_text: false,
                credentials: CredentialsStatus::default(),
                transcripts: HashMap::new(),
                recording_fault_cleanup: None,
                silence_monitor: None,
            })),
            phase_changed: Arc::new(tokio::sync::Notify::new()),
            hotkey: Mutex::new(crate::hotkey_interpreter::HotkeyInterpreter::default()),
            hotkey_dispatch_gate: tokio::sync::Mutex::new(()),
            pending_audio_captures: Arc::new(Mutex::new(HashMap::new())),
            less_computer_hotkey_press_at: Mutex::new(None),
            vocabulary: repositories.vocabulary,
            correction_rules: repositories.correction_rules,
            vocabulary_revision,
            history: repositories.history,
            temporary_results: Mutex::new(Default::default()),
            recovery: Arc::new(Mutex::new(Default::default())),
            history_revision,
            activity: repositories.activity,
            style_packs: repositories.style_packs,
            style_pack_revision,
            preferences: repositories.preferences,
            preferences_revision,
            settings_write_gate,
            local_asr_channel_gate: tokio::sync::Mutex::new(()),
            cloud_sync,
            encrypted_sync,
            encrypted_sync_store,
            local_migration_store,
            pending_corrections: Arc::new(Mutex::new(Vec::new())),
            edit_observation_generation: Arc::new(AtomicU64::new(0)),
            text_insertions: Arc::new(Mutex::new(HashMap::new())),
            voice_sessions,
            runtime_start_work,
            less_computer_voice_controls: Arc::new(Mutex::new(HashMap::new())),
            voice_activation_handle: Arc::new(Mutex::new(None)),
            voice_activation_generation: Arc::new(AtomicU64::new(0)),
            voice_activation_handoff_generation: AtomicU64::new(0),
            voice_activation_configure_gate: tokio::sync::Mutex::new(()),
            backend_lifecycle_gate: tokio::sync::Mutex::new(()),
            backend_shutdown_requested: AtomicBool::new(false),
            voice_activation_session: Arc::new(Mutex::new(None)),
        })
    }

    /// Hosts can inspect settings during recovery, but must defer runtime
    /// startup effects until this succeeds. Task admission itself is also
    /// guarded under Core's runtime locks; this check is not a session lease.
    pub fn ensure_runtime_ready(&self) -> Result<(), BackendError> {
        if let Some(error) = &self.startup_error {
            return Err(error.clone());
        }
        self.local_migration_store
            .ensure_runtime_available()
            .map_err(|_| {
                BackendError::new(
                    BackendErrorCode::Busy,
                    "encrypted sync restore must finish before starting runtime work",
                )
            })?;
        Ok(())
    }

    /// Configure the opt-in local voice activation listener from the current
    /// preference snapshot. Reconfiguration replaces the previous native
    /// handle only after it has been stopped, so one process owns one mic.
    pub async fn configure_voice_activation(&self) -> Result<(), BackendError> {
        let _configure_gate = self.voice_activation_configure_gate.lock().await;
        let preferences = self.get_preferences();
        if self
            .voice_activation_session
            .lock()
            .expect("voice activation session lock poisoned")
            .is_some()
            && preferences.voice_activation_enabled
        {
            return Ok(());
        }
        // Invalidate callbacks before awaiting the old runtime. Sherpa may have
        // queued a final callback while its cancellation is being observed.
        let generation = self
            .voice_activation_generation
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        self.voice_activation_handoff_generation
            .store(0, Ordering::Release);
        self.voice_activation_session
            .lock()
            .expect("voice activation session lock poisoned")
            .take();
        let previous = self
            .voice_activation_handle
            .lock()
            .expect("voice activation handle lock poisoned")
            .take();
        let had_previous_handle = previous.is_some();
        if let Some(previous) = previous {
            let _ = previous
                .stop(crate::voice_activation::VoiceActivationStopReason::Disabled)
                .await;
        }
        if !preferences.voice_activation_enabled
            || self.backend_shutdown_requested.load(Ordering::Acquire)
            || !self.snapshot().running
        {
            // Do not add a synthetic event to the first startup transition when
            // activation was never enabled. Existing subscribers expect
            // BackendStarted to be the first startup event; later disable/error
            // transitions still publish Disabled below when a visible state exists.
            let should_publish_disabled = had_previous_handle
                || self
                    .events
                    .latest_voice_activation_state()
                    .map(|state| {
                        state.phase != crate::voice_activation::VoiceActivationPhase::Disabled
                    })
                    .unwrap_or(false);
            if should_publish_disabled {
                self.events.publish(
                    None,
                    BackendEventKind::VoiceActivationStateChanged(
                        crate::voice_activation::VoiceActivationStateSnapshot {
                            phase: crate::voice_activation::VoiceActivationPhase::Disabled,
                            activation_generation: generation,
                            session_id: None,
                            message: None,
                        },
                    ),
                );
            }
            return Ok(());
        }
        let Some(runtime) = self.deps.voice_activation_runtime.as_ref() else {
            self.events.publish(
                None,
                BackendEventKind::VoiceActivationStateChanged(
                    crate::voice_activation::VoiceActivationStateSnapshot {
                        phase: crate::voice_activation::VoiceActivationPhase::Unavailable,
                        activation_generation: generation,
                        session_id: None,
                        message: Some("voice activation host runtime is unavailable".into()),
                    },
                ),
            );
            return if preferences.voice_activation_enabled {
                Err(BackendError::new(
                    BackendErrorCode::Unsupported,
                    "voice activation host runtime is unavailable",
                ))
            } else {
                Ok(())
            };
        };

        let config = crate::voice_activation::VoiceActivationConfig {
            enabled: preferences.voice_activation_enabled,
            wake_enabled: preferences.voice_activation_wake_enabled,
            finish_enabled: preferences.voice_activation_finish_enabled,
            wake_phrase: preferences.voice_activation_wake_phrase,
            finish_phrase: preferences.voice_activation_finish_phrase,
            timeout_enabled: preferences.voice_activation_timeout_enabled,
            timeout_seconds: preferences.voice_activation_timeout_seconds,
            microphone_device_name: (!preferences.microphone_device_name.trim().is_empty())
                .then_some(preferences.microphone_device_name),
            activation_generation: generation,
        }
        .normalized()
        .map_err(|error| BackendError::new(BackendErrorCode::InvalidArgument, error.to_string()))?;
        self.events.publish(
            None,
            BackendEventKind::VoiceActivationStateChanged(
                crate::voice_activation::VoiceActivationStateSnapshot {
                    phase: crate::voice_activation::VoiceActivationPhase::Starting,
                    activation_generation: generation,
                    session_id: None,
                    message: None,
                },
            ),
        );
        let sink: Arc<dyn crate::ports::VoiceActivationSink> = Arc::new(CoreVoiceActivationSink {
            events: Arc::clone(&self.events),
        });
        match runtime.configure(config, sink).await {
            Ok(handle) => {
                let stale_handle = {
                    let mut slot = self
                        .voice_activation_handle
                        .lock()
                        .expect("voice activation handle lock poisoned");
                    if self.voice_activation_generation.load(Ordering::Acquire) != generation {
                        Some(handle)
                    } else {
                        *slot = Some(handle.into());
                        None
                    }
                };
                if let Some(handle) = stale_handle {
                    let _ = handle
                        .stop(crate::voice_activation::VoiceActivationStopReason::Cancelled)
                        .await;
                    return Err(BackendError::new(
                        BackendErrorCode::Cancelled,
                        "voice activation configuration became stale",
                    ));
                }
                self.events.publish(
                    None,
                    BackendEventKind::VoiceActivationStateChanged(
                        crate::voice_activation::VoiceActivationStateSnapshot {
                            phase: crate::voice_activation::VoiceActivationPhase::ListeningForWake,
                            activation_generation: generation,
                            session_id: None,
                            message: None,
                        },
                    ),
                );
                Ok(())
            }
            Err(error) => {
                let error = map_voice_activation_error(error);
                self.events.publish(
                    None,
                    BackendEventKind::VoiceActivationStateChanged(
                        crate::voice_activation::VoiceActivationStateSnapshot {
                            phase: voice_activation_failure_phase(error.code),
                            activation_generation: generation,
                            session_id: None,
                            message: Some(error.message.clone()),
                        },
                    ),
                );
                Err(error)
            }
        }
    }

    pub async fn stop_voice_activation(
        &self,
        reason: crate::voice_activation::VoiceActivationStopReason,
    ) -> Result<(), BackendError> {
        let _configure_gate = self.voice_activation_configure_gate.lock().await;
        let handle = self
            .voice_activation_handle
            .lock()
            .expect("voice activation handle lock poisoned")
            .take();
        self.voice_activation_session
            .lock()
            .expect("voice activation session lock poisoned")
            .take();
        let next_generation = self
            .voice_activation_generation
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        self.voice_activation_handoff_generation
            .store(0, Ordering::Release);
        let should_publish_disabled = handle.is_some()
            || self
                .events
                .latest_voice_activation_state()
                .map(|state| state.phase != crate::voice_activation::VoiceActivationPhase::Disabled)
                .unwrap_or(false);
        if let Some(handle) = handle {
            handle
                .stop(reason)
                .await
                .map_err(map_voice_activation_error)?;
        }
        if should_publish_disabled {
            self.events.publish(
                None,
                BackendEventKind::VoiceActivationStateChanged(
                    crate::voice_activation::VoiceActivationStateSnapshot {
                        phase: crate::voice_activation::VoiceActivationPhase::Disabled,
                        activation_generation: next_generation,
                        session_id: None,
                        message: None,
                    },
                ),
            );
        }
        Ok(())
    }

    pub async fn stop_voice_activation_if_current(
        &self,
        generation: u64,
        reason: crate::voice_activation::VoiceActivationStopReason,
    ) -> Result<bool, BackendError> {
        let _configure_gate = self.voice_activation_configure_gate.lock().await;
        if self.voice_activation_generation.load(Ordering::Acquire) != generation {
            return Ok(false);
        }
        let handle = self
            .voice_activation_handle
            .lock()
            .expect("voice activation handle lock poisoned")
            .take();
        self.voice_activation_session
            .lock()
            .expect("voice activation session lock poisoned")
            .take();
        let next_generation = self
            .voice_activation_generation
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        self.voice_activation_handoff_generation
            .store(0, Ordering::Release);
        let should_publish_disabled = handle.is_some()
            || self
                .events
                .latest_voice_activation_state()
                .map(|state| state.phase != crate::voice_activation::VoiceActivationPhase::Disabled)
                .unwrap_or(false);
        if let Some(handle) = handle {
            handle
                .stop(reason)
                .await
                .map_err(map_voice_activation_error)?;
        }
        if should_publish_disabled {
            self.events.publish(
                None,
                BackendEventKind::VoiceActivationStateChanged(
                    crate::voice_activation::VoiceActivationStateSnapshot {
                        phase: crate::voice_activation::VoiceActivationPhase::Disabled,
                        activation_generation: next_generation,
                        session_id: None,
                        message: None,
                    },
                ),
            );
        }
        Ok(true)
    }

    pub fn voice_activation_generation_is_current(&self, generation: u64) -> bool {
        self.voice_activation_generation.load(Ordering::Acquire) == generation
    }

    /// Called by the host runtime after it recognizes a semantic command. The
    /// host callback is synchronous, so the actual handoff/finalization is
    /// owned by Core's task spawner and survives a dropped IPC request.
    pub fn handle_voice_activation_signal(
        self: &Arc<Self>,
        signal: crate::voice_activation::VoiceActivationSignal,
    ) {
        use crate::voice_activation::VoiceActivationSignal;
        let generation = self.voice_activation_generation.load(Ordering::Acquire);
        let signal_generation = match signal {
            VoiceActivationSignal::WakeDetected {
                activation_generation,
            }
            | VoiceActivationSignal::FinishDetected {
                activation_generation,
                ..
            }
            | VoiceActivationSignal::RuntimeStateChanged {
                activation_generation,
                ..
            } => activation_generation,
        };
        if signal_generation != generation {
            return;
        }
        match signal {
            VoiceActivationSignal::WakeDetected { .. } => {
                if self.snapshot().dictation.session_id.is_some()
                    || self
                        .voice_activation_session
                        .lock()
                        .expect("voice activation session lock poisoned")
                        .is_some()
                {
                    return;
                }
                let handle = self
                    .voice_activation_handle
                    .lock()
                    .expect("voice activation handle lock poisoned")
                    .clone();
                let Some(handle) = handle else {
                    return;
                };
                if self
                    .voice_activation_handoff_generation
                    .compare_exchange(0, signal_generation, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    return;
                }
                let backend = Arc::clone(self);
                self.deps.task_spawner.spawn(Box::pin(async move {
                    let _handoff_guard = VoiceActivationHandoffGuard {
                        backend: Arc::clone(&backend),
                        generation: signal_generation,
                    };
                    if backend
                        .voice_activation_generation
                        .load(Ordering::Acquire)
                        != signal_generation
                    {
                        return;
                    }
                    let handoff = match handle
                        .handoff_to_dictation(
                            crate::ports::VoiceDictationHandoffRequest {
                                activation_generation: signal_generation,
                            },
                        )
                        .await
                    {
                        Ok(handoff) => handoff,
                        Err(error) => {
                            log::warn!("voice activation handoff failed: {error}");
                            match backend
                                .stop_voice_activation_if_current(
                                    signal_generation,
                                    crate::voice_activation::VoiceActivationStopReason::RuntimeFailure,
                                )
                                .await
                            {
                                Ok(true) if backend.get_preferences().voice_activation_enabled => {
                                    let _ = backend.configure_voice_activation().await;
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    log::warn!("voice activation recovery stop failed: {error}");
                                }
                            }
                            return;
                        }
                    };
                    if backend
                        .voice_activation_generation
                        .load(Ordering::Acquire)
                        != signal_generation
                    {
                        let _ = handoff.capture.discard().await;
                        return;
                    }
                    match backend
                        .start_voice_dictation_with_capture(handoff.capture, signal_generation)
                        .await
                    {
                        Ok(session_id) => {
                            if backend
                                .voice_activation_generation
                                .load(Ordering::Acquire)
                                != signal_generation
                            {
                                let _ = backend.cancel_dictation(Some(session_id)).await;
                                return;
                            }
                            let committed = {
                                let _configure_gate =
                                    backend.voice_activation_configure_gate.lock().await;
                                let session_is_current = backend
                                    .state
                                    .read()
                                    .expect("backend state lock poisoned")
                                    .dictation
                                    .session_id
                                    == Some(session_id);
                                if backend.voice_activation_generation.load(Ordering::Acquire)
                                    != signal_generation
                                    || !session_is_current
                                {
                                    false
                                } else {
                                    handle.bind_dictation_session(session_id);
                                    true
                                }
                            };
                            if !committed {
                                let _ = backend.cancel_dictation(Some(session_id)).await;
                                return;
                            }
                            backend.events.publish(
                                None,
                                BackendEventKind::VoiceActivationStateChanged(
                                    crate::voice_activation::VoiceActivationStateSnapshot {
                                        phase: crate::voice_activation::VoiceActivationPhase::ListeningForFinish,
                                        activation_generation: signal_generation,
                                        session_id: Some(session_id),
                                        message: None,
                                    },
                                ),
                            );
                        }
                        Err(error) => {
                            log::warn!("voice dictation start failed: {error}");
                            match backend
                                .stop_voice_activation_if_current(
                                    signal_generation,
                                    crate::voice_activation::VoiceActivationStopReason::RuntimeFailure,
                                )
                                .await
                            {
                                Ok(true) if backend.get_preferences().voice_activation_enabled => {
                                    let _ = backend.configure_voice_activation().await;
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    log::warn!("voice activation recovery stop failed: {error}");
                                }
                            }
                        }
                    }
                }));
            }
            VoiceActivationSignal::FinishDetected {
                session_id,
                activation_generation,
            } => {
                let backend = Arc::clone(self);
                self.deps.task_spawner.spawn(Box::pin(async move {
                    backend
                        .finish_voice_activation(
                            activation_generation,
                            session_id,
                            crate::voice_activation::VoiceActivationStopReason::FinishPhrase,
                        )
                        .await;
                }));
            }
            VoiceActivationSignal::RuntimeStateChanged {
                activation_generation,
                phase: crate::voice_activation::VoiceActivationPhase::Failed,
            } => {
                let backend = Arc::clone(self);
                self.deps.task_spawner.spawn(Box::pin(async move {
                    match backend
                        .stop_voice_activation_if_current(
                            activation_generation,
                            crate::voice_activation::VoiceActivationStopReason::RuntimeFailure,
                        )
                        .await
                    {
                        Ok(true) if backend.get_preferences().voice_activation_enabled => {
                            let _ = backend.configure_voice_activation().await;
                        }
                        Ok(_) => {}
                        Err(error) => {
                            log::warn!("voice activation recovery stop failed: {error}");
                        }
                    }
                }));
            }
            VoiceActivationSignal::RuntimeStateChanged { .. } => {}
        }
    }

    async fn start_voice_dictation_with_capture(
        &self,
        capture: Box<dyn PendingAudioCapture>,
        generation: u64,
    ) -> Result<SessionId, BackendError> {
        if self.voice_activation_generation.load(Ordering::Acquire) != generation {
            let _ = capture.discard().await;
            return Err(BackendError::new(
                BackendErrorCode::Cancelled,
                "voice activation generation is stale",
            ));
        }
        let preferences = self.get_preferences();
        let activation_config = match (crate::voice_activation::VoiceActivationConfig {
            wake_phrase: preferences.voice_activation_wake_phrase.clone(),
            finish_enabled: preferences.voice_activation_finish_enabled,
            finish_phrase: preferences.voice_activation_finish_phrase.clone(),
            timeout_enabled: preferences.voice_activation_timeout_enabled,
            timeout_seconds: preferences.voice_activation_timeout_seconds,
            ..crate::voice_activation::VoiceActivationConfig::default()
        })
        .normalized()
        {
            Ok(config) => config,
            Err(error) => {
                let _ = capture.discard().await;
                return Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    error.to_string(),
                ));
            }
        };
        self.pending_audio_captures
            .lock()
            .expect("pending audio capture lock poisoned")
            .insert(PendingAudioCaptureKey::VoiceActivation(generation), capture);
        let mut reservation = match self.reserve_dictation_session(
            true,
            DictationOutputTarget::ForegroundApp,
            Some(PendingAudioCaptureKey::VoiceActivation(generation)),
        ) {
            Ok(reservation) => reservation,
            Err(error) => {
                self.discard_pending_audio_capture(PendingAudioCaptureKey::VoiceActivation(
                    generation,
                ))
                .await?;
                return Err(error);
            }
        };
        let session_id = reservation.session_id;
        {
            let _configure_gate = self.voice_activation_configure_gate.lock().await;
            if self.voice_activation_generation.load(Ordering::Acquire) != generation {
                if let Some(capture) = reservation.pending_capture.take() {
                    if let Err(error) = capture.discard().await {
                        log::warn!("discard stale voice capture failed: {error}");
                    }
                }
                self.reset_dictation_session(session_id);
                return Err(BackendError::new(
                    BackendErrorCode::Cancelled,
                    "voice activation generation became stale while starting dictation",
                ));
            }
            *self
                .voice_activation_session
                .lock()
                .expect("voice activation session lock poisoned") =
                Some(crate::voice_activation::VoiceActivationSession {
                    generation: crate::voice_activation::VoiceActivationGeneration(generation),
                    session_id,
                    timeout: activation_config.timeout(),
                    commands: crate::voice_activation::VoiceActivationTextPolicy {
                        wake_phrase: activation_config.wake_phrase.clone(),
                        finish_phrase: activation_config
                            .finish_enabled
                            .then(|| activation_config.finish_phrase.clone()),
                    },
                });
        }
        match self
            .start_reserved_dictation(reservation, DictationStartOptions::default())
            .await
        {
            Ok(session_id) => Ok(session_id),
            Err(error) => {
                let mut session = self
                    .voice_activation_session
                    .lock()
                    .expect("voice activation session lock poisoned");
                if session.as_ref().is_some_and(|session| {
                    session.generation.0 == generation && session.session_id == session_id
                }) {
                    session.take();
                }
                Err(error)
            }
        }
    }

    async fn cleanup_voice_activation_after_dictation(&self, session_id: SessionId) {
        let is_voice_session = self
            .voice_activation_session
            .lock()
            .expect("voice activation session lock poisoned")
            .as_ref()
            .is_some_and(|session| session.session_id == session_id);
        if !is_voice_session {
            return;
        }
        let enabled = self.get_preferences().voice_activation_enabled;
        let _ = self
            .stop_voice_activation(crate::voice_activation::VoiceActivationStopReason::Cancelled)
            .await;
        if enabled {
            let _ = self.configure_voice_activation().await;
        }
    }

    async fn finish_voice_activation(
        &self,
        generation: u64,
        session_id: SessionId,
        reason: crate::voice_activation::VoiceActivationStopReason,
    ) {
        let accepted = self
            .voice_activation_session
            .lock()
            .expect("voice activation session lock poisoned")
            .as_ref()
            .is_some_and(|session| {
                session.accepts(
                    crate::voice_activation::VoiceActivationGeneration(generation),
                    session_id,
                )
            });
        if !accepted {
            return;
        }
        if self.stop_dictation_session(session_id).await.is_err() {
            return;
        }
        let still_voice_session = self
            .voice_activation_session
            .lock()
            .expect("voice activation session lock poisoned")
            .as_ref()
            .is_some_and(|session| session.session_id == session_id);
        if still_voice_session {
            let _ = self.stop_voice_activation(reason).await;
            if self.get_preferences().voice_activation_enabled {
                let _ = self.configure_voice_activation().await;
            }
        }
    }

    pub fn repositories(&self) -> BackendRepositories {
        BackendRepositories {
            preferences: Arc::clone(&self.preferences),
            history: Arc::clone(&self.history),
            activity: Arc::clone(&self.activity),
            vocabulary: Arc::clone(&self.vocabulary),
            correction_rules: Arc::clone(&self.correction_rules),
            style_packs: Arc::clone(&self.style_packs),
        }
    }

    pub fn config(&self) -> &BackendConfig {
        &self.config
    }

    /// Return the versioned domain interfaces used by non-Tauri hosts.
    ///
    /// Each service is an independently replaceable port.  A missing adapter
    /// returns `BackendErrorCode::Unsupported`; callers never need to inspect
    /// the concrete implementation.
    pub fn services(&self) -> &crate::domains::BackendServices {
        &self.deps.services
    }

    fn cloud_sync_service(&self) -> Result<&crate::cloud_sync::CloudSyncService, BackendError> {
        self.cloud_sync.as_ref().ok_or_else(|| {
            BackendError::new(BackendErrorCode::Unsupported, "官方云同步服务尚未配置。")
        })
    }

    /// Read cloud metadata without returning private snapshot contents or GitHub credentials to a UI.
    pub async fn cloud_sync_status(&self) -> Result<crate::CloudSyncStatus, BackendError> {
        self.cloud_sync_service()?.status().await
    }

    pub async fn cloud_sync_upload(
        &self,
        base_revision: u64,
        ui_preferences: crate::CloudSyncUiPreferences,
    ) -> Result<crate::CloudSyncStatus, BackendError> {
        self.cloud_sync_service()?
            .upload(base_revision, ui_preferences)
            .await
    }

    /// The caller must obtain the user's confirmation before replacing local portable data.
    pub async fn cloud_sync_restore(&self) -> Result<crate::CloudSyncRestoreResult, BackendError> {
        let restored = self.cloud_sync_service()?.restore().await?;
        self.publish_preferences_changed();
        self.publish_vocabulary_changed();
        self.publish_style_packs_changed();
        Ok(restored)
    }

    pub async fn cloud_sync_delete(
        &self,
        base_revision: u64,
    ) -> Result<crate::CloudSyncStatus, BackendError> {
        self.cloud_sync_service()?.delete(base_revision).await
    }

    /// Reserve one Less Computer voice-capture session before a host starts
    /// its recorder/native ASR resources.
    ///
    /// Core owns the session lease and cancellation identity; the host owns
    /// only the platform capture handles.  The same `session_id` must later be
    /// passed to [`Self::submit_less_computer_with_session`], or released with
    /// [`Self::abort_less_computer_capture`].
    pub fn begin_less_computer_capture(&self, session_id: SessionId) -> Result<(), BackendError> {
        let _runtime = self.runtime_start_work.acquire()?;
        if !self.get_preferences().less_computer_available() {
            return Err(BackendError::new(
                BackendErrorCode::PermissionDenied,
                "Less Computer is disabled",
            )
            .retryable(false));
        }
        let dictation_phase = self.snapshot().dictation.phase;
        if dictation_phase != DictationPhase::Idle {
            return Err(BackendError::new(
                BackendErrorCode::Busy,
                "dictation is already active",
            ));
        }
        self.deps.services.less_computer.begin_capture(session_id)
    }

    /// Require this device's explicit opt-in for unfinished features.
    pub fn ensure_testing_features_enabled(&self) -> Result<(), BackendError> {
        crate::settings::ensure_testing_features_enabled(&self.get_preferences())
    }

    /// Return the current Less Computer capture/run session, if any.
    pub fn less_computer_active_session(&self) -> Option<SessionId> {
        self.deps.services.less_computer.active_session()
    }

    /// A host capture is invalid after cancellation, release, replacement or
    /// promotion to an Agent run; only its matching live capture may continue.
    pub fn less_computer_capture_cancelled(&self, session_id: SessionId) -> bool {
        self.deps
            .services
            .less_computer
            .capture_cancelled(session_id)
    }

    /// Release a capture lease that did not reach Agent submission.
    pub fn abort_less_computer_capture(&self, session_id: SessionId) -> Result<(), BackendError> {
        self.deps.services.less_computer.abort_capture(session_id)
    }

    /// Start a Core-owned voice session. The host only needs to feed PCM and
    /// call `finish`/`cancel`; all provider and Agent policy is snapshotted here.
    pub async fn start_less_computer_voice(
        &self,
        session_id: SessionId,
        recording_control: Arc<dyn crate::ports::RecordingControlSink>,
    ) -> Result<LessComputerVoiceSession, BackendError> {
        self.start_less_computer_voice_with(
            session_id,
            recording_control,
            LessComputerVoiceOptions::default(),
        )
        .await
    }

    /// Same as [`Self::start_less_computer_voice`], with an explicit delivery
    /// mode and start-error surface (panel requests report errors inline).
    pub async fn start_less_computer_voice_with(
        &self,
        session_id: SessionId,
        recording_control: Arc<dyn crate::ports::RecordingControlSink>,
        options: LessComputerVoiceOptions,
    ) -> Result<LessComputerVoiceSession, BackendError> {
        let _runtime = self.runtime_start_work.acquire()?;
        let preferences = self.get_preferences();
        if !preferences.less_computer_available() {
            return Err(BackendError::new(
                BackendErrorCode::PermissionDenied,
                "Less Computer is disabled",
            )
            .retryable(false));
        }
        if self.snapshot().dictation.phase != DictationPhase::Idle {
            return Err(BackendError::new(
                BackendErrorCode::Busy,
                "dictation is already active",
            ));
        }
        self.deps.services.less_computer.begin_capture(session_id)?;
        let resources = self.voice_sessions.hold_resources(session_id)?;
        let feedback = Arc::new(LessVoiceFeedback::new(
            self.event_publisher(),
            session_id,
            options.mode,
            crate::events::LessComputerVoicePhase::Starting,
        ));
        feedback.phase(crate::events::LessComputerVoicePhase::Starting);
        let feedback_guard = LessVoiceFeedbackGuard(Arc::clone(&feedback));
        let result = async {
            // Reserve before the first await so Esc can revoke even a cold start.
            let ensure_capture = || {
                if self.less_computer_capture_cancelled(session_id) {
                    let _ = self.deps.services.less_computer.abort_capture(session_id);
                    return Err(BackendError::new(
                        BackendErrorCode::Cancelled,
                        "Less Computer voice session was cancelled while starting",
                    ));
                }
                Ok(())
            };
            let qa = self.deps.services.qa.snapshot().await;
            ensure_capture()?;
            if qa.is_ok_and(|snapshot| {
                matches!(
                    snapshot.phase,
                    crate::domains::QaPhase::Recording
                        | crate::domains::QaPhase::Thinking
                        | crate::domains::QaPhase::AwaitingApproval
                )
            }) {
                let _ = self.deps.services.less_computer.abort_capture(session_id);
                return Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "QA voice session is already active",
                ));
            }
            let selection_voice = self.deps.services.selection_voice.snapshot().await;
            ensure_capture()?;
            if selection_voice.is_ok_and(|snapshot| {
                matches!(
                    snapshot.phase,
                    crate::domains::SelectionVoicePhase::Recording
                        | crate::domains::SelectionVoicePhase::Processing
                        | crate::domains::SelectionVoicePhase::AwaitingIntent
                        | crate::domains::SelectionVoicePhase::Applying
                )
            }) {
                let _ = self.deps.services.less_computer.abort_capture(session_id);
                return Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "selection voice session is already active",
                ));
            }
            if let Err(error) = self.deps.host_actions.request(HostAction::ShowLessComputer) {
                let _ = self.deps.services.less_computer.abort_capture(session_id);
                return Err(error);
            }
            let context = match self
                .capture_dictation_context(
                    &DictationStartOptions::default(),
                    DictationContextPurpose::AuxiliaryVoice,
                )
                .await
            {
                Ok(context) => Arc::new(context),
                Err(error) => {
                    let _ = self.deps.services.less_computer.abort_capture(session_id);
                    return Err(error);
                }
            };
            ensure_capture()?;
            let partials = Arc::new(VoiceTranscriptSink {
                publisher: self.event_publisher(),
                session_id,
                transcript: Mutex::new(crate::types::TranscriptAccumulator::default()),
                feedback: Some(Arc::clone(&feedback)),
            });
            let started_at = std::time::Instant::now();
            let recording_progress = Arc::new(LessComputerRecordingProgress {
                session_id,
                less_computer: Arc::clone(&self.deps.services.less_computer),
                control: recording_control,
                task_spawner: Arc::clone(&self.deps.task_spawner),
                started_at,
                silence: Mutex::new(context.recording.silence_after_ms.map(|silence_ms| {
                    crate::silence_auto_stop::SilenceAutoStop::new(
                        std::time::Duration::from_millis(silence_ms),
                        started_at,
                    )
                })),
                feedback: Arc::clone(&feedback),
            });
            let omni_finish = AuxiliaryOmniFinish {
                credentials: Arc::clone(&self.deps.credential_store),
                context: Arc::clone(&context),
                system_prompt: crate::prompts::auxiliary_voice_omni_instruction_prompt(),
            };
            let (transcription, recording, pcm, omni) = if context.pipeline_mode
                == crate::shared_types::PipelineMode::Multimodal
            {
                let audio_capture = own_voice_start(
                    &self.deps.task_spawner,
                    Arc::clone(&resources),
                    self.deps.dictation_engine.start_audio_capture(
                        session_id,
                        Arc::clone(&context),
                        Arc::clone(&recording_progress)
                            as Arc<dyn crate::ports::RecordingProgressSink>,
                        resources.cancel.clone(),
                    ),
                    |capture| {
                        Box::pin(async move { stop_and_discard_recording(capture.recording).await })
                    },
                )
                .await;
                match audio_capture {
                    Ok(capture) => (
                        None,
                        Some(capture.recording),
                        Some(capture.pcm),
                        Some(omni_finish),
                    ),
                    Err(error) if error.code == BackendErrorCode::Unsupported => {
                        // Host/external PCM feed path (same seam as ASR Unsupported).
                        ensure_capture()?;
                        (
                            None,
                            None,
                            Some(Arc::new(CapturedPcm::default())),
                            Some(omni_finish),
                        )
                    }
                    Err(error) => {
                        let _ = self.deps.services.less_computer.abort_capture(session_id);
                        return Err(error);
                    }
                }
            } else {
                let voice_capture = own_voice_start(
                    &self.deps.task_spawner,
                    Arc::clone(&resources),
                    self.deps.dictation_engine.start_voice_capture(
                        session_id,
                        Arc::clone(&context),
                        Arc::clone(&partials) as Arc<dyn TextStreamSink>,
                        Arc::clone(&recording_progress)
                            as Arc<dyn crate::ports::RecordingProgressSink>,
                        resources.cancel.clone(),
                    ),
                    discard_voice_capture,
                )
                .await;
                match voice_capture {
                    Ok(capture) => (
                        Some(capture.transcription),
                        Some(capture.recording),
                        None,
                        None,
                    ),
                    Err(error) if error.code == BackendErrorCode::Unsupported => {
                        ensure_capture()?;
                        match own_voice_start(
                            &self.deps.task_spawner,
                            Arc::clone(&resources),
                            Arc::clone(&self.deps.dictation_engine)
                                .start_transcription_with_progress(
                                    Arc::clone(&self.deps.task_spawner),
                                    session_id,
                                    Arc::clone(&context),
                                    Arc::clone(&partials) as Arc<dyn TextStreamSink>,
                                    Arc::clone(&recording_progress)
                                        as Arc<dyn crate::ports::RecordingProgressSink>,
                                ),
                            |transcription| transcription.cancel(),
                        )
                        .await
                        {
                            Ok(session) => (Some(session), None, None, None),
                            Err(error) => {
                                let _ = self.deps.services.less_computer.abort_capture(session_id);
                                return Err(error);
                            }
                        }
                    }
                    Err(error) => {
                        let _ = self.deps.services.less_computer.abort_capture(session_id);
                        return Err(error);
                    }
                }
            };
            let request = if self.less_computer_capture_cancelled(session_id) {
                Err(BackendError::new(
                    BackendErrorCode::Cancelled,
                    "Less Computer voice session was cancelled while starting",
                ))
            } else {
                self.build_less_computer_request(session_id, String::new(), &preferences)
            };
            let request = match request {
                Ok(request) => request,
                Err(error) => {
                    let less_computer = Arc::clone(&self.deps.services.less_computer);
                    let transcription = transcription.clone();
                    let _ = own_voice_effect(
                        &self.deps.task_spawner,
                        Box::pin(async move {
                            let _resources = resources;
                            if let Some(recording) = recording {
                                let _ = recording.stop().await;
                            }
                            if let Some(transcription) = transcription {
                                let _ = transcription.cancel().await;
                            }
                            less_computer.abort_capture(session_id)
                        }),
                    )
                    .await;
                    return Err(error);
                }
            };
            let control = Arc::new(VoiceCaptureControl {
                transcription,
                pcm,
                omni,
                recording: Mutex::new(recording),
                closed: std::sync::atomic::AtomicBool::new(false),
                resources: Mutex::new(Some(resources)),
                task_spawner: Arc::clone(&self.deps.task_spawner),
                feedback: Mutex::new(Some(feedback_guard)),
            });
            self.less_computer_voice_controls
                .lock()
                .expect("voice control lock poisoned")
                .insert(session_id, Arc::clone(&control));
            if let Err(error) = ensure_capture() {
                let _guard = VoiceControlGuard {
                    session_id,
                    control: Arc::clone(&control),
                    controls: Arc::clone(&self.less_computer_voice_controls),
                };
                let _ = control.cancel_resources().await;
                return Err(error);
            }
            Ok(LessComputerVoiceSession {
                session_id,
                control,
                controls: Arc::clone(&self.less_computer_voice_controls),
                less_computer: Arc::clone(&self.deps.services.less_computer),
                request,
                partials,
                archive_successful_recording: context.recording.archive_successful_recording,
                mode: options.mode,
                feedback: Arc::clone(&feedback),
            })
        }
        .await;
        if let Err(error) = &result {
            if options.publish_start_error && error.code != BackendErrorCode::Cancelled {
                self.event_publisher().publish(
                    Some(session_id),
                    BackendEventKind::LessComputerEvent(crate::events::LessComputerEvent {
                        seq: None,
                        kind: crate::events::LessComputerEventKind::Error {
                            message: error.message.clone(),
                        },
                    }),
                );
            }
        }
        result
    }

    pub async fn start_selection_voice_capture(
        &self,
        session_id: SessionId,
        control: Arc<dyn crate::ports::RecordingControlSink>,
    ) -> Result<VoiceTranscriptionSession, BackendError> {
        let resources = self.voice_sessions.hold_resources(session_id)?;
        self.deps
            .services
            .selection_voice
            .bind_recording_control(session_id, Arc::clone(&control))?;
        if self.snapshot().dictation.phase != DictationPhase::Idle
            || self.less_computer_active_session().is_some()
        {
            return Err(BackendError::new(
                BackendErrorCode::Busy,
                "another voice session is already active",
            ));
        }
        let snapshot = self.deps.services.selection_voice.snapshot().await?;
        if snapshot.session_id != Some(session_id)
            || snapshot.phase != crate::domains::SelectionVoicePhase::Recording
        {
            return Err(BackendError::new(
                BackendErrorCode::InvalidState,
                "selection voice session is not recording",
            ));
        }
        let mut context = self
            .capture_dictation_context(
                &DictationStartOptions::default(),
                DictationContextPurpose::AuxiliaryVoice,
            )
            .await?;
        context.recording.archive_enabled = false;
        let context = Arc::new(context);
        let started_at = std::time::Instant::now();
        let silence = context.recording.silence_after_ms.map(|silence_ms| {
            crate::silence_auto_stop::SilenceAutoStop::new(
                std::time::Duration::from_millis(silence_ms),
                started_at,
            )
        });
        let partials = Arc::new(VoiceTranscriptSink {
            publisher: self.event_publisher(),
            session_id,
            transcript: Mutex::new(crate::types::TranscriptAccumulator::default()),
            feedback: None,
        });
        let recording_progress = Arc::new(SelectionVoiceRecordingProgress {
            events: self.event_publisher(),
            session_id,
            selection_voice: Arc::clone(&self.deps.services.selection_voice),
            control,
            task_spawner: Arc::clone(&self.deps.task_spawner),
            started_at,
            silence: Mutex::new(silence),
        });
        if context.pipeline_mode == crate::shared_types::PipelineMode::Multimodal {
            let capture = own_voice_start(
                &self.deps.task_spawner,
                Arc::clone(&resources),
                self.deps.dictation_engine.start_audio_capture(
                    session_id,
                    Arc::clone(&context),
                    Arc::clone(&recording_progress) as Arc<dyn crate::ports::RecordingProgressSink>,
                    resources.cancel.clone(),
                ),
                |capture| {
                    Box::pin(async move { stop_and_discard_recording(capture.recording).await })
                },
            )
            .await?;
            Ok(VoiceTranscriptionSession {
                session_id,
                transcription: None,
                pcm: Some(capture.pcm),
                omni: Some(AuxiliaryOmniFinish {
                    credentials: Arc::clone(&self.deps.credential_store),
                    context,
                    system_prompt: crate::prompts::auxiliary_voice_omni_instruction_prompt(),
                }),
                recording: Mutex::new(Some(capture.recording)),
                partials,
                lifecycle: Arc::new(VoiceCaptureLifecycle::with_resources(resources)),
                task_spawner: Arc::clone(&self.deps.task_spawner),
            })
        } else {
            let capture = own_voice_start(
                &self.deps.task_spawner,
                Arc::clone(&resources),
                self.deps.dictation_engine.start_voice_capture(
                    session_id,
                    Arc::clone(&context),
                    Arc::clone(&partials) as Arc<dyn TextStreamSink>,
                    Arc::clone(&recording_progress) as Arc<dyn crate::ports::RecordingProgressSink>,
                    resources.cancel.clone(),
                ),
                discard_voice_capture,
            )
            .await?;
            Ok(VoiceTranscriptionSession {
                session_id,
                transcription: Some(capture.transcription),
                pcm: None,
                omni: None,
                recording: Mutex::new(Some(capture.recording)),
                partials,
                lifecycle: Arc::new(VoiceCaptureLifecycle::with_resources(resources)),
                task_spawner: Arc::clone(&self.deps.task_spawner),
            })
        }
    }

    #[doc(hidden)]
    pub async fn start_qa_voice_capture(
        &self,
        session_id: SessionId,
        options: DictationStartOptions,
        progress: Arc<dyn crate::ports::RecordingProgressSink>,
    ) -> Result<QaVoiceCaptureSession, BackendError> {
        let resources = self.voice_sessions.hold_resources(session_id)?;
        let mut context = self
            .capture_dictation_context(&options, DictationContextPurpose::QaVoice)
            .await?;
        // QA audio is private and memory-only in both ASR and Omni modes,
        // independent of the main dictation debug-recording preference.
        context.recording.archive_enabled = false;
        let context = Arc::new(context);
        let started_at = std::time::Instant::now();
        let recording_progress = Arc::new(QaRecordingProgress {
            session_id,
            qa: Arc::clone(&self.deps.services.qa),
            progress,
            task_spawner: Arc::clone(&self.deps.task_spawner),
            started_at,
            silence: Mutex::new(context.recording.silence_after_ms.map(|silence_ms| {
                crate::silence_auto_stop::SilenceAutoStop::new(
                    std::time::Duration::from_millis(silence_ms),
                    started_at,
                )
            })),
            terminal: Mutex::new(QaRecordingTerminalState::default()),
        });
        let progress =
            Arc::clone(&recording_progress) as Arc<dyn crate::ports::RecordingProgressSink>;
        if context.pipeline_mode == crate::shared_types::PipelineMode::Multimodal {
            let capture = own_voice_start(
                &self.deps.task_spawner,
                Arc::clone(&resources),
                self.deps.dictation_engine.start_audio_capture(
                    session_id,
                    Arc::clone(&context),
                    progress,
                    resources.cancel.clone(),
                ),
                |capture| {
                    Box::pin(async move { stop_and_discard_recording(capture.recording).await })
                },
            )
            .await?;
            Ok(QaVoiceCaptureSession {
                context,
                recording: Mutex::new(Some(capture.recording)),
                transcription: None,
                pcm: Some(capture.pcm),
                recording_progress,
                lifecycle: Arc::new(VoiceCaptureLifecycle::with_resources(resources)),
                task_spawner: Arc::clone(&self.deps.task_spawner),
            })
        } else {
            let capture = own_voice_start(
                &self.deps.task_spawner,
                Arc::clone(&resources),
                self.deps.dictation_engine.start_voice_capture(
                    session_id,
                    Arc::clone(&context),
                    Arc::new(DiscardTextStream),
                    progress,
                    resources.cancel.clone(),
                ),
                discard_voice_capture,
            )
            .await?;
            Ok(QaVoiceCaptureSession {
                context,
                recording: Mutex::new(Some(capture.recording)),
                transcription: Some(capture.transcription),
                pcm: None,
                recording_progress,
                lifecycle: Arc::new(VoiceCaptureLifecycle::with_resources(resources)),
                task_spawner: Arc::clone(&self.deps.task_spawner),
            })
        }
    }

    /// Interpret Less Computer hotkey edges with the same Hold/Toggle/Auto
    /// preference used by the other voice entry points.
    pub fn dispatch_less_computer_hotkey_edge(
        &self,
        edge: DictationHotkeyEdge,
    ) -> LessComputerHotkeyAction {
        use crate::shared_types::HotkeyMode;

        const AUTO_HOLD_THRESHOLD: std::time::Duration = std::time::Duration::from_millis(350);
        let mode = self.get_preferences().hotkey.mode;
        let active = self.less_computer_active_session().is_some();
        match edge {
            DictationHotkeyEdge::Combined { .. } => {
                let created_by_press = self
                    .less_computer_hotkey_press_at
                    .lock()
                    .expect("Less Computer hotkey timestamp lock poisoned")
                    .take()
                    .is_some();
                if active && created_by_press {
                    LessComputerHotkeyAction::Cancel
                } else {
                    LessComputerHotkeyAction::Noop
                }
            }
            DictationHotkeyEdge::Pressed { at, .. } if !active => {
                *self
                    .less_computer_hotkey_press_at
                    .lock()
                    .expect("Less Computer hotkey timestamp lock poisoned") = Some(at);
                LessComputerHotkeyAction::Start
            }
            DictationHotkeyEdge::Pressed { .. } => match mode {
                HotkeyMode::Toggle | HotkeyMode::DoubleClick | HotkeyMode::Auto => {
                    *self
                        .less_computer_hotkey_press_at
                        .lock()
                        .expect("Less Computer hotkey timestamp lock poisoned") = None;
                    LessComputerHotkeyAction::Finish
                }
                HotkeyMode::Hold => LessComputerHotkeyAction::Noop,
            },
            DictationHotkeyEdge::Released { at, .. } => {
                let pressed_at = self
                    .less_computer_hotkey_press_at
                    .lock()
                    .expect("Less Computer hotkey timestamp lock poisoned")
                    .take();
                match mode {
                    HotkeyMode::Hold if active => LessComputerHotkeyAction::Finish,
                    HotkeyMode::Auto
                        if active
                            && pressed_at.is_some_and(|pressed| {
                                at.saturating_duration_since(pressed) >= AUTO_HOLD_THRESHOLD
                            }) =>
                    {
                        LessComputerHotkeyAction::Finish
                    }
                    HotkeyMode::Toggle
                    | HotkeyMode::DoubleClick
                    | HotkeyMode::Auto
                    | HotkeyMode::Hold => LessComputerHotkeyAction::Noop,
                }
            }
        }
    }

    /// Run one Less Computer turn using the preferences snapshot owned by
    /// Core. Hosts pass only user text; provider, model, permission, workdir,
    /// continuation and guard policy are resolved here before reaching the
    /// native runtime Adapter.
    pub async fn submit_less_computer(
        &self,
        transcript: String,
    ) -> Result<LessComputerRunResult, BackendError> {
        self.submit_less_computer_with_session(SessionId::new(), transcript)
            .await
    }

    /// Run one Less Computer turn with a host-owned session identifier.
    ///
    /// Audio-capable hosts use this overload so a physical hotkey release or
    /// Esc can cancel the same Core run that owns the transcript.  The host
    /// still supplies no provider policy; all preferences and safety rules are
    /// resolved here exactly as in [`Self::submit_less_computer`].
    pub async fn submit_less_computer_with_session(
        &self,
        session_id: SessionId,
        transcript: String,
    ) -> Result<LessComputerRunResult, BackendError> {
        let _runtime = self.runtime_start_work.acquire()?;
        let preferences = self.get_preferences();
        if !preferences.less_computer_available() {
            return Err(BackendError::new(
                BackendErrorCode::PermissionDenied,
                "Less Computer is disabled",
            )
            .retryable(false));
        }
        self.deps
            .host_actions
            .request(HostAction::ShowLessComputer)?;
        let request = self.build_less_computer_request(session_id, transcript, &preferences)?;
        self.deps.services.less_computer.submit(request).await
    }

    fn build_less_computer_request(
        &self,
        session_id: SessionId,
        transcript: String,
        preferences: &UserPreferences,
    ) -> Result<LessComputerRunRequest, BackendError> {
        let provider = CodingAgentProvider::from_pref(&preferences.coding_agent_provider);
        Ok(LessComputerRunRequest {
            session_id,
            transcript,
            provider,
            executable: Some(normalize_coding_agent_executable(
                provider,
                preferences.coding_agent_exe.clone(),
            )?),
            model: resolve_coding_agent_model(provider, preferences.coding_agent_model.clone()),
            permission_mode: normalize_less_computer_permission_mode(
                provider,
                &preferences.coding_agent_permission_mode,
            ),
            workdir: normalize_coding_agent_workdir(
                preferences.coding_agent_workdir.clone(),
                self.config.home_dir.clone(),
            )?,
            continue_session: false,
            continuation_context: None,
            approved_patterns: Vec::new(),
        })
    }

    /// Cancel a Less Computer run through its instance-local Core state.
    pub async fn cancel_less_computer(
        &self,
        session_id: Option<SessionId>,
    ) -> Result<(), BackendError> {
        let Some(session_id) = session_id.or_else(|| self.less_computer_active_session()) else {
            return Ok(());
        };
        own_voice_effect(
            &self.deps.task_spawner,
            self.less_computer_cancellation(session_id),
        )
        .await
    }

    fn less_computer_cancellation(
        &self,
        session_id: SessionId,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let control = self
            .less_computer_voice_controls
            .lock()
            .expect("voice control lock poisoned")
            .get(&session_id)
            .cloned();
        let controls = Arc::clone(&self.less_computer_voice_controls);
        let less_computer = Arc::clone(&self.deps.services.less_computer);
        Box::pin(async move {
            let service_result = less_computer.cancel(Some(session_id)).await;
            let resource_result = match control {
                Some(control) => {
                    let _guard = VoiceControlGuard {
                        session_id,
                        control: Arc::clone(&control),
                        controls,
                    };
                    control.cancel_resources().await
                }
                None => Ok(()),
            };
            let _ = less_computer.abort_capture(session_id);
            resource_result.and(service_result)
        })
    }

    pub async fn cancel_active_voice_session(
        &self,
        expected_session_id: Option<SessionId>,
    ) -> Result<(), BackendError> {
        if let Some(session_id) = self.snapshot().dictation.session_id {
            if expected_session_id.is_some_and(|expected| expected != session_id) {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    "voice cancellation targets a different session",
                ));
            }
            return self.cancel_dictation(Some(session_id)).await;
        }

        if let Some(session_id) = self.less_computer_active_session() {
            if expected_session_id.is_some_and(|expected| expected != session_id) {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    "voice cancellation targets a different session",
                ));
            }
            return self.cancel_less_computer(Some(session_id)).await;
        }

        if self
            .deps
            .services
            .qa
            .snapshot()
            .await
            .is_ok_and(|snapshot| {
                matches!(
                    snapshot.phase,
                    crate::domains::QaPhase::Recording
                        | crate::domains::QaPhase::Thinking
                        | crate::domains::QaPhase::AwaitingApproval
                )
            })
        {
            return self.deps.services.qa.cancel(expected_session_id).await;
        }
        if self
            .deps
            .services
            .selection_voice
            .snapshot()
            .await
            .is_ok_and(|snapshot| snapshot.phase != crate::domains::SelectionVoicePhase::Idle)
        {
            return self
                .deps
                .services
                .selection_voice
                .cancel(expected_session_id)
                .await;
        }
        Err(BackendError::new(
            BackendErrorCode::InvalidState,
            "no active voice session",
        ))
    }

    /// Capture the immutable response-provider/preferences snapshot for a QA
    /// text turn. ASR is not required; QA voice captures both stages through
    /// `start_qa_voice_capture`. This is an adapter seam, not a UI use-case.
    #[doc(hidden)]
    pub async fn capture_host_dictation_context(
        &self,
        options: DictationStartOptions,
    ) -> Result<Arc<DictationContext>, BackendError> {
        Ok(Arc::new(
            self.capture_dictation_context(&options, DictationContextPurpose::QaText)
                .await?,
        ))
    }

    pub fn subscribe(&self) -> EventSubscription {
        self.events.subscribe()
    }

    /// Replay the bounded instance-local event tail after `sequence`.
    ///
    /// Hosts use this after a cold UI mount or a lag notification. A truncated
    /// result means the caller must rebuild its complete view model from the
    /// current snapshots before applying the returned tail.
    pub fn replay_events_after(&self, sequence: u64) -> EventReplay {
        self.events.replay_after(sequence)
    }

    /// Return a typed publisher for platform/transport Adapters that need to
    /// report progress or capability changes on the backend event stream.
    pub fn event_publisher(&self) -> BackendEventPublisher {
        BackendEventPublisher::new(Arc::clone(&self.events))
    }

    pub fn request_host_action(&self, action: HostAction) -> Result<(), BackendError> {
        self.deps.host_actions.request(action)
    }

    fn engine_progress_sink(&self) -> Arc<dyn EngineProgressSink> {
        Arc::new(BackendEngineProgress {
            recovery: Arc::clone(&self.recovery),
            task_spawner: Arc::clone(&self.deps.task_spawner),
            events: Arc::clone(&self.events),
            state: Arc::clone(&self.state),
            phase_changed: Arc::clone(&self.phase_changed),
            text_insertions: Arc::clone(&self.text_insertions),
            raw_transcripts: Mutex::new(HashMap::new()),
        })
    }

    pub async fn start(&self) -> Result<StartupSnapshot, BackendError> {
        let _lifecycle_gate = self.backend_lifecycle_gate.lock().await;
        self.backend_shutdown_requested
            .store(false, Ordering::Release);
        if let Some(error) = &self.startup_error {
            return Err(error.clone());
        }
        // Native status warms only through the already-bound sync gate. A
        // pending journal therefore uses the Host's read-only loader before
        // startup recovery/auto-sync tries to capture credentials.
        if !self.snapshot().running {
            self.recover_cloud_notes()?;
        }
        let before = self.get_preferences();
        let warmed = self.deps.credential_store.status(before).await;
        if let Some(sync) = &self.encrypted_sync {
            // Keep Settings available even after a denied/failed warm read.
            // The service records its own retryable recovery/storage error;
            // runtime admission remains fenced until recovery is complete.
            let _ = sync.start(Arc::clone(&self.deps.task_spawner)).await;
        } else {
            // Local migration has the same crash journal as cloud sync, but it
            // has no service startup hook when the user is signed out.
            let _ = self.local_migration_store.recover_registered().await;
        }
        let preferences = self.get_preferences();
        let status = match warmed {
            // Recovery can replace both preferences and credentials. Recompute
            // from the new in-memory target after it has settled.
            Ok(_) if self.encrypted_sync.is_some() => {
                self.deps.credential_store.status(preferences.clone()).await
            }
            Ok(credentials) => Ok(credentials),
            Err(error) => Err(error),
        };
        let credentials = match status {
            Ok(credentials) => credentials,
            Err(error) => {
                log::warn!(
                    "[core] startup credential status unavailable: {:?}",
                    error.code
                );
                CredentialsStatus {
                    pipeline_mode: crate::shared_types::effective_pipeline_mode(
                        preferences.multimodal_pipeline_enabled,
                        preferences.pipeline_mode,
                    ),
                    ..CredentialsStatus::default()
                }
            }
        };
        let snapshot = {
            let mut state = self.state.write().expect("backend state lock poisoned");
            state.credentials = credentials;
            if state.running {
                return Ok(StartupSnapshot {
                    contract_version: crate::BACKEND_CONTRACT_VERSION.to_string(),
                    backend: BackendSnapshot {
                        running: true,
                        dictation: state.dictation.clone(),
                        vocabulary_revision: self.vocabulary_revision.load(Ordering::Acquire),
                        history_revision: self.history_revision.load(Ordering::Acquire),
                        style_pack_revision: self.style_pack_revision.load(Ordering::Acquire),
                        preferences_revision: self.preferences_revision.load(Ordering::Acquire),
                        credentials: state.credentials.clone(),
                    },
                });
            }
            state.running = true;
            self.events.publish(None, BackendEventKind::BackendStarted);
            StartupSnapshot {
                contract_version: crate::BACKEND_CONTRACT_VERSION.to_string(),
                backend: BackendSnapshot {
                    running: true,
                    dictation: state.dictation.clone(),
                    vocabulary_revision: self.vocabulary_revision.load(Ordering::Acquire),
                    history_revision: self.history_revision.load(Ordering::Acquire),
                    style_pack_revision: self.style_pack_revision.load(Ordering::Acquire),
                    preferences_revision: self.preferences_revision.load(Ordering::Acquire),
                    credentials: state.credentials.clone(),
                },
            }
        };
        if let Err(error) = self.configure_voice_activation().await {
            log::warn!("[voice-activation] startup configuration failed: {error}");
        }
        Ok(snapshot)
    }

    pub async fn shutdown(&self) -> Result<(), BackendError> {
        self.clear_recoveries();
        let _lifecycle_gate = self.backend_lifecycle_gate.lock().await;
        self.backend_shutdown_requested
            .store(true, Ordering::Release);
        let _ = self
            .stop_voice_activation(crate::voice_activation::VoiceActivationStopReason::Disabled)
            .await;
        if let Some(sync) = &self.encrypted_sync {
            sync.shutdown().await;
        }
        let (active_session, preserve_quick_note, was_running) = {
            let mut state = self.state.write().expect("backend state lock poisoned");
            if !state.running {
                (None, false, false)
            } else {
                let active_session = state.dictation.session_id;
                let preserve_quick_note = active_session.is_some()
                    && state.dictation_context.as_ref().is_some_and(|context| {
                        context.output_target == DictationOutputTarget::QuickNote
                    });
                self.events.publish(None, BackendEventKind::BackendStopping);
                if active_session.is_some() {
                    state.dictation.phase = DictationPhase::Cancelled;
                    self.events.publish(
                        state.dictation.session_id,
                        BackendEventKind::DictationStateChanged(state.dictation.clone()),
                    );
                }
                state.running = false;
                state.dictation = DictationStateSnapshot::default();
                state.dictation_context = None;
                state.dictation_start_output_target = None;
                state.silence_monitor = None;
                state.transcripts.clear();
                self.phase_changed.notify_waiters();
                (active_session, preserve_quick_note, true)
            }
        };
        let pending_captures = std::mem::take(
            &mut *self
                .pending_audio_captures
                .lock()
                .expect("pending audio capture lock poisoned"),
        );
        for capture in pending_captures.into_values() {
            let _ = capture.discard().await;
        }
        if !was_running {
            return Ok(());
        }
        // Mirror cancel_dictation: settle provisional recording drafts before
        // adapter teardown so shutdown cannot leave orphan `recording` rows
        // (including when no abandoned starter remains to reconcile them).
        if let Some(session_id) = active_session {
            if preserve_quick_note {
                if let Ok(entries) = self.list_history() {
                    if let Some(mut entry) = entries
                        .into_iter()
                        .find(|entry| entry.id == session_id.to_string())
                    {
                        if entry.error_code.as_deref() == Some("recording") {
                            entry.error_code = Some("cancelled".to_string());
                            entry.has_audio_recording = Some(true);
                            let _ = self.update_history_entry(entry);
                        }
                    }
                }
            } else {
                self.remove_recording_draft(session_id);
            }
        }
        self.disarm_edit_observation();
        // Start native teardown before awaiting unrelated domain shutdown.
        // This also retains a cleanup hold if the shutdown caller disappears.
        let dictation_cleanup =
            active_session.map(|session_id| self.cancel_session_adapters(session_id));
        let selection_result = match self.deps.services.selection.snapshot().await {
            Ok(snapshot)
                if matches!(
                    snapshot.phase,
                    crate::domains::SelectionPhase::Capturing
                        | crate::domains::SelectionPhase::Preview
                        | crate::domains::SelectionPhase::Applying
                ) =>
            {
                self.deps
                    .services
                    .selection
                    .cancel(snapshot.session_id)
                    .await
            }
            Ok(_) => Ok(()),
            Err(error) if error.code == BackendErrorCode::Unsupported => Ok(()),
            Err(error) => Err(error),
        };
        let selection_voice_result = match self.deps.services.selection_voice.snapshot().await {
            Ok(snapshot)
                if matches!(
                    snapshot.phase,
                    crate::domains::SelectionVoicePhase::Recording
                        | crate::domains::SelectionVoicePhase::Processing
                        | crate::domains::SelectionVoicePhase::AwaitingIntent
                        | crate::domains::SelectionVoicePhase::Preview
                        | crate::domains::SelectionVoicePhase::Applying
                ) =>
            {
                self.deps
                    .services
                    .selection_voice
                    .cancel(snapshot.session_id)
                    .await
            }
            Ok(_) => Ok(()),
            Err(error) if error.code == BackendErrorCode::Unsupported => Ok(()),
            Err(error) => Err(error),
        };
        let qa_result = match self.deps.services.qa.snapshot().await {
            Ok(snapshot)
                if matches!(
                    snapshot.phase,
                    crate::domains::QaPhase::Recording
                        | crate::domains::QaPhase::Thinking
                        | crate::domains::QaPhase::AwaitingApproval
                ) =>
            {
                self.deps.services.qa.cancel(snapshot.session_id).await
            }
            Ok(_) => Ok(()),
            Err(error) if error.code == BackendErrorCode::Unsupported => Ok(()),
            Err(error) => Err(error),
        };
        let remote_input_result = match self.deps.services.remote_input.status() {
            Ok(status) if status.enabled || status.running => {
                self.deps
                    .services
                    .remote_input
                    .configure(crate::domains::RemoteInputConfig {
                        enabled: false,
                        port: status.port,
                    })
                    .await
            }
            Ok(_) => Ok(()),
            Err(error) if error.code == BackendErrorCode::Unsupported => Ok(()),
            Err(error) => Err(error),
        };
        if let Some(cleanup) = dictation_cleanup {
            let cancel_result = cleanup.await;
            let host_result = active_session
                .map(|session_id| self.hide_dictation_feedback(session_id))
                .unwrap_or(Ok(()));
            cancel_result?;
            host_result?;
        }
        selection_result?;
        selection_voice_result?;
        qa_result?;
        self.cancel_less_computer(None).await?;
        self.deps.services.less_computer.dismiss();
        self.dismiss_pending_corrections();
        remote_input_result
    }

    pub fn snapshot(&self) -> BackendSnapshot {
        let state = self.state.read().expect("backend state lock poisoned");
        BackendSnapshot {
            running: state.running,
            dictation: state.dictation.clone(),
            vocabulary_revision: self.vocabulary_revision.load(Ordering::Acquire),
            history_revision: self.history_revision.load(Ordering::Acquire),
            style_pack_revision: self.style_pack_revision.load(Ordering::Acquire),
            preferences_revision: self.preferences_revision.load(Ordering::Acquire),
            credentials: state.credentials.clone(),
        }
    }

    pub fn latest_voice_activation_state(
        &self,
    ) -> Option<crate::voice_activation::VoiceActivationStateSnapshot> {
        self.events.latest_voice_activation_state()
    }

    pub fn dictation_output_target(&self) -> Option<DictationOutputTarget> {
        let state = self.state.read().expect("backend state lock poisoned");
        state
            .dictation_context
            .as_ref()
            .map(|context| context.output_target)
            .or(state.dictation_start_output_target)
    }

    /// Dispatch a launcher/single-instance intent through the same state
    /// machine and domain Interfaces used by normal host calls.
    pub async fn dispatch_cli_intent(
        &self,
        intent: crate::cli::CliIntent,
    ) -> Result<CliDispatchOutcome, BackendError> {
        match intent {
            crate::cli::CliIntent::ToggleDictation => match self.snapshot().dictation.phase {
                DictationPhase::Idle => self
                    .start_dictation()
                    .await
                    .map(CliDispatchOutcome::DictationStarted),
                DictationPhase::Starting | DictationPhase::Recording => self
                    .stop_dictation()
                    .await
                    .map(CliDispatchOutcome::DictationCompleted),
                DictationPhase::Transcribing
                | DictationPhase::Polishing
                | DictationPhase::Inserting
                | DictationPhase::Completed
                | DictationPhase::Cancelled
                | DictationPhase::Failed => Ok(CliDispatchOutcome::Noop),
            },
            crate::cli::CliIntent::ToggleQa => {
                let qa = &self.deps.services.qa;
                let snapshot = qa.snapshot().await?;
                match (snapshot.phase, snapshot.session_id) {
                    (crate::QaPhase::Recording, Some(session_id)) => {
                        qa.stop_recording(session_id).await?
                    }
                    (crate::QaPhase::Thinking | crate::QaPhase::AwaitingApproval, _) => {
                        return Ok(CliDispatchOutcome::Noop)
                    }
                    _ => qa.start_question().await?,
                }
                Ok(CliDispatchOutcome::QaToggled)
            }
            crate::cli::CliIntent::CancelDictation => {
                if let Some(session_id) = self.snapshot().dictation.session_id {
                    self.cancel_dictation(Some(session_id)).await?;
                } else if let Some(session_id) = self.less_computer_active_session() {
                    // 1.x voice_agent shared the dictation cancellation scope.
                    // Keep the separate QA domain outside this launcher intent.
                    self.cancel_less_computer(Some(session_id)).await?;
                } else {
                    return Ok(CliDispatchOutcome::Noop);
                }
                Ok(CliDispatchOutcome::DictationCancelled)
            }
        }
    }

    fn arm_pending_audio_capture(
        &self,
        press_id: u64,
        pressed_at: std::time::Instant,
        audio_source: DictationAudioSource,
    ) -> bool {
        if audio_source != DictationAudioSource::Microphone {
            return false;
        }
        if self
            .state
            .read()
            .expect("backend state lock poisoned")
            .dictation
            .session_id
            .is_some()
        {
            return false;
        }
        let preferences = self.get_preferences();
        let request = CaptureStartRequest {
            press_id,
            pressed_at,
            microphone_device_name: (!preferences.microphone_device_name.trim().is_empty())
                .then(|| preferences.microphone_device_name.clone()),
            low_latency: preferences.low_latency_dictation_enabled,
            pre_roll_ms: 500,
            audio_processing: crate::audio::AudioProcessingConfig {
                enhancement_enabled: preferences.audio_enhancement_enabled,
                dsp: preferences.audio_dsp,
            },
        };
        match self.deps.dictation_engine.arm_audio_capture(request) {
            Ok(capture) => {
                let replaced = self
                    .pending_audio_captures
                    .lock()
                    .expect("pending audio capture lock poisoned")
                    .insert(PendingAudioCaptureKey::Hotkey(press_id), capture);
                if let Some(replaced) = replaced {
                    self.deps.task_spawner.spawn(Box::pin(async move {
                        if let Err(error) = replaced.discard().await {
                            log::warn!("failed to discard replaced provisional capture: {error}");
                        }
                    }));
                }
                true
            }
            Err(error) if error.code == BackendErrorCode::Unsupported => false,
            Err(error) => {
                log::warn!("provisional dictation capture unavailable: {error}");
                false
            }
        }
    }

    fn take_pending_audio_capture(
        &self,
        key: PendingAudioCaptureKey,
    ) -> Option<Box<dyn PendingAudioCapture>> {
        self.pending_audio_captures
            .lock()
            .expect("pending audio capture lock poisoned")
            .remove(&key)
    }

    async fn discard_pending_audio_capture(
        &self,
        key: PendingAudioCaptureKey,
    ) -> Result<(), BackendError> {
        let capture = self.take_pending_audio_capture(key);
        match capture {
            Some(capture) => capture.discard().await,
            None => Ok(()),
        }
    }

    fn schedule_pending_audio_capture_discard(
        &self,
        capture: Option<Box<dyn PendingAudioCapture>>,
    ) {
        let Some(capture) = capture else {
            return;
        };
        self.deps.task_spawner.spawn(Box::pin(async move {
            if let Err(error) = capture.discard().await {
                log::warn!("failed to discard provisional dictation capture: {error}");
            }
        }));
    }

    /// Apply physical dictation-key edges using the shared hotkey-mode rules.
    ///
    /// Native listeners provide a stable physical-press id plus monotonic event
    /// timestamps; Core owns deduplication, arbitration, duration and cooldown.
    pub async fn dispatch_dictation_hotkey_edge(
        &self,
        edge: DictationHotkeyEdge,
    ) -> Result<CliDispatchOutcome, BackendError> {
        self.dispatch_dictation_hotkey_edge_with_session_options(
            edge,
            DictationHotkeyDispatchOptions::default(),
        )
        .await
    }

    /// Apply a physical dictation-key edge with host-captured start options.
    ///
    /// This is primarily used by native hotkey adapters that receive a
    /// translation modifier before the dictation press. The options are only
    /// consumed when this edge actually starts a new session.
    pub async fn dispatch_dictation_hotkey_edge_with_options(
        &self,
        edge: DictationHotkeyEdge,
        options: DictationStartOptions,
    ) -> Result<CliDispatchOutcome, BackendError> {
        self.dispatch_dictation_hotkey_edge_with_session_options(
            edge,
            DictationHotkeyDispatchOptions {
                start: options,
                stop: DictationStopOptions::default(),
            },
        )
        .await
    }

    /// Apply a physical hotkey edge with host-captured start and stop options.
    ///
    /// Start options are consumed only when the edge creates a session. Stop
    /// options are consumed only when it finalizes one. This preserves desktop
    /// translation-modifier semantics without making the host duplicate the
    /// Toggle/Hold/Auto state machine.
    pub async fn dispatch_dictation_hotkey_edge_with_session_options(
        &self,
        edge: DictationHotkeyEdge,
        options: DictationHotkeyDispatchOptions,
    ) -> Result<CliDispatchOutcome, BackendError> {
        use crate::hotkey_interpreter::HotkeyIntent;

        // Pressed and Released stay FIFO for toggle-like modes even though start/finalize await
        // native work. Hold-mode release deliberately bypasses the gate so a physical key-up can
        // cancel native startup instead of waiting for the recorder to become live. Combined also
        // bypasses this gate because it has a dedicated low-latency host bridge.
        let preferences = self.get_preferences();
        let mode = preferences.hotkey.mode;
        let bypass_dispatch_gate = matches!(edge, DictationHotkeyEdge::Combined { .. })
            || (matches!(edge, DictationHotkeyEdge::Released { .. })
                && matches!(mode, crate::shared_types::HotkeyMode::Hold));
        let _dispatch_guard = if bypass_dispatch_gate {
            None
        } else {
            Some(self.hotkey_dispatch_gate.lock().await)
        };
        let modifier_only =
            crate::shortcut_types::is_modifier_chord_binding(&preferences.dictation_hotkey)
                || crate::hotkey_interpreter::modifier_arbitration_required(
                    crate::shortcut_types::legacy_modifier_trigger(&preferences.dictation_hotkey),
                    mode,
                );
        let intent = {
            let mut hotkey = self
                .hotkey
                .lock()
                .expect("hotkey interpreter lock poisoned");
            let phase = self.snapshot().dictation.phase;
            match edge {
                DictationHotkeyEdge::Pressed { press_id, at } => {
                    hotkey.press(press_id, at, mode, phase, modifier_only)
                }
                DictationHotkeyEdge::Released { press_id, at } => {
                    hotkey.release(press_id, at, mode, phase)
                }
                DictationHotkeyEdge::Combined { press_id, at: _ } => hotkey.combined(press_id),
            }
        };
        let _pending_capture_guard = if let DictationHotkeyEdge::Pressed { press_id, at } = edge {
            if matches!(
                intent,
                HotkeyIntent::Start { .. } | HotkeyIntent::WaitForModifierGrace { .. }
            ) && options.start.audio_source == DictationAudioSource::Microphone
                && self.arm_pending_audio_capture(press_id, at, options.start.audio_source)
            {
                Some(PendingAudioCaptureAbortGuard {
                    captures: Arc::clone(&self.pending_audio_captures),
                    task_spawner: Arc::clone(&self.deps.task_spawner),
                    key: PendingAudioCaptureKey::Hotkey(press_id),
                })
            } else {
                None
            }
        } else {
            None
        };
        if let DictationHotkeyEdge::Combined { press_id, .. } = edge {
            let _ = self
                .discard_pending_audio_capture(PendingAudioCaptureKey::Hotkey(press_id))
                .await;
        }
        let (intent, reservation) = if let HotkeyIntent::WaitForModifierGrace { press_id } = intent
        {
            // Only modifier-only triggers pay this delay. The separate Combined
            // bridge can mark the same generation while this task is sleeping.
            tokio::time::sleep(
                crate::hotkey_interpreter::HotkeyInterpreter::MODIFIER_ARBITRATION_GRACE,
            )
            .await;
            let (intent, reservation) = {
                let mut hotkey = self
                    .hotkey
                    .lock()
                    .expect("hotkey interpreter lock poisoned");
                let intent = hotkey.after_modifier_grace(press_id, self.snapshot().dictation.phase);
                let reservation = if matches!(intent, HotkeyIntent::Start { .. }) {
                    Some(self.reserve_dictation_session(
                        options.start.insert_text,
                        options.start.output_target,
                        Some(PendingAudioCaptureKey::Hotkey(press_id)),
                    ))
                } else {
                    None
                };
                (intent, reservation)
            };
            if !matches!(intent, HotkeyIntent::Start { .. }) {
                let _ = self
                    .discard_pending_audio_capture(PendingAudioCaptureKey::Hotkey(press_id))
                    .await;
            }
            (intent, reservation)
        } else {
            match intent {
                HotkeyIntent::Start { press_id } => {
                    let reservation = {
                        let hotkey = self
                            .hotkey
                            .lock()
                            .expect("hotkey interpreter lock poisoned");
                        hotkey.start_is_current(press_id).then(|| {
                            self.reserve_dictation_session(
                                options.start.insert_text,
                                options.start.output_target,
                                Some(PendingAudioCaptureKey::Hotkey(press_id)),
                            )
                        })
                    };
                    if reservation.is_some() {
                        (intent, reservation)
                    } else {
                        let _ = self
                            .discard_pending_audio_capture(PendingAudioCaptureKey::Hotkey(press_id))
                            .await;
                        self.hotkey
                            .lock()
                            .expect("hotkey interpreter lock poisoned")
                            .combo_cancelled(press_id);
                        (HotkeyIntent::Noop, None)
                    }
                }
                _ => (intent, None),
            }
        };

        match intent {
            HotkeyIntent::Noop | HotkeyIntent::WaitForModifierGrace { .. } => {
                Ok(CliDispatchOutcome::Noop)
            }
            HotkeyIntent::Start { press_id } => {
                let result = match reservation.expect("Start intent must claim its session") {
                    Ok(reservation) => {
                        self.start_reserved_dictation(reservation, options.start)
                            .await
                    }
                    Err(error) => {
                        let _ = self
                            .discard_pending_audio_capture(PendingAudioCaptureKey::Hotkey(press_id))
                            .await;
                        Err(error)
                    }
                };
                // Microphone and ASR startup can take long enough for Combined
                // to overtake this task. Re-check before reporting a live session.
                let combined = self
                    .hotkey
                    .lock()
                    .expect("hotkey interpreter lock poisoned")
                    .start_finished(press_id, result.is_ok());
                match result {
                    Ok(session_id) if combined => {
                        self.cancel_dictation(Some(session_id)).await?;
                        self.hotkey
                            .lock()
                            .expect("hotkey interpreter lock poisoned")
                            .combo_cancelled(press_id);
                        Ok(CliDispatchOutcome::DictationCancelled)
                    }
                    Ok(session_id) => Ok(CliDispatchOutcome::DictationStarted(session_id)),
                    Err(error) => {
                        if combined {
                            self.hotkey
                                .lock()
                                .expect("hotkey interpreter lock poisoned")
                                .combo_cancelled(press_id);
                        }
                        Err(error)
                    }
                }
            }
            HotkeyIntent::Stop => self
                .stop_dictation_with_options(options.stop)
                .await
                .map(CliDispatchOutcome::DictationCompleted),
            HotkeyIntent::Cancel { press_id } => {
                let active = self.snapshot().dictation.session_id;
                if active.is_none() {
                    return Ok(CliDispatchOutcome::Noop);
                }
                self.cancel_dictation(active).await?;
                self.hotkey
                    .lock()
                    .expect("hotkey interpreter lock poisoned")
                    .combo_cancelled(press_id);
                Ok(CliDispatchOutcome::DictationCancelled)
            }
        }
    }

    /// Transfer the recording-key prefix into a fresh voice question. Serialize
    /// with physical dictation edges so a delayed prefix release cannot restart
    /// dictation after QA has acquired the microphone.
    pub async fn start_voice_question_from_recording_key(&self) -> Result<(), BackendError> {
        let _dispatch = self.hotkey_dispatch_gate.lock().await;
        let snapshot = self.snapshot().dictation;
        if let Some(session_id) = snapshot.session_id {
            if !matches!(
                snapshot.phase,
                DictationPhase::Starting | DictationPhase::Recording
            ) {
                return Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "dictation is finalizing",
                ));
            }
            if let Err(error) = self.cancel_dictation(Some(session_id)).await {
                // The independent combo-abort bridge may have claimed this same
                // prefix already. Its native cleanup still owns the voice lease.
                if self.snapshot().dictation.session_id.is_some()
                    || error.code != BackendErrorCode::InvalidState
                {
                    return Err(error);
                }
            }
        }
        let provisional = std::mem::take(
            &mut *self
                .pending_audio_captures
                .lock()
                .expect("pending audio capture lock poisoned"),
        );
        for capture in provisional.into_values() {
            capture.discard().await?;
        }
        self.hotkey
            .lock()
            .expect("hotkey interpreter lock poisoned")
            .reset();
        // Logical cancellation can precede the final native cleanup hold. Never
        // cancel another domain or open a second microphone during that interval.
        for _ in 0..25 {
            if self.voice_sessions.runtime_restore_idle() {
                return self.deps.services.qa.start_question().await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        Err(BackendError::new(
            BackendErrorCode::Busy,
            "microphone is still being released",
        ))
    }

    /// Accept the only mutable dictation intent into the current session. The
    /// engine only uses it during final polish, so synchronize at the common
    /// stop boundary instead of racing engine registration during Starting.
    pub async fn update_dictation_translation_requested(
        &self,
        requested: bool,
    ) -> Result<(), BackendError> {
        let preferences = self.get_preferences();
        {
            let mut state = self.state.write().expect("backend state lock poisoned");
            ensure_running(&state)?;
            if !matches!(
                state.dictation.phase,
                DictationPhase::Starting | DictationPhase::Recording
            ) {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "dictation translation can only change before finalization",
                ));
            }
            let session_id = state.dictation.session_id.ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::InvalidState,
                    "no active dictation session",
                )
            })?;
            state.dictation_translation_requested = Some(requested);
            let effective = if let Some(context) = state.dictation_context.as_ref() {
                let updated = Arc::new(context.with_translation_requested(requested));
                let effective = updated.polish.translation_active;
                state.dictation_context = Some(updated);
                effective
            } else {
                // Startup has not frozen its context yet. Retain the raw intent
                // above; capture completion resolves it against the frozen
                // target/working languages, rather than losing this key edge.
                crate::shared_types::translation_effective(
                    requested,
                    &preferences.translation_target_language,
                    &preferences.working_languages,
                )
            };
            if state.dictation.translation_active != effective {
                state.dictation.translation_active = effective;
                self.events.publish(
                    Some(session_id),
                    BackendEventKind::DictationStateChanged(state.dictation.clone()),
                );
            }
        }
        Ok(())
    }

    pub fn dictation_translation_target(&self) -> Option<DictationTranslationTarget> {
        let state = self.state.read().expect("backend state lock poisoned");
        let context = state.dictation_context.as_ref()?;
        Some(DictationTranslationTarget {
            session_id: state.dictation.session_id?,
            target_language: context.polish.translation_target_language.clone(),
            working_languages: context.polish.working_languages.clone(),
            mutable: state.running
                && state.dictation.phase == DictationPhase::Recording
                && context.polish.translation_active,
        })
    }

    /// Explicitly retarget this recording and remember the choice. Ordinary settings
    /// edits still leave an in-flight recording's frozen context untouched.
    pub fn select_dictation_translation_target(
        &self,
        session_id: SessionId,
        target_language: String,
    ) -> Result<DictationTranslationTarget, BackendError> {
        let target =
            crate::language_catalog::native_language_name(&target_language).ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    "unsupported translation language",
                )
            })?;
        let _write_guard = self
            .settings_write_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state = self.state.write().expect("backend state lock poisoned");
        ensure_running(&state)?;
        if state.dictation.session_id != Some(session_id)
            || state.dictation.phase != DictationPhase::Recording
        {
            return Err(BackendError::new(
                BackendErrorCode::InvalidState,
                "translation picker belongs to a recording that has ended",
            ));
        }
        let context = state.dictation_context.as_ref().ok_or_else(|| {
            BackendError::new(
                BackendErrorCode::InvalidState,
                "recording context is not ready",
            )
        })?;
        if !context.polish.translation_active
            || !crate::shared_types::translation_effective(
                true,
                &target,
                &context.polish.working_languages,
            )
        {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "translation is inactive or the target matches the only working language",
            ));
        }
        let mut updated = (**context).clone();
        updated.polish.translation_target_language = target.clone();
        let result = DictationTranslationTarget {
            session_id,
            target_language: target.clone(),
            working_languages: updated.polish.working_languages.clone(),
            mutable: true,
        };
        // Keep finalization outside this critical section. A failed save changes neither
        // the active target nor the remembered choice, and no other preference is overwritten.
        self.preferences
            .update(|preferences| preferences.translation_target_language = target)?;
        state.dictation_context = Some(Arc::new(updated));
        // The common stop boundary must also send the changed context to a streaming engine.
        state.dictation_translation_requested = Some(true);
        drop(state);
        self.publish_preferences_changed();
        Ok(result)
    }

    pub fn siwc_service(&self) -> Result<Arc<crate::siwc::SiwcService>, BackendError> {
        self.deps
            .credential_store
            .siwc()
            .ok_or_else(|| crate::siwc::error("unavailable").into_backend())
    }

    pub async fn siwc_for_channel(
        &self,
        channel: &str,
    ) -> Result<Arc<crate::siwc::SiwcService>, BackendError> {
        if !self
            .list_channels(ChannelKind::Llm)
            .await?
            .iter()
            .any(|c| c.id == channel && c.provider_type == crate::siwc::PROVIDER_ID)
        {
            return Err(crate::siwc::error("channel_missing").into_backend());
        }
        self.siwc_service()
    }

    pub async fn begin_siwc_sign_in(
        &self,
        channel: String,
        new_account: bool,
        enable_usage: bool,
    ) -> Result<crate::siwc::SiwcLaunch, BackendError> {
        let service = self.siwc_for_channel(&channel).await?;
        let launch = service
            .begin_sign_in(channel.clone(), new_account, enable_usage)
            .await
            .map_err(crate::siwc::SiwcError::into_backend)?;
        // Storage/browser preparation can race channel deletion or a provider switch.
        let current = self.siwc_for_channel(&channel).await;
        if current.is_ok() && service.authorizing(&channel, &launch.attempt_id) {
            return Ok(launch);
        }
        service
            .cancel_attempt(&channel, &launch.attempt_id)
            .await
            .map_err(crate::siwc::SiwcError::into_backend)?;
        current?;
        Err(crate::siwc::error("cancelled").into_backend())
    }

    async fn with_siwc_status(
        &self,
        mut status: CredentialsStatus,
    ) -> Result<CredentialsStatus, BackendError> {
        if let Some(service) = self.deps.credential_store.siwc() {
            let channel_id = self
                .deps
                .credential_store
                .active_provider(crate::ProviderSlot::Llm)
                .await?;
            let channel = &channel_id;
            if self
                .list_channels(ChannelKind::Llm)
                .await?
                .iter()
                .any(|c| &c.id == channel && c.provider_type == crate::siwc::PROVIDER_ID)
            {
                let session = service
                    .status(channel)
                    .await
                    .map_err(crate::siwc::SiwcError::into_backend)?;
                let model = self
                    .deps
                    .credential_store
                    .read(CredentialKey::new(
                        crate::CredentialNamespace::Llm,
                        Some(channel.clone()),
                        crate::credentials::LLM_MODEL_ACCOUNT,
                    )?)
                    .await?;
                status.llm_configured =
                    matches!(session.state.as_str(), "connected" | "usage_limited")
                        && model.is_some_and(|m| !m.expose_secret().trim().is_empty());
                status.ark_configured = status.llm_configured;
            }
        }
        Ok(status)
    }

    pub async fn get_credentials_status(&self) -> Result<CredentialsStatus, BackendError> {
        let status = self
            .deps
            .credential_store
            .status(self.get_preferences())
            .await?;
        let status = self.with_siwc_status(status).await?;
        self.state
            .write()
            .expect("backend state lock poisoned")
            .credentials = status.clone();
        Ok(status)
    }

    pub fn claim_service_configuration(&self) -> Result<Option<crate::ConfigurationMutationLease>, BackendError> {
        if self.preferences.has_host_projection() { self.voice_sessions.claim_configuration().map(Some) } else { Ok(None) }
    }

    pub async fn read_credential(
        &self,
        key: CredentialKey,
    ) -> Result<Option<SecretValue>, BackendError> {
        self.deps.credential_store.read(key).await
    }

    pub async fn set_credential(
        &self,
        key: CredentialKey,
        value: SecretValue,
    ) -> Result<CredentialsStatus, BackendError> {
        let mut configuration = self.claim_service_configuration()?;
        if let Some(lease) = configuration.as_mut() { lease.protect_async(); }
        // Dropping an SDK/IPC waiter cannot prove detached native writes have stopped.
        // Fail closed on abandonment; normal errors release admission after the adapter returns.
        let result = async {
        if key.namespace == crate::CredentialNamespace::Llm
            && crate::llm_protocol::CONFIG_ACCOUNTS.contains(&key.account.as_str())
        {
            crate::llm_protocol::LlmProtocolConfig::default()
                .apply(&key.account, value.expose_secret())?;
        }
        let invalidate = if key.namespace == crate::CredentialNamespace::Llm {
            let id = match &key.provider_id {
                Some(id) => id.clone(),
                None => {
                    self.deps
                        .credential_store
                        .active_provider(crate::ProviderSlot::Llm)
                        .await?
                }
            };
            self.list_channels(ChannelKind::Llm)
                .await?
                .into_iter()
                .find(|channel| channel.id == id)
                .map(|_| id)
        } else {
            None
        };
        self.deps.credential_store.write(key, value).await?;
        if let Some(id) = invalidate {
            self.deps
                .credential_store
                .mutate_channel(ChannelMutation::InvalidateTest {
                    kind: ChannelKind::Llm,
                    id,
                })
                .await?;
        }
        self.refresh_and_publish_credentials().await
        }.await;
        if let Some(lease) = configuration.as_mut() { lease.finish(); }
        result
    }

    pub async fn remove_credential(
        &self,
        key: CredentialKey,
    ) -> Result<CredentialsStatus, BackendError> {
        let mut configuration = self.claim_service_configuration()?;
        if let Some(lease) = configuration.as_mut() { lease.protect_async(); }
        // Dropping an SDK/IPC waiter cannot prove detached native writes have stopped.
        // Fail closed on abandonment; normal errors release admission after the adapter returns.
        let result = async {
        self.deps.credential_store.remove(key).await?;
        self.refresh_and_publish_credentials().await
        }.await;
        if let Some(lease) = configuration.as_mut() { lease.finish(); }
        result
    }

    pub async fn list_channels(
        &self,
        kind: ChannelKind,
    ) -> Result<Vec<ChannelSummary>, BackendError> {
        self.deps.credential_store.list_channels(kind).await
    }

    pub async fn create_channel(
        &self,
        kind: ChannelKind,
        provider_type: String,
        name: String,
    ) -> Result<String, BackendError> {
        match self
            .apply_channel_mutation(ChannelMutation::Create {
                kind,
                provider_type,
                name,
            })
            .await?
        {
            ChannelMutationResult::Created(id) => Ok(id),
            _ => Err(BackendError::new(
                BackendErrorCode::Internal,
                "credential store returned an invalid create-channel result",
            )),
        }
    }

    pub async fn set_channel_provider_type(
        &self,
        kind: ChannelKind,
        id: String,
        provider_type: String,
    ) -> Result<(), BackendError> {
        let provider_type = provider_type.trim().to_string();
        if provider_type.trim().is_empty() {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "provider type must not be blank",
            ));
        }
        if kind == ChannelKind::Asr {
            return self
                .apply_channel_mutation(ChannelMutation::SetProviderType {
                    kind,
                    id,
                    provider_type,
                })
                .await
                .map(|_| ());
        }
        let previous = self
            .list_channels(kind)
            .await?
            .into_iter()
            .find(|channel| channel.id == id)
            .ok_or_else(|| {
                BackendError::new(BackendErrorCode::InvalidArgument, "unknown channel")
            })?;
        let key = CredentialKey::new(
            crate::CredentialNamespace::Llm,
            Some(id.clone()),
            crate::llm_protocol::REQUEST_FORMAT_ACCOUNT,
        )?;
        let service_tier_key = CredentialKey::new(
            crate::CredentialNamespace::Llm,
            Some(id.clone()),
            crate::llm_protocol::SERVICE_TIER_ACCOUNT,
        )?;
        let leaving_siwc = previous.provider_type == crate::siwc::PROVIDER_ID
            && previous.provider_type != provider_type;
        if leaving_siwc {
            self.siwc_service()?
                .cancel_sign_in(&id)
                .await
                .map_err(crate::siwc::SiwcError::into_backend)?;
        }
        let siwc_channel = id.clone();
        let reset = kind == ChannelKind::Llm && previous.provider_type != provider_type;
        let (old_format, old_service_tier) = if reset {
            let old_format = self.deps.credential_store.read(key.clone()).await?;
            let old_service_tier = self
                .deps
                .credential_store
                .read(service_tier_key.clone())
                .await?;
            self.deps.credential_store.remove(key.clone()).await?;
            if let Err(error) = self
                .deps
                .credential_store
                .remove(service_tier_key.clone())
                .await
            {
                if let Some(value) = old_format.clone() {
                    self.deps.credential_store.write(key.clone(), value).await?;
                }
                return Err(error);
            }
            (old_format, old_service_tier)
        } else {
            (None, None)
        };
        let result = self
            .deps
            .credential_store
            .mutate_channel(ChannelMutation::SetProviderType {
                kind,
                id,
                provider_type,
            })
            .await
            .map(|_| ());
        if result.is_err() {
            if let Some(value) = old_format {
                self.deps.credential_store.write(key, value).await?;
            }
            if let Some(value) = old_service_tier {
                self.deps
                    .credential_store
                    .write(service_tier_key, value)
                    .await?;
            }
        }
        result?;
        if leaving_siwc {
            self.siwc_service()?
                .detach(siwc_channel)
                .await
                .map_err(crate::siwc::SiwcError::into_backend)?;
        }
        self.refresh_and_publish_credentials().await.map(|_| ())
    }

    pub async fn delete_channel_if_blank(
        &self,
        kind: ChannelKind,
        id: String,
    ) -> Result<bool, BackendError> {
        if kind == ChannelKind::Llm
            && self
                .list_channels(kind)
                .await?
                .iter()
                .any(|c| c.id == id && c.provider_type == crate::siwc::PROVIDER_ID)
        {
            if let Some(service) = self.deps.credential_store.siwc() {
                if service
                    .has_binding(&id)
                    .await
                    .map_err(crate::siwc::SiwcError::into_backend)?
                {
                    return Ok(false);
                }
            }
        }
        match self
            .apply_channel_mutation(ChannelMutation::DeleteIfBlank { kind, id })
            .await?
        {
            ChannelMutationResult::DeletedIfBlank(deleted) => Ok(deleted),
            _ => Err(BackendError::new(
                BackendErrorCode::Internal,
                "credential store returned an invalid draft-cleanup result",
            )),
        }
    }

    pub async fn rename_channel(
        &self,
        kind: ChannelKind,
        id: String,
        name: String,
    ) -> Result<(), BackendError> {
        self.apply_channel_mutation(ChannelMutation::Rename { kind, id, name })
            .await
            .map(|_| ())
    }

    pub async fn delete_channel(&self, kind: ChannelKind, id: String) -> Result<(), BackendError> {
        let is_siwc = kind == ChannelKind::Llm
            && self
                .list_channels(kind)
                .await?
                .iter()
                .any(|c| c.id == id && c.provider_type == crate::siwc::PROVIDER_ID);
        let service = self.deps.credential_store.siwc().filter(|_| is_siwc);
        if let Some(service) = &service {
            service
                .cancel_sign_in(&id)
                .await
                .map_err(crate::siwc::SiwcError::into_backend)?;
        }
        self.apply_channel_mutation(ChannelMutation::Delete {
            kind,
            id: id.clone(),
        })
        .await?;
        if let Some(service) = service {
            service
                .detach(id)
                .await
                .map_err(crate::siwc::SiwcError::into_backend)?;
        }
        Ok(())
    }

    pub async fn set_channel_enabled(
        &self,
        kind: ChannelKind,
        id: String,
        enabled: bool,
    ) -> Result<(), BackendError> {
        self.apply_channel_mutation(ChannelMutation::SetEnabled { kind, id, enabled })
            .await
            .map(|_| ())
    }

    pub async fn reorder_channels(
        &self,
        kind: ChannelKind,
        ids: Vec<String>,
    ) -> Result<(), BackendError> {
        self.apply_channel_mutation(ChannelMutation::Reorder { kind, ids })
            .await
            .map(|_| ())
    }

    pub async fn record_channel_test(
        &self,
        kind: ChannelKind,
        id: String,
        ok: bool,
        latency_ms: Option<u32>,
        error: Option<String>,
    ) -> Result<(), BackendError> {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        self.apply_channel_mutation(ChannelMutation::RecordTest {
            kind,
            id,
            ok,
            latency_ms,
            at,
            error,
        })
        .await
        .map(|_| ())
    }

    pub async fn invalidate_channel_test(
        &self,
        kind: ChannelKind,
        id: String,
    ) -> Result<(), BackendError> {
        self.apply_channel_mutation(ChannelMutation::InvalidateTest { kind, id })
            .await
            .map(|_| ())
    }

    pub async fn invalidate_channel_tests(&self, kind: ChannelKind) -> Result<(), BackendError> {
        self.apply_channel_mutation(ChannelMutation::InvalidateTests { kind })
            .await
            .map(|_| ())
    }

    pub async fn active_provider(&self, slot: ProviderSlot) -> Result<String, BackendError> {
        self.deps.credential_store.active_provider(slot).await
    }

    pub async fn set_active_provider(
        &self,
        slot: ProviderSlot,
        provider_id: String,
    ) -> Result<CredentialsStatus, BackendError> {
        let mut configuration = self.claim_service_configuration()?;
        if let Some(lease) = configuration.as_mut() { lease.protect_async(); }
        // Dropping an SDK/IPC waiter cannot prove detached native writes have stopped.
        // Fail closed on abandonment; normal errors release admission after the adapter returns.
        let result = async {
        if provider_id.trim().is_empty() {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "provider id must not be blank",
            ));
        }
        let owner_guard = if slot == ProviderSlot::Asr {
            Some(self.local_asr_channel_gate.lock().await)
        } else {
            None
        };
        let previous = if slot == ProviderSlot::Asr {
            self.asr_channel_owner().await?
        } else {
            None
        };
        self.deps
            .credential_store
            .set_active_provider(slot, provider_id)
            .await?;
        let retirement = self.release_previous_asr_owner(previous).await;
        // No runtime cleanup may trail an asynchronous credentials refresh: a
        // replacement channel/recording can already own the same runtime then.
        drop(owner_guard);
        let status = self.refresh_and_publish_credentials().await?;
        retirement?;
        Ok(status)
        }.await;
        if let Some(lease) = configuration.as_mut() { lease.finish(); }
        result
    }

    pub async fn activate_local_asr(
        &self,
        request: crate::domains::LocalAsrActivationRequest,
    ) -> Result<crate::domains::LocalAsrActivationResult, BackendError> {
        let mut configuration = self.claim_service_configuration()?;
        if let Some(lease) = configuration.as_mut() { lease.protect_async(); }
        // Dropping an SDK/IPC waiter cannot prove detached native writes have stopped.
        // Fail closed on abandonment; normal errors release admission after the adapter returns.
        let result = async {
        let owner_guard = self.local_asr_channel_gate.lock().await;
        let result = self.deps.services.local_asr.activate(request).await?;
        drop(owner_guard);
        self.refresh_and_publish_credentials().await?;
        Ok(result)
        }.await;
        if let Some(lease) = configuration.as_mut() { lease.finish(); }
        result
    }

    async fn apply_channel_mutation(
        &self,
        mutation: ChannelMutation,
    ) -> Result<ChannelMutationResult, BackendError> {
        let mut configuration = self.claim_service_configuration()?;
        if let Some(lease) = configuration.as_mut() { lease.protect_async(); }
        // Dropping an SDK/IPC waiter cannot prove detached native writes have stopped.
        // Fail closed on abandonment; normal errors release admission after the adapter returns.
        let result = async {
        let kind = match &mutation {
            ChannelMutation::ActivateLocalAsr { .. }
            | ChannelMutation::RegisterExperimentalAsr { .. } => ChannelKind::Asr,
            ChannelMutation::Create { kind, .. }
            | ChannelMutation::SetProviderType { kind, .. }
            | ChannelMutation::InvalidateTest { kind, .. }
            | ChannelMutation::InvalidateTests { kind }
            | ChannelMutation::DeleteIfBlank { kind, .. }
            | ChannelMutation::Rename { kind, .. }
            | ChannelMutation::Delete { kind, .. }
            | ChannelMutation::SetEnabled { kind, .. }
            | ChannelMutation::Reorder { kind, .. }
            | ChannelMutation::RecordTest { kind, .. } => *kind,
        };
        let owner_guard = if kind == ChannelKind::Asr {
            Some(self.local_asr_channel_gate.lock().await)
        } else {
            None
        };
        let previous = if kind == ChannelKind::Asr {
            self.asr_channel_owner().await?
        } else {
            None
        };
        let result = self.deps.credential_store.mutate_channel(mutation).await?;
        let retirement = self.release_previous_asr_owner(previous).await;
        drop(owner_guard);
        // The metadata commit still needs publishing when native cleanup fails.
        self.refresh_and_publish_credentials().await?;
        retirement?;
        Ok(result)
        }.await;
        if let Some(lease) = configuration.as_mut() { lease.finish(); }
        result
    }

    async fn asr_channel_owner(&self) -> Result<Option<(String, String)>, BackendError> {
        let id = match self
            .deps
            .credential_store
            .active_provider(ProviderSlot::Asr)
            .await
        {
            Ok(id) => id,
            Err(error) if error.code == BackendErrorCode::Unsupported => return Ok(None),
            Err(error) => return Err(error),
        };
        if id.is_empty() {
            return Ok(None);
        }
        let channels = match self
            .deps
            .credential_store
            .list_channels(ChannelKind::Asr)
            .await
        {
            Ok(channels) => channels,
            Err(error) if error.code == BackendErrorCode::Unsupported => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(
            match channels.into_iter().find(|channel| channel.id == id) {
                Some(channel) if channel.enabled => Some((id, channel.provider_type)),
                Some(_) => None,
                None => Some((id.clone(), id)), // Legacy provider-only selection.
            },
        )
    }

    async fn release_previous_asr_owner(
        &self,
        previous: Option<(String, String)>,
    ) -> Result<(), BackendError> {
        let Some(previous) = previous else {
            return Ok(());
        };
        if let Some(current) = self.asr_channel_owner().await? {
            // Editing an unrelated channel is not runtime retirement. A new
            // channel using the same shared runtime also keeps ownership; its
            // model can be replaced by the next explicit use, not a stale unload.
            if current == previous
                || current.1 == previous.1
                || Self::local_asr_runtime(&previous.1)
                    .is_some_and(|runtime| Self::local_asr_runtime(&current.1) == Some(runtime))
            {
                return Ok(());
            }
        }
        self.release_local_asr_provider(&previous.1).await
    }

    /// Whether the selected channel is one of the shared cloud ASR providers.
    /// Disabled channel errors also occur for local channels, which must not
    /// silently switch to another local model.
    async fn selected_asr_channel_is_shared_cloud(&self, preference_fallback: &str) -> bool {
        let selected_id = match self
            .deps
            .credential_store
            .active_provider(ProviderSlot::Asr)
            .await
        {
            Ok(provider) if !provider.trim().is_empty() => provider,
            _ => preference_fallback.to_string(),
        };
        let provider_type = match self
            .deps
            .credential_store
            .list_channels(ChannelKind::Asr)
            .await
        {
            Ok(channels) => {
                let provider = channels
                    .iter()
                    .find(|channel| channel.id == selected_id)
                    .or_else(|| channels.first())
                    .map(|channel| channel.provider_type.clone());
                provider.unwrap_or(selected_id)
            }
            Err(_) => selected_id,
        };
        crate::cloud_providers::SHARED_CLOUD_ASR_PROVIDER_TYPES.contains(&provider_type.as_str())
    }

    /// The local model dictation switches to when the selected cloud ASR
    /// channel is turned off or unconfigured: only where local ASR runs, with a sherpa-onnx
    /// model selected and its files installed — otherwise the disabled-channel
    /// error stands. Model, language and keep-loaded time are filled in from
    /// the same preferences a manual switch would use (DictationContext::capture).
    fn local_asr_switch_target(
        &self,
        preferences: &crate::UserPreferences,
    ) -> Option<crate::dictation_context::ProviderInvocation> {
        if !crate::shared_types::PlatformCapabilities::current().supports_local_asr {
            return None;
        }
        let target = crate::LocalAsrTarget::parse(
            crate::LocalAsrRuntime::SherpaOnnx,
            preferences.sherpa_onnx_model.trim(),
        )
        .ok()?;
        let installed = self
            .deps
            .services
            .model_store
            .as_ref()?
            .is_installed(&target)
            .unwrap_or(false);
        installed.then(|| {
            crate::dictation_context::ProviderInvocation::for_provider(
                crate::LocalAsrRuntime::SherpaOnnx.provider_id(),
            )
        })
    }

    async fn resolve_dictation_asr_provider(
        &self,
        preferences: &crate::UserPreferences,
    ) -> Result<crate::dictation_context::ProviderInvocation, BackendError> {
        let provider = match self
            .resolve_session_provider(ProviderSlot::Asr, &preferences.active_asr_provider)
            .await
        {
            Ok(provider) => provider,
            Err(error)
                if error.code == BackendErrorCode::InvalidState
                    && self
                        .selected_asr_channel_is_shared_cloud(&preferences.active_asr_provider)
                        .await =>
            {
                return self.local_asr_switch_target(preferences).ok_or(error);
            }
            Err(error) => return Err(error),
        };
        if crate::cloud_providers::SHARED_CLOUD_ASR_PROVIDER_TYPES
            .contains(&provider.provider_type.as_str())
        {
            if let Some(local) = self.local_asr_switch_target(preferences) {
                if !crate::cloud_providers::asr_channel_configured(
                    self.deps.credential_store.as_ref(),
                    &provider,
                )
                .await?
                {
                    return Ok(local);
                }
            }
        }
        Ok(provider)
    }

    async fn selected_local_asr_model_is_installed(
        &self,
        runtime: crate::LocalAsrRuntime,
        preferences: &crate::UserPreferences,
    ) -> bool {
        let model = match runtime {
            crate::LocalAsrRuntime::Foundry => &preferences.foundry_local_asr_model,
            crate::LocalAsrRuntime::SherpaOnnx => &preferences.sherpa_onnx_model,
            crate::LocalAsrRuntime::Generic => return false,
        };
        let Ok(target) = crate::LocalAsrTarget::parse(runtime, model.trim()) else {
            return false;
        };
        self.deps
            .services
            .local_asr
            .list_models(runtime)
            .await
            .ok()
            .is_some_and(|models| {
                models
                    .into_iter()
                    .any(|entry| entry.target == target && entry.installed)
            })
    }

    /// Which recognizer the next dictation will use, for hosts that show it
    /// (the Android keyboard's status dot): the selected channel's own kind,
    /// or Local when that channel is disabled or unconfigured and an installed
    /// local model steps in.
    pub async fn asr_route(&self) -> AsrRoute {
        let preferences = self.get_preferences();
        let local = match self.resolve_dictation_asr_provider(&preferences).await {
            Ok(provider) => {
                let Some(runtime) = Self::local_asr_runtime(&provider.provider_type) else {
                    return AsrRoute::Cloud;
                };
                if !self.deps.services.local_asr.engine_available(runtime) {
                    return AsrRoute::Unavailable;
                }
                if runtime == crate::LocalAsrRuntime::Foundry {
                    // Foundry's engine is compiled in even when the selected
                    // native model receipt is missing or a download/storage
                    // operation requires a process restart. Do not advertise a
                    // route that the next prepare call will reject.
                    let status = match self.deps.services.local_asr.runtime_status(runtime).await {
                        Ok(status) => status,
                        Err(_) => return AsrRoute::Unavailable,
                    };
                    if status.restart_required
                        || !self
                            .selected_local_asr_model_is_installed(runtime, &preferences)
                            .await
                    {
                        return AsrRoute::Unavailable;
                    }
                }
                // Sherpa is a real local route only when the selected model is
                // installed on this ABI. The native engine otherwise rejects
                // the dictation after the route has already been displayed.
                if runtime == crate::LocalAsrRuntime::SherpaOnnx
                    && self.local_asr_switch_target(&preferences).is_none()
                {
                    return AsrRoute::Unavailable;
                }
                true
            }
            Err(_) => return AsrRoute::Unavailable,
        };
        if !local {
            return AsrRoute::Cloud;
        }
        // Same test the dictation context applies: a polish channel that is
        // turned off or not configured means raw output.
        let polish_usable = match self
            .resolve_session_provider(ProviderSlot::Llm, &preferences.active_llm_provider)
            .await
        {
            Ok(llm) => {
                crate::cloud_providers::llm_channel_configured(
                    self.deps.credential_store.as_ref(),
                    &llm.provider_id,
                    &llm.provider_type,
                    llm.model.as_deref(),
                )
                .await
            }
            Err(_) => false,
        };
        if polish_usable {
            AsrRoute::Local
        } else {
            AsrRoute::LocalRaw
        }
    }

    /// How many dictations in history the local model and the cloud each
    /// recognized, and which one the latest used. Counted from history, so it
    /// survives restarts and follows the user's retention and deletions.
    pub fn asr_usage(&self) -> Result<AsrUsage, BackendError> {
        let mut usage = AsrUsage::default();
        let mut latest: Option<(String, bool)> = None;
        for entry in self.history.list()? {
            // Recording drafts and terminal ASR failures retain the provider
            // selected at start-up, but they never produced a recognition.
            if matches!(
                entry.error_code.as_deref(),
                Some(
                    "recording"
                        | "cancelled"
                        | "recordingFailed"
                        | "transcribeFailed"
                        | "emptyTranscript"
                )
            ) {
                continue;
            }
            let Some(provider) = entry.asr_provider.as_deref() else {
                continue;
            };
            let local = crate::dictation_context::is_local_asr_provider(provider);
            if local {
                usage.local += 1;
            } else {
                usage.cloud += 1;
            }
            if latest
                .as_ref()
                .is_none_or(|(created_at, _)| entry.created_at > *created_at)
            {
                latest = Some((entry.created_at, local));
            }
        }
        usage.last_local = latest.map(|(_, local)| local);
        Ok(usage)
    }

    fn local_asr_runtime(provider: &str) -> Option<crate::LocalAsrRuntime> {
        match provider {
            "local-qwen3" | "local-qwen3-mlx" | "local-qwen3-c" | "local-whisper"
            | "apple-whisper" => Some(crate::LocalAsrRuntime::Generic),
            "foundry-local" | "foundry-whisper" | "foundry-local-whisper" => {
                Some(crate::LocalAsrRuntime::Foundry)
            }
            "sherpa-onnx" | "sherpa-onnx-local" => Some(crate::LocalAsrRuntime::SherpaOnnx),
            _ => None,
        }
    }

    async fn release_local_asr_provider(&self, provider: &str) -> Result<(), BackendError> {
        if let Some(model) = crate::experimental_asr::ExperimentalAsrModel::from_provider(provider)
        {
            if let Some(service) = &self.deps.services.experimental_asr {
                service.release_runtime(model).await?;
            }
            return Ok(());
        }
        let Some(runtime) = Self::local_asr_runtime(provider) else {
            return Ok(());
        };
        match self.deps.services.local_asr.release(runtime).await {
            Err(error) if error.code == BackendErrorCode::Unsupported => Ok(()),
            result => result,
        }
    }

    pub async fn refresh_and_publish_credentials(&self) -> Result<CredentialsStatus, BackendError> {
        let status = self
            .deps
            .credential_store
            .status(self.get_preferences())
            .await?;
        let status = self.with_siwc_status(status).await?;
        self.state
            .write()
            .expect("backend state lock poisoned")
            .credentials = status.clone();
        self.events
            .publish(None, BackendEventKind::CredentialsChanged(status.clone()));
        Ok(status)
    }

    pub fn publish_local_migration_state_changed(&self) {
        self.publish_preferences_changed();
        self.publish_vocabulary_changed();
        self.publish_style_packs_changed();
    }

    pub fn get_preferences(&self) -> UserPreferences {
        self.preferences.get()
    }

    /// Consumes the "first launch of this major version" splash PV marker:
    /// returns false when the config's `splash_seen_version` matches the
    /// given current major (no replay); on mismatch it writes back the major
    /// and returns true, and the frontend plays the bundled splash animation
    /// (2.x upgrades and restarts within the same generation never replay).
    /// Returns true even when the disk write fails — better to replay once
    /// than silently swallow the first-launch experience; the marker retries
    /// on next launch. A successful write goes through
    /// publish_preferences_changed to bump the revision so in-flight settings
    /// pages with optimistic submits re-reconcile instead of wiping the
    /// marker with a stale document.
    pub fn take_splash_playback(&self, current_major: &str) -> bool {
        match self.preferences.update(|preferences| {
            if preferences.splash_seen_version == current_major {
                false
            } else {
                preferences.splash_seen_version = current_major.to_string();
                true
            }
        }) {
            Ok(should_play) => {
                if should_play {
                    self.publish_preferences_changed();
                }
                should_play
            }
            Err(error) => {
                log::warn!("[splash] failed to persist splash marker: {error}");
                true
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_preferences(
        &self,
        mut preferences: UserPreferences,
    ) -> Result<(), BackendError> {
        sync_style_pack_preferences(&mut preferences, &self.style_packs.list()?);
        self.preferences.set(preferences)?;
        self.hotkey
            .lock()
            .expect("hotkey interpreter lock poisoned")
            .reset();
        self.publish_preferences_changed();
        Ok(())
    }

    /// Persist a host-facing settings document after applying the shared
    /// shortcut compatibility and collision rules.
    #[cfg(test)]
    pub(crate) fn set_preferences_validated(
        &self,
        mut preferences: UserPreferences,
    ) -> Result<(), BackendError> {
        crate::sync_dictation_hotkey_legacy_fields(&mut preferences);
        crate::reject_hotkey_collisions(&preferences).map_err(|message| {
            BackendError::new(crate::BackendErrorCode::InvalidArgument, message)
        })?;
        self.set_preferences(preferences)
    }

    #[cfg(test)]
    pub(crate) fn set_preferences_preserving_style(
        &self,
        preferences: UserPreferences,
    ) -> Result<(), BackendError> {
        self.preferences
            .set_preserving_current_style_preferences(preferences)?;
        self.hotkey
            .lock()
            .expect("hotkey interpreter lock poisoned")
            .reset();
        self.publish_preferences_changed();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_preferences_preserving_style_validated(
        &self,
        mut preferences: UserPreferences,
    ) -> Result<(), BackendError> {
        crate::sync_dictation_hotkey_legacy_fields(&mut preferences);
        crate::reject_hotkey_collisions(&preferences).map_err(|message| {
            BackendError::new(crate::BackendErrorCode::InvalidArgument, message)
        })?;
        self.set_preferences_preserving_style(preferences)
    }

    pub fn update_settings<R: crate::SettingsRuntime + ?Sized>(
        &self,
        mut preferences: UserPreferences,
        options: crate::SettingsUpdateOptions,
        runtime: &R,
    ) -> Result<crate::SettingsUpdateOutcome, BackendError> {
        let _configuration = self.claim_service_configuration()?;
        self.ensure_runtime_ready()?;
        let _write_guard = self
            .settings_write_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(expected) = options.expected_preferences_revision {
            let actual = self.preferences_revision.load(Ordering::Acquire);
            if actual != expected {
                return Err(BackendError {
                    code: BackendErrorCode::Busy,
                    message: "settings changed since the submitted document was read".into(),
                    retryable: true,
                    details: Some(serde_json::json!({
                        "expectedPreferencesRevision": expected,
                        "actualPreferencesRevision": actual,
                    })),
                });
            }
        }
        // Product restrictions must apply before shortcut validation/collision
        // reconciliation, including documents submitted by older frontends.
        self.preferences.project_for_host(&mut preferences);
        preferences.vocabulary_learning_settings =
            preferences.vocabulary_learning_settings.normalized();
        let mut previous = self.preferences.get();
        preferences.capsule_display_mode_v2 =
            if preferences.capsule_display_mode != previous.capsule_display_mode {
                Some(preferences.capsule_display_mode)
            } else {
                preferences
                    .capsule_display_mode_v2
                    .or(previous.capsule_display_mode_v2)
            };
        crate::sync_dictation_hotkey_legacy_fields(&mut previous);
        crate::sync_dictation_hotkey_legacy_fields(&mut preferences);
        // The splash marker may only advance via take_splash_playback: when a
        // whole-document submit (old frontend, or a request that hasn't read
        // the marker back) omits the field, serde's default would write the
        // empty string and replay the splash PV on next launch. Always keep
        // the on-disk current value here.
        preferences.splash_seen_version = previous.splash_seen_version.clone();
        if options.preserve_current_style {
            preferences.preserve_style_preferences_from(&previous);
        }
        sync_style_pack_preferences(&mut preferences, &self.style_packs.list()?);

        let reconciled_hotkey_count = match crate::reject_hotkey_collisions(&preferences) {
            Ok(()) => 0,
            Err(message)
                if options.collision_policy == crate::SettingsCollisionPolicy::Reconcile =>
            {
                let adjusted = crate::reconcile_hotkey_collisions(&mut preferences, &previous);
                crate::reject_hotkey_collisions(&preferences).map_err(|leftover| {
                    BackendError::new(
                        BackendErrorCode::InvalidArgument,
                        format!(
                            "{message}; reconciled {adjusted} shortcuts but validation still failed: {leftover}"
                        ),
                    )
                })?;
                adjusted
            }
            Err(message) => {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    message,
                ));
            }
        };

        let voice_activation_config = crate::voice_activation::VoiceActivationConfig {
            enabled: preferences.voice_activation_enabled,
            wake_enabled: preferences.voice_activation_wake_enabled,
            finish_enabled: preferences.voice_activation_finish_enabled,
            wake_phrase: preferences.voice_activation_wake_phrase.clone(),
            finish_phrase: preferences.voice_activation_finish_phrase.clone(),
            timeout_enabled: preferences.voice_activation_timeout_enabled,
            timeout_seconds: preferences.voice_activation_timeout_seconds,
            microphone_device_name: (!preferences.microphone_device_name.trim().is_empty())
                .then(|| preferences.microphone_device_name.clone()),
            activation_generation: 0,
        };
        voice_activation_config.normalized().map_err(|error| {
            BackendError::new(
                BackendErrorCode::InvalidArgument,
                format!("invalid voice activation settings: {error}"),
            )
        })?;

        let effects = crate::SettingsEffectPlan::between(&previous, &preferences);
        let mut receipt = match runtime.prepare(&effects) {
            Ok(receipt) => receipt,
            Err(failure) => {
                let compensation = runtime.restore(&effects, &failure.receipt).err();
                return Err(settings_transaction_error(
                    failure.error,
                    compensation.into_iter().collect(),
                ));
            }
        };

        if let Err(failure) = runtime.commit(&effects, &mut receipt) {
            for effect in failure.receipt.applied {
                if !receipt.applied.contains(&effect) {
                    receipt.applied.push(effect);
                }
            }
            let compensation_errors = runtime
                .restore(&effects, &receipt)
                .err()
                .into_iter()
                .collect();
            return Err(settings_transaction_error(
                failure.error,
                compensation_errors,
            ));
        }

        if let Err(error) = self.preferences.set(preferences.clone()) {
            let compensation = runtime.restore(&effects, &receipt).err();
            return Err(settings_transaction_error(
                error,
                compensation.into_iter().collect(),
            ));
        }

        if effects.hotkeys.is_some() {
            self.hotkey
                .lock()
                .expect("hotkey interpreter lock poisoned")
                .reset();
        }

        if (previous.vocabulary_learning_enabled && !preferences.vocabulary_learning_enabled)
            || previous.vocabulary_learning_settings != preferences.vocabulary_learning_settings
        {
            self.disarm_edit_observation();
            self.dismiss_pending_corrections();
        }
        if previous.testing_features_enabled && !preferences.testing_features_enabled {
            // Capture the old owners while settings admission is still locked.
            // A later opt-in must not let cleanup cancel a replacement task.
            let cancellation = self
                .less_computer_active_session()
                .map(|session_id| self.less_computer_cancellation(session_id));
            self.deps.services.less_computer.dismiss();
            let cancel_test = self.deps.services.coding_agent.cancel_test();
            self.deps.task_spawner.spawn(Box::pin(async move {
                let _ = cancel_test.await;
                if let Some(cancellation) = cancellation {
                    let _ = cancellation.await;
                }
            }));
        }
        self.publish_preferences_changed();
        Ok(crate::SettingsUpdateOutcome {
            preferences,
            reconciled_hotkey_count,
            effects,
        })
    }

    fn publish_preferences_changed(&self) {
        let revision = self.preferences_revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.events.publish(
            None,
            BackendEventKind::PreferencesChanged(PreferencesChange { revision }),
        );
    }

    pub fn list_style_packs(&self, active_id: &str) -> Result<Vec<StylePack>, BackendError> {
        self.style_packs.list_with_active(active_id)
    }

    /// Return settings-page prompt diagnostics assembled by Core. The DTO is
    /// owned and safe for any host to render; hosts must not duplicate prompt
    /// composition or hotword filtering.
    pub fn preview_style_pack_runtime(
        &self,
        style_pack: &StylePack,
    ) -> crate::style_packs::StylePackRuntimeDiagnostics {
        let preferences = self.get_preferences();
        let hotwords = self.enabled_vocabulary_phrases();
        crate::style_packs::build_style_pack_runtime_diagnostics(style_pack, &preferences, hotwords)
    }

    /// Persist the microphone selected by a host-owned menu or device picker.
    ///
    /// This focused use-case keeps callers away from whole-document writes and
    /// shares the settings write gate with validated settings transactions.
    pub fn select_microphone_device(&self, device_name: String) -> Result<(), BackendError> {
        let _write_guard = self
            .settings_write_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut preferences = self.preferences.get();
        preferences.microphone_device_name = device_name;
        self.preferences.set(preferences)?;
        self.publish_preferences_changed();
        Ok(())
    }

    /// Select the previous enabled style pack in the stable store order.
    ///
    /// Returns `None` when cycling is not meaningful (zero or one enabled pack).
    /// Window feedback and tray refresh remain host responsibilities.
    pub fn activate_previous_style_pack(&self) -> Result<Option<StylePack>, BackendError> {
        let _write_guard = self
            .settings_write_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut preferences = self.preferences.get();
        let packs = self
            .style_packs
            .list_with_active(&preferences.active_style_pack_id)?;
        let enabled = packs
            .into_iter()
            .filter(|pack| pack.enabled)
            .collect::<Vec<_>>();
        if enabled.len() <= 1 {
            return Ok(None);
        }
        let current_index = enabled
            .iter()
            .position(|pack| pack.id == preferences.active_style_pack_id)
            .unwrap_or(0);
        let next_index = if current_index == 0 {
            enabled.len() - 1
        } else {
            current_index - 1
        };
        let mut selected = enabled[next_index].clone();
        preferences.active_style_pack_id = selected.id.clone();
        sync_style_pack_preferences(&mut preferences, &enabled);
        self.preferences.set(preferences)?;
        self.publish_preferences_changed();
        selected.active = true;
        Ok(Some(selected))
    }

    pub fn get_style_pack(&self, id: &str) -> Result<StylePack, BackendError> {
        self.style_packs.get(id)
    }

    pub fn get_active_style_pack(&self, active_id: &str) -> Result<StylePack, BackendError> {
        self.style_packs.get_or_default_active(active_id)
    }

    pub fn activate_style_pack(&self, id: &str) -> Result<StylePack, BackendError> {
        let mut pack = self.style_packs.get(id)?;
        if !pack.enabled {
            pack = self.style_packs.set_enabled(id, true)?;
        }
        let mut preferences = self.preferences.get();
        preferences.active_style_pack_id = id.to_string();
        sync_style_pack_preferences(&mut preferences, &self.style_packs.list()?);
        self.preferences.set(preferences)?;
        self.publish_preferences_changed();
        self.publish_style_packs_changed();
        pack.active = true;
        Ok(pack)
    }

    pub fn create_style_pack(&self, pack: StylePack) -> Result<StylePack, BackendError> {
        let pack = self.style_packs.create(pack)?;
        self.sync_preferences_after_style_pack_change()?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    pub fn update_style_pack(&self, pack: StylePack) -> Result<StylePack, BackendError> {
        let pack = self.style_packs.update(pack)?;
        self.sync_preferences_after_style_pack_change()?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    /// Field-only CAS: no activation, creation, or preferences writes.
    pub fn save_voice_prompt(
        &self,
        id: &str,
        prompt: &str,
        expected_prompt: &str,
        expected_updated_at: Option<&str>,
    ) -> Result<StylePack, BackendError> {
        let pack = self.style_packs.update_voice_prompt(
            id,
            prompt,
            expected_prompt,
            expected_updated_at,
        )?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    pub fn set_style_pack_icon(
        &self,
        id: &str,
        png: Option<&[u8]>,
    ) -> Result<StylePack, BackendError> {
        let pack = self.style_packs.update_icon(id, png)?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    pub fn read_style_pack_icon(&self, id: &str) -> Result<Option<String>, BackendError> {
        self.style_packs.icon_data_url(id)
    }

    pub fn set_style_pack_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<StylePack, BackendError> {
        let pack = self.style_packs.set_enabled(id, enabled)?;
        self.sync_preferences_after_style_pack_change()?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    pub fn set_style_pack_origin(
        &self,
        id: &str,
        origin_pack_id: Option<String>,
        origin_author_login: Option<String>,
    ) -> Result<StylePack, BackendError> {
        let pack = self
            .style_packs
            .set_origin(id, origin_pack_id, origin_author_login)?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    pub fn reset_builtin_style_pack(&self, id: &str) -> Result<StylePack, BackendError> {
        let pack = self.style_packs.reset_builtin(id)?;
        self.sync_preferences_after_style_pack_change()?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    pub fn remove_style_pack(
        &self,
        id: &str,
    ) -> Result<crate::StylePackRemovalOutcome, BackendError> {
        let _write_guard = self
            .settings_write_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous = self.preferences.get();
        self.style_packs.remove_imported(id)?;
        let mut preferences = previous.clone();
        preferences
            .style_pack_hotkeys
            .retain(|entry| entry.pack_id != id);
        if preferences.active_style_pack_id == id {
            preferences.active_style_pack_id = crate::style_packs::default_active_style_pack_id();
        }
        sync_style_pack_preferences(&mut preferences, &self.style_packs.list()?);
        let effects = crate::SettingsEffectPlan::between(&previous, &preferences);
        self.preferences.set(preferences)?;
        self.publish_preferences_changed();
        self.sync_preferences_after_style_pack_change()?;
        self.publish_style_packs_changed();
        Ok(crate::StylePackRemovalOutcome { effects })
    }

    pub fn import_style_pack_bytes(&self, bytes: &[u8]) -> Result<StylePack, BackendError> {
        let pack = self.style_packs.import_from_zip_bytes(bytes)?;
        self.sync_preferences_after_style_pack_change()?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    pub fn import_style_pack_path(
        &self,
        path: &std::path::Path,
    ) -> Result<StylePack, BackendError> {
        let pack = self.style_packs.import_from_zip(path)?;
        self.sync_preferences_after_style_pack_change()?;
        self.publish_style_packs_changed();
        Ok(pack)
    }

    pub fn export_style_pack_bytes(&self, id: &str) -> Result<Vec<u8>, BackendError> {
        self.style_packs.export_zip_bytes(id)
    }

    pub fn export_style_pack_path(
        &self,
        id: &str,
        path: &std::path::Path,
    ) -> Result<(), BackendError> {
        self.style_packs.export_to_zip(id, path)
    }

    fn sync_preferences_after_style_pack_change(&self) -> Result<(), BackendError> {
        let mut preferences = self.preferences.get();
        if sync_style_pack_preferences(&mut preferences, &self.style_packs.list()?) {
            self.preferences.set(preferences)?;
            self.publish_preferences_changed();
        }
        Ok(())
    }

    fn publish_style_packs_changed(&self) {
        let revision = self.style_pack_revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.events.publish(
            None,
            BackendEventKind::StylePacksChanged(StylePackChange { revision }),
        );
    }

    pub fn temporary_results(&self) -> Vec<DictationSession> {
        self.temporary_results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .list()
    }
    pub fn pending_temporary_result_count(&self) -> usize {
        self.temporary_results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_count()
    }
    pub fn dismiss_temporary_result(&self, id: &str) {
        self.discard_recovery_source(id);
        self.temporary_results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dismiss(id);
        self.publish_history_changed();
    }

    pub fn list_history(&self) -> Result<Vec<DictationSession>, BackendError> {
        self.history.list()
    }

    pub fn recent_history_within_minutes(
        &self,
        minutes: u32,
    ) -> Result<Vec<DictationSession>, BackendError> {
        self.history.recent_within_minutes(minutes)
    }

    pub fn list_activity(&self) -> Result<Vec<ActivityDay>, BackendError> {
        self.activity.snapshot()
    }

    pub fn record_activity(
        &self,
        date: &str,
        chars: u64,
        duration_ms: u64,
    ) -> Result<(), BackendError> {
        self.activity.bump(date, chars, duration_ms)?;
        self.publish_history_changed();
        Ok(())
    }

    pub fn append_history(
        &self,
        session: DictationSession,
        retention_days: u32,
        max_entries: Option<u32>,
    ) -> Result<(), BackendError> {
        if !self.preferences.get().save_dictation_history {
            let has_text =
                !session.final_text.trim().is_empty() || !session.raw_transcript.trim().is_empty();
            let retained = self
                .temporary_results
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .keep(session);
            if has_text && !retained {
                return Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "待复制结果已满，无法加入新结果。",
                ));
            }
            self.publish_history_changed();
            return Ok(());
        }
        self.history
            .append_with_retention(session, retention_days, max_entries)?;
        self.publish_history_changed();
        Ok(())
    }

    pub fn upsert_history(
        &self,
        session: DictationSession,
        retention_days: u32,
        max_entries: Option<u32>,
    ) -> Result<(), BackendError> {
        if !self.preferences.get().save_dictation_history {
            let has_text =
                !session.final_text.trim().is_empty() || !session.raw_transcript.trim().is_empty();
            let retained = self
                .temporary_results
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .keep(session);
            if has_text && !retained {
                return Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "待复制结果已满，无法加入新结果。",
                ));
            }
            self.publish_history_changed();
            return Ok(());
        }
        self.history
            .upsert_with_retention(session, retention_days, max_entries)?;
        self.publish_history_changed();
        Ok(())
    }

    pub fn delete_history(&self, id: &str) -> Result<(), BackendError> {
        self.discard_recovery_source(id);
        self.history.delete(id)?;
        self.publish_history_changed();
        Ok(())
    }

    pub fn update_history_entry(&self, session: DictationSession) -> Result<bool, BackendError> {
        let updated = self.history.update_entry(session)?;
        if updated {
            self.publish_history_changed();
        }
        Ok(updated)
    }

    pub fn apply_history_repolish(
        &self,
        session_id: &str,
        text: String,
        style_pack_id: Option<String>,
    ) -> Result<DictationSession, BackendError> {
        if text.trim().is_empty() {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "repolish text is empty",
            ));
        }
        let mut entry = self
            .list_history()?
            .into_iter()
            .find(|entry| entry.id == session_id)
            .ok_or_else(|| {
                BackendError::new(BackendErrorCode::InvalidArgument, "history entry not found")
            })?;
        if entry.source != HistorySource::QuickNote {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "only quick-note history can apply repolish results",
            ));
        }
        entry.final_text = text;
        entry.error_code = None;
        if style_pack_id.is_some() {
            entry.style_pack_id = style_pack_id;
        }
        if !self.update_history_entry(entry.clone())? {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "history entry not found",
            ));
        }
        Ok(entry)
    }

    pub fn apply_history_retranscription(
        &self,
        session_id: &str,
        text: String,
        asr_call_label: &crate::auxiliary::AsrCallLabel,
        asr_ms: u64,
    ) -> Result<DictationSession, BackendError> {
        // The host supplies only bytes and the measured provider result. All
        // record attribution/mutation stays here so Tauri and future hosts
        // cannot retain different meanings for a successful retranscription.
        if text.trim().is_empty() {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "retranscription text is empty",
            ));
        }
        let mut entry = self
            .list_history()?
            .into_iter()
            .find(|entry| entry.id == session_id)
            .ok_or_else(|| {
                BackendError::new(BackendErrorCode::InvalidArgument, "history entry not found")
            })?;
        if entry.source != HistorySource::QuickNote
            && entry.error_code.as_deref() != Some("recording")
            && !matches!(
                entry.error_code.as_deref(),
                Some("transcribeFailed" | "emptyTranscript")
            )
        {
            return Err(BackendError::new(
                BackendErrorCode::InvalidState,
                "history entry is not a failed transcription",
            ));
        }
        entry.raw_transcript = text.clone();
        entry.final_text = text;
        entry.error_code = None;
        entry.asr_provider = Some(asr_call_label.provider.clone());
        entry.asr_model = asr_call_label.model.clone();
        entry.asr_ms = Some(asr_ms);
        entry.llm_provider = None;
        entry.llm_model = None;
        entry.polish_ms = None;
        if !self.update_history_entry(entry.clone())? {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "history entry not found",
            ));
        }
        Ok(entry)
    }

    pub fn clear_history(&self) -> Result<(), BackendError> {
        self.clear_recoveries();
        self.history.clear()?;
        self.temporary_results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.publish_history_changed();
        Ok(())
    }

    fn publish_history_changed(&self) {
        let revision = self.history_revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.events.publish(
            None,
            BackendEventKind::HistoryChanged(HistoryChange { revision }),
        );
    }

    pub fn merge_vocabulary_txt(
        &self,
        text: &str,
    ) -> Result<crate::vocabulary::VocabularyImportResult, BackendError> {
        let result = self.vocabulary.merge_txt(text)?;
        if result.added > 0 {
            self.publish_vocabulary_changed();
        }
        Ok(result)
    }

    pub fn list_vocabulary(&self) -> Result<Vec<DictionaryEntry>, BackendError> {
        self.vocabulary.list()
    }

    pub fn get_vocabulary_entry(&self, id: &str) -> Result<Option<DictionaryEntry>, BackendError> {
        self.vocabulary.get(id)
    }

    /// Return enabled vocabulary phrases in persisted order. Hosts reuse this
    /// owned projection instead of duplicating the filtering rule.
    pub fn enabled_vocabulary_phrases(&self) -> Vec<String> {
        self.list_vocabulary()
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.phrase)
            .collect()
    }

    /// Return enabled vocabulary phrases in the Core ASR priority order.
    pub fn asr_vocabulary_phrases(&self) -> Vec<String> {
        let entries = self
            .list_vocabulary()
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| entry.enabled)
            .collect();
        crate::vocabulary::prioritize_vocabulary_for_asr(entries)
    }

    /// Return the instance-local correction suggestions awaiting a user
    /// decision. The returned value is owned and safe to render on any host.
    pub fn pending_corrections(&self) -> Vec<PendingCorrection> {
        let mut pending = self
            .pending_corrections
            .lock()
            .expect("pending correction lock poisoned");
        pending.retain(|item| item.expires_at_ms > chrono::Utc::now().timestamp_millis());
        pending.clone()
    }

    /// Queue one observed manual correction. Duplicate pairs are ignored and
    /// the oldest item is dropped when the bounded card capacity is reached.
    pub fn queue_pending_correction(
        &self,
        pattern: String,
        replacement: String,
    ) -> Result<Option<PendingCorrection>, BackendError> {
        queue_pending_correction_state(
            &self.pending_corrections,
            &self.events,
            pattern,
            replacement,
            None,
            self.get_preferences()
                .vocabulary_learning_settings
                .suggestion_seconds,
        )
    }

    fn disarm_edit_observation(&self) {
        self.edit_observation_generation
            .fetch_add(1, Ordering::AcqRel);
        self.deps.services.edit_observation.disarm();
    }

    fn arm_edit_observation(
        &self, session_id: SessionId, enabled: bool, insert_outcome: Option<InsertOutcome>, typed_text: &str,
    ) {
        self.arm_owned_edit_observation(session_id, enabled, insert_outcome, typed_text, false);
    }

    fn arm_recovery_edit_observation(
        &self, session_id: SessionId, enabled: bool, insert_outcome: Option<InsertOutcome>, typed_text: &str,
    ) {
        self.arm_owned_edit_observation(session_id, enabled, insert_outcome, typed_text, true);
    }

    fn arm_owned_edit_observation(
        &self, session_id: SessionId, enabled: bool, insert_outcome: Option<InsertOutcome>, typed_text: &str,
        recovery_owner: bool,
    ) {
        // Privacy changes are not a frozen dictation option. Serialize this
        // native registration with settings updates so a mid-session opt-out
        // cannot be undone by an older dictation completing afterwards.
        let _settings_guard = self
            .settings_write_gate
            .lock()
            .expect("settings write gate poisoned");
        // Native settings can hold this gate while A completes, is cancelled,
        // and B starts. Recheck ownership after the wait, before disarming or
        // reading any document for an obsolete completion.
        {
            let state = self.state.read().expect("backend state lock poisoned");
            if recovery_owner {
                if !self.recovery_attempt_active(session_id) { return; }
            } else if state.dictation.session_id != Some(session_id)
                || state.dictation.phase != DictationPhase::Completed {
                return;
            }
        }
        self.disarm_edit_observation();
        if !enabled
            || !self.get_preferences().vocabulary_learning_enabled
            || !matches!(insert_outcome, Some(InsertOutcome::Inserted))
            || typed_text.trim().is_empty()
        {
            return;
        }
        let expected_generation = self.edit_observation_generation.load(Ordering::Acquire);
        let sink = Arc::new(CoreEditObservationSink {
            session_id,
            vocabulary: Arc::clone(&self.vocabulary),
            vocabulary_revision: Arc::clone(&self.vocabulary_revision),
            settings_write_gate: Arc::clone(&self.settings_write_gate),
            settings: self
                .get_preferences()
                .vocabulary_learning_settings
                .normalized(),
            expected_generation,
            generation: Arc::clone(&self.edit_observation_generation),
            typed_text: typed_text.to_string(),
            pending: Arc::clone(&self.pending_corrections),
            events: Arc::clone(&self.events),
        });
        if let Err(error) = self
            .deps
            .services
            .edit_observation
            .arm(typed_text.to_string(), sink)
        {
            log::warn!("failed to arm edit observation: {error}");
        }
        if self.edit_observation_generation.load(Ordering::Acquire) != expected_generation {
            // A new start may disarm during the synchronous Host call. Another
            // completion cannot arm while this settings guard is held, so only
            // the obsolete registration is removed; preserve B's generation.
            self.deps.services.edit_observation.disarm();
        }
    }

    /// Accept one suggestion and atomically remove it only after the shared
    /// vocabulary mutation succeeds. Repeated or stale ids are idempotent.
    pub fn accept_pending_correction(
        &self,
        id: &str,
    ) -> Result<Option<PendingCorrection>, BackendError> {
        let (suggestion, added, snapshot) = {
            let mut pending = self
                .pending_corrections
                .lock()
                .expect("pending correction lock poisoned");
            let Some(index) = pending.iter().position(|item| item.id == id) else {
                return Ok(None);
            };
            let suggestion = pending[index].clone();
            if suggestion.expires_at_ms <= chrono::Utc::now().timestamp_millis() {
                pending.remove(index);
                self.events.publish(
                    None,
                    BackendEventKind::VocabularySuggestionsChanged(pending.clone()),
                );
                return Ok(None);
            }
            let added = self.vocabulary.add_if_absent(
                suggestion.replacement.clone(),
                Some(LEARNED_VOCAB_NOTE.to_string()),
            )?;
            pending.remove(index);
            (suggestion, added.is_some(), pending.clone())
        };
        if added {
            self.publish_vocabulary_changed();
        }
        self.events.publish(
            None,
            BackendEventKind::VocabularySuggestionsChanged(snapshot),
        );
        Ok(Some(suggestion))
    }

    /// Reject one suggestion without creating a hidden deny-list.
    pub fn reject_pending_correction(&self, id: &str) -> bool {
        let snapshot = {
            let mut pending = self
                .pending_corrections
                .lock()
                .expect("pending correction lock poisoned");
            let Some(index) = pending.iter().position(|item| item.id == id) else {
                return false;
            };
            pending.remove(index);
            pending.clone()
        };
        self.events.publish(
            None,
            BackendEventKind::VocabularySuggestionsChanged(snapshot),
        );
        true
    }

    /// Dismiss the complete card. Empty dismissals are idempotent and do not
    /// publish redundant events.
    pub fn dismiss_pending_corrections(&self) {
        let changed = {
            let mut pending = self
                .pending_corrections
                .lock()
                .expect("pending correction lock poisoned");
            if pending.is_empty() {
                false
            } else {
                pending.clear();
                true
            }
        };
        if changed {
            self.events.publish(
                None,
                BackendEventKind::VocabularySuggestionsChanged(Vec::new()),
            );
        }
    }

    /// Explicit user-confirmed vocabulary collection from an in-app editor.
    /// This path intentionally does not require permission to read other apps.
    pub fn add_learned_vocabulary(
        &self,
        phrase: String,
    ) -> Result<Option<DictionaryEntry>, BackendError> {
        let phrase = phrase.trim();
        if phrase.is_empty() || phrase.chars().count() > 64 || phrase.chars().any(char::is_control)
        {
            return Err(BackendError::new(
                BackendErrorCode::InvalidArgument,
                "enter a word or phrase of 1–64 characters",
            ));
        }
        self.add_vocabulary_if_absent(phrase.to_owned(), Some(LEARNED_VOCAB_NOTE.to_owned()))
    }

    pub fn add_vocabulary(
        &self,
        phrase: String,
        note: Option<String>,
    ) -> Result<DictionaryEntry, BackendError> {
        let entry = self.vocabulary.add(phrase, note)?;
        self.publish_vocabulary_changed();
        Ok(entry)
    }

    pub fn add_vocabulary_if_absent(
        &self,
        phrase: String,
        note: Option<String>,
    ) -> Result<Option<DictionaryEntry>, BackendError> {
        let entry = self.vocabulary.add_if_absent(phrase, note)?;
        if entry.is_some() {
            self.publish_vocabulary_changed();
        }
        Ok(entry)
    }

    pub fn record_vocabulary_hits(&self, text: &str) -> Result<u64, BackendError> {
        let hits = self.vocabulary.record_hits(text)?;
        if hits > 0 {
            self.publish_vocabulary_changed();
        }
        Ok(hits)
    }

    pub fn remove_vocabulary(&self, id: &str) -> Result<(), BackendError> {
        self.vocabulary.remove(id)?;
        self.publish_vocabulary_changed();
        Ok(())
    }

    pub fn set_vocabulary_enabled(&self, id: &str, enabled: bool) -> Result<(), BackendError> {
        self.vocabulary.set_enabled(id, enabled)?;
        self.publish_vocabulary_changed();
        Ok(())
    }

    pub fn update_vocabulary_phrase(&self, id: &str, phrase: String) -> Result<(), BackendError> {
        self.vocabulary.update_phrase(id, phrase)?;
        self.publish_vocabulary_changed();
        Ok(())
    }

    pub fn list_correction_rules(&self) -> Result<Vec<CorrectionRule>, BackendError> {
        self.correction_rules.list()
    }

    pub fn add_correction_rule(
        &self,
        pattern: String,
        replacement: String,
    ) -> Result<CorrectionRule, BackendError> {
        let rule = self.correction_rules.add(pattern, replacement)?;
        self.publish_vocabulary_changed();
        Ok(rule)
    }

    pub fn remove_correction_rule(&self, id: &str) -> Result<(), BackendError> {
        self.correction_rules.remove(id)?;
        self.publish_vocabulary_changed();
        Ok(())
    }

    pub fn set_correction_rule_enabled(&self, id: &str, enabled: bool) -> Result<(), BackendError> {
        self.correction_rules.set_enabled(id, enabled)?;
        self.publish_vocabulary_changed();
        Ok(())
    }

    pub fn list_vocabulary_presets(&self) -> Result<VocabPresetStore, BackendError> {
        crate::vocabulary::list_vocab_presets(&self.config.data_dir)
    }

    pub fn save_vocabulary_presets(&self, store: &VocabPresetStore) -> Result<(), BackendError> {
        crate::vocabulary::save_vocab_presets(&self.config.data_dir, store)?;
        self.publish_vocabulary_changed();
        Ok(())
    }

    fn publish_vocabulary_changed(&self) {
        let revision = self.vocabulary_revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.events.publish(
            None,
            BackendEventKind::VocabularyChanged(VocabularyChange { revision }),
        );
    }

    pub async fn start_dictation(&self) -> Result<SessionId, BackendError> {
        self.start_dictation_with_options(DictationStartOptions::default())
            .await
    }

    pub async fn start_external_dictation(&self) -> Result<SessionId, BackendError> {
        self.start_external_dictation_with_options(DictationStartOptions::default())
            .await
    }

    pub async fn start_external_dictation_with_options(
        &self,
        mut options: DictationStartOptions,
    ) -> Result<SessionId, BackendError> {
        options.audio_source = DictationAudioSource::External;
        self.start_dictation_with_options(options).await
    }

    pub fn feed_external_pcm(&self, session_id: SessionId, pcm: &[u8]) -> Result<(), BackendError> {
        {
            let state = self.state.read().expect("backend state lock poisoned");
            ensure_running(&state)?;
            if state.dictation.session_id != Some(session_id) {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "external PCM targets an inactive dictation session",
                ));
            }
            if !matches!(
                state.dictation.phase,
                DictationPhase::Starting | DictationPhase::Recording
            ) {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "external PCM is only accepted while recording",
                ));
            }
            if state
                .dictation_context
                .as_ref()
                .is_none_or(|context| context.audio_source != DictationAudioSource::External)
            {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "active dictation session does not use external audio",
                ));
            }
        }
        self.deps.dictation_engine.feed_audio(session_id, pcm)
    }

    fn reserve_dictation_session(
        &self,
        insert_text: bool,
        output_target: DictationOutputTarget,
        capture_key: Option<PendingAudioCaptureKey>,
    ) -> Result<DictationReservation, BackendError> {
        if self
            .temporary_results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .full()
        {
            return Err(BackendError::new(
                BackendErrorCode::Busy,
                "已有 3 条待复制结果，请在菜单栏或历史页复制并清除至少一项，再开始录音。",
            ));
        }
        {
            let state = self.state.read().expect("backend state lock poisoned");
            ensure_running(&state)?;
            if state.dictation.session_id.is_some() {
                return Err(BackendError::new(
                    BackendErrorCode::Busy,
                    "a dictation session is already active",
                ));
            }
        }
        let session_id = SessionId::new();
        self.voice_sessions.acquire(
            session_id,
            crate::voice_session::VoiceSessionKind::Dictation,
        )?;
        let starting_resources = self.voice_sessions.hold_resources(session_id)?;
        // The host chooses a bound target or a target-independent recording
        // environment. Final-only hosts must not require an editor at startup.
        let (inserter, host_context) = if insert_text {
            match self.deps.text_inserter.prepare_recording() {
                Some(captured) => (captured.inserter, captured.host_context),
                None => (
                    Arc::clone(&self.deps.text_inserter),
                    Arc::clone(&self.deps.services.host_context),
                ),
            }
        } else {
            (
                Arc::clone(&self.deps.text_inserter),
                Arc::clone(&self.deps.services.host_context),
            )
        };
        self.disarm_edit_observation();
        // Context capture can await AX, a keyring, or another host service.
        // Publish ownership before that first await so Esc/stop see Starting
        // instead of an invisible lease which would begin recording later.
        {
            let mut state = self.state.write().expect("backend state lock poisoned");
            if let Err(error) = ensure_running(&state) {
                self.voice_sessions.release(session_id);
                return Err(error);
            }
            state.dictation = DictationStateSnapshot {
                phase: DictationPhase::Starting,
                session_id: Some(session_id),
                ..DictationStateSnapshot::default()
            };
            state.dictation_start_output_target = Some(output_target);
            state.dictation_translation_requested = None;
            state.dictation_destination_changed = false;
            state.dictation_stop_claim = None;
            state.dictation_start_insert_text = insert_text;
            self.events.publish(
                Some(session_id),
                BackendEventKind::DictationStateChanged(state.dictation.clone()),
            );
            self.phase_changed.notify_waiters();
        }
        let capture_generation = capture_key.map(|key| match key {
            PendingAudioCaptureKey::Hotkey(generation)
            | PendingAudioCaptureKey::VoiceActivation(generation) => generation,
        });
        let pending_capture = capture_key.and_then(|key| self.take_pending_audio_capture(key));
        let capture_generation = pending_capture
            .as_ref()
            .map(|_| capture_generation.expect("capture key was checked"));
        Ok(DictationReservation {
            session_id,
            resources: starting_resources,
            inserter,
            capture_generation,
            pending_capture,
            host_context,
        })
    }

    pub async fn start_dictation_with_options(
        &self,
        options: DictationStartOptions,
    ) -> Result<SessionId, BackendError> {
        let reservation =
            self.reserve_dictation_session(options.insert_text, options.output_target, None)?;
        self.start_reserved_dictation(reservation, options).await
    }

    async fn start_reserved_dictation(
        &self,
        reservation: DictationReservation,
        options: DictationStartOptions,
    ) -> Result<SessionId, BackendError> {
        let DictationReservation {
            session_id,
            resources: starting_resources,
            inserter,
            capture_generation,
            mut pending_capture,
            host_context,
        } = reservation;
        if options.output_target == DictationOutputTarget::CloudNote {
            if let Err(error) = self.set_dictation_cloud_note(session_id, true) {
                self.schedule_pending_audio_capture_discard(pending_capture.take());
                self.reset_dictation_session(session_id);
                return Err(error);
            }
        }
        let context = match self
            .capture_dictation_context_with_host(
                &options,
                DictationContextPurpose::Dictation,
                host_context.as_ref(),
            )
            .await
        {
            Ok(context) => Arc::new(context),
            Err(error) => {
                self.schedule_pending_audio_capture_discard(pending_capture.take());
                self.mark_dictation_failed(session_id, &error);
                self.reset_dictation_session(session_id);
                return Err(error);
            }
        };
        let activation = self
            .voice_activation_session
            .lock()
            .expect("voice activation session lock poisoned")
            .as_ref()
            .filter(|session| session.session_id == session_id)
            .cloned();
        let context = if let Some(activation) = activation {
            let mut context = (*context).clone();
            context.voice_activation = Some(activation.commands);
            if let Some(timeout) = activation.timeout {
                let timeout_ms = timeout.as_millis() as u64;
                context.recording.silence_after_ms = Some(
                    context
                        .recording
                        .silence_after_ms
                        .map_or(timeout_ms, |general| general.min(timeout_ms)),
                );
            }
            Arc::new(context)
        } else {
            context
        };
        let context = {
            let mut state = self.state.write().expect("backend state lock poisoned");
            if let Err(error) = ensure_running(&state) {
                self.schedule_pending_audio_capture_discard(pending_capture.take());
                self.voice_sessions.release(session_id);
                return Err(error);
            }
            if state.dictation.session_id != Some(session_id)
                || state.dictation.phase != DictationPhase::Starting
            {
                self.schedule_pending_audio_capture_discard(pending_capture.take());
                self.voice_sessions.release(session_id);
                return Err(BackendError::new(
                    BackendErrorCode::Cancelled,
                    "dictation was cancelled while capturing its context",
                ));
            }
            let context = match state.dictation_translation_requested {
                Some(requested) => Arc::new(context.with_translation_requested(requested)),
                None => context,
            };
            state.silence_monitor = context.recording.silence_after_ms.map(|silence_ms| {
                let started_at = std::time::Instant::now();
                SilenceMonitor {
                    session_id,
                    started_at,
                    detector: if context.voice_activation.is_some() {
                        crate::silence_auto_stop::SilenceAutoStop::after_speech(
                            std::time::Duration::from_millis(silence_ms),
                            started_at,
                        )
                    } else {
                        crate::silence_auto_stop::SilenceAutoStop::new(
                            std::time::Duration::from_millis(silence_ms),
                            started_at,
                        )
                    },
                }
            });
            let context = match state.dictation_start_output_target {
                Some(target) => Arc::new(context.with_output_target(target)),
                None => context,
            };
            let context = Arc::new(context.with_capture_generation(capture_generation));
            state.dictation.translation_active = context.polish.translation_active;
            state.dictation_context = Some(Arc::clone(&context));
            state.dictation_start_output_target = None;
            context
        };

        // 一次听写的起点。日志从「按下热键」到第一条识别结果之间原本是空白，
        // 于是「按了没反应」与「录上了但没识别」在日志里长得一样。
        log::info!(
            "[dictation] start session_id={} target={:?} asr={} insert={} translate={} silence_after_ms={:?}",
            session_id,
            context.output_target,
            context.asr.provider_type,
            context.insertion.enabled,
            context.polish.translation_active,
            context.recording.silence_after_ms,
        );
        if let Err(error) = self
            .deps
            .host_actions
            .request(HostAction::ShowDictationFeedback)
        {
            self.schedule_pending_audio_capture_discard(pending_capture.take());
            self.mark_dictation_failed(session_id, &error);
            self.reset_dictation_session(session_id);
            return Err(error);
        }
        if context.insertion.enabled {
            let insertion_context = Arc::clone(&context);
            let task_spawner = Arc::clone(&self.deps.task_spawner);
            let resources = Arc::clone(&starting_resources);
            let preparing: futures_util::future::BoxFuture<
                'static,
                Result<Arc<ActiveTextInsertion>, BackendError>,
            > = Box::pin(async move {
                let platform = inserter
                    .begin(session_id, Arc::clone(&insertion_context))
                    .await?;
                Ok(ActiveTextInsertion::new(
                    session_id,
                    platform,
                    &insertion_context,
                    task_spawner,
                    resources,
                ))
            });
            let preparation = futures_util::FutureExt::shared(preparing);
            {
                // Publish preparation while ownership is still checked under
                // the same state lock cancellation uses. No native effect is
                // polled before its cancellable registry entry exists.
                let state = self.state.read().expect("backend state lock poisoned");
                if let Err(error) = ensure_active_session(&state, session_id) {
                    drop(state);
                    self.schedule_pending_audio_capture_discard(pending_capture.take());
                    return Err(error);
                }
                self.text_insertions
                    .lock()
                    .expect("text insertion registry lock poisoned")
                    .insert(session_id, preparation.clone());
            }
            let prepared = preparation.await;
            let still_active = self
                .state
                .read()
                .expect("backend state lock poisoned")
                .dictation
                .session_id
                == Some(session_id);
            if !still_active {
                let cleanup_result = self.cancel_text_insertion(session_id).await;
                self.schedule_pending_audio_capture_discard(pending_capture.take());
                return match cleanup_result {
                    Ok(()) => Err(BackendError::new(
                        BackendErrorCode::Cancelled,
                        "dictation session was cancelled while insertion was starting",
                    )),
                    Err(error) => Err(error),
                };
            }
            match prepared {
                Ok(_) => {}
                Err(error) => {
                    self.text_insertions
                        .lock()
                        .expect("text insertion registry lock poisoned")
                        .remove(&session_id);
                    self.mark_dictation_failed(session_id, &error);
                    // A rejected preflight did not start audio or recognition.
                    // Keep its Starting failure event, without inventing an
                    // empty "recorded, then failed to insert" history item.
                    if !error.is_recording_not_started() {
                        self.persist_failed_dictation(
                            &context,
                            session_id,
                            "insertFailed",
                            String::new(),
                            String::new(),
                            None,
                            None,
                            None,
                            None,
                            None,
                            false,
                            None,
                            None,
                        );
                    }
                    let _ = self.hide_dictation_feedback(session_id);
                    self.schedule_pending_audio_capture_discard(pending_capture.take());
                    self.reset_dictation_session(session_id);
                    return Err(error);
                }
            }
        }
        if context.output_target != DictationOutputTarget::ForegroundApp {
            if let Err(error) = self.persist_recording_started_if_starting(&context, session_id) {
                self.schedule_pending_audio_capture_discard(pending_capture.take());
                return Err(error);
            }
        }
        let engine = Arc::clone(&self.deps.dictation_engine);
        let engine_context = Arc::clone(&context);
        let progress = self.engine_progress_sink();
        let resources = Arc::clone(&starting_resources);
        // Recorder startup can own a blocking native operation even when the
        // start caller disappears. Keep its hold in the executor, and perform
        // late cancellation here rather than relying on that caller to resume.
        let starting = own_voice_effect(
            &self.deps.task_spawner,
            Box::pin(async move {
                let _resources = resources;
                if _resources.cancel.is_cancelled() {
                    if let Some(capture) = pending_capture.take() {
                        let _ = capture.discard().await;
                    }
                    return Err(VoiceCaptureLifecycle::cancelled_error());
                }
                let result = match pending_capture.take() {
                    Some(capture) => {
                        engine
                            .start_with_audio_capture(session_id, engine_context, progress, capture)
                            .await
                    }
                    None => engine.start(session_id, engine_context, progress).await,
                };
                if _resources.cancel.is_cancelled() {
                    let _ = engine.cancel(session_id).await;
                    return Err(VoiceCaptureLifecycle::cancelled_error());
                }
                result
            }),
        );
        if let Err(error) = starting.await {
            if error.code != BackendErrorCode::Cancelled {
                self.mark_dictation_failed(session_id, &error);
                self.persist_failed_dictation(
                    &context,
                    session_id,
                    "transcribeFailed",
                    String::new(),
                    String::new(),
                    None,
                    None,
                    None,
                    None,
                    None,
                    false,
                    None,
                    None,
                );
            } else {
                self.reconcile_aborted_recording_draft(session_id, &context);
            }
            let _ = self.cancel_session_adapters(session_id).await;
            let _ = self.hide_dictation_feedback(session_id);
            self.reset_dictation_session(session_id);
            return Err(error);
        }
        let started = {
            let mut state = self.state.write().expect("backend state lock poisoned");
            if state.dictation.session_id == Some(session_id)
                && state.dictation.phase == DictationPhase::Starting
            {
                state.dictation.phase = DictationPhase::Recording;
                self.events.publish(
                    Some(session_id),
                    BackendEventKind::DictationStateChanged(state.dictation.clone()),
                );
                self.phase_changed.notify_waiters();
                true
            } else {
                false
            }
        };
        if !started {
            let _ = self.cancel_session_adapters(session_id).await;
            self.reconcile_aborted_recording_draft(session_id, &context);
            self.cleanup_cloud_note(session_id, true)?;
            return Err(BackendError::new(
                BackendErrorCode::Cancelled,
                "dictation session was cancelled while the engine was starting",
            ));
        }
        Ok(session_id)
    }

    pub async fn stop_dictation(&self) -> Result<DictationResult, BackendError> {
        self.stop_dictation_session_with_options(None, DictationStopOptions::default(), None)
            .await
    }

    pub async fn stop_dictation_with_options(
        &self,
        options: DictationStopOptions,
    ) -> Result<DictationResult, BackendError> {
        self.stop_dictation_session_with_options(None, options, None)
            .await
    }

    pub async fn stop_dictation_session(
        &self,
        session_id: SessionId,
    ) -> Result<DictationResult, BackendError> {
        self.stop_dictation_session_with_options(
            Some(session_id),
            DictationStopOptions::default(),
            None,
        )
        .await
    }

    /// Preserve the recorded question while releasing Dictation before QA takes over.
    pub async fn stop_dictation_for_qa(
        &self,
        session_id: SessionId,
    ) -> Result<DictationResult, BackendError> {
        self.stop_dictation_session_with_options(
            Some(session_id),
            DictationStopOptions::default(),
            Some(DictationOutputTarget::Qa),
        )
        .await
    }

    pub async fn stop_dictation_session_with_options(
        &self,
        expected_session_id: Option<SessionId>,
        options: DictationStopOptions,
        output_target: Option<DictationOutputTarget>,
    ) -> Result<DictationResult, BackendError> {
        let (session_id, capture_final_target, processing_budget) = {
            let mut state = self.state.write().expect("backend state lock poisoned");
            ensure_running(&state)?;
            let session_id = state.dictation.session_id.ok_or_else(|| BackendError::new(
                BackendErrorCode::InvalidState, "no active dictation session"))?;
            if expected_session_id.is_some_and(|expected| expected != session_id) {
                return Err(BackendError::new(BackendErrorCode::InvalidState, "dictation stop targets a different session"));
            }
            if !matches!(state.dictation.phase, DictationPhase::Starting | DictationPhase::Recording)
                || state.dictation_stop_claim.is_some() {
                return Err(BackendError::new(BackendErrorCode::Busy, "dictation session is already being finalized"));
            }
            let context = state.dictation_context.as_ref();
            let original_target = context.map(|context| context.output_target)
                .or(state.dictation_start_output_target).unwrap_or(DictationOutputTarget::ForegroundApp);
            let final_target = output_target.unwrap_or_else(|| match options.quick_note {
                Some(true) => DictationOutputTarget::QuickNote,
                Some(false) if original_target != DictationOutputTarget::CloudNote => DictationOutputTarget::ForegroundApp,
                None if original_target == DictationOutputTarget::Undecided => DictationOutputTarget::ForegroundApp,
                _ => original_target,
            });
            let capture = final_target == DictationOutputTarget::ForegroundApp
                && context.map_or(state.dictation_start_insert_text, |context| context.insertion.enabled);
            let budget = context.map_or(std::time::Duration::from_secs(30), |context| {
                crate::provider_rules::dictation_processing_timeout(&context.asr.provider_type, state.dictation.elapsed_ms)
            });
            state.dictation_stop_claim = Some(session_id);
            (session_id, capture, budget)
        };
        let binding_in_progress = Arc::new(AtomicBool::new(true));
        let mut abort_guard = StopRequestAbortGuard { backend: self, session_id, armed: true, rebound: true,
            binding_in_progress: binding_in_progress.clone() };
        let stop_resources = self.voice_sessions.hold_resources(session_id)?;
        let early_stop = self.deps.dictation_engine.stop_recording(session_id);
        let early_stop = own_voice_effect(&self.deps.task_spawner, Box::pin(async move {
            let _resources = stop_resources;
            tokio::select! {
                result = early_stop => result,
                _ = _resources.cancel.cancelled() => Err(VoiceCaptureLifecycle::cancelled_error()),
            }
        }));
        // Native capture is synchronous and may block briefly. Never hold the
        // state lock: cancellation must remain able to revoke this session.
        let commit_target_capture = capture_final_target
            .then(|| self.deps.text_inserter.commit_target_capture(session_id)).flatten();
        let stop_target = if capture_final_target {
            self.deps.text_inserter.capture_target_at_stop(session_id)
        } else { StopTargetCapture::KeepExisting };
        abort_guard.rebound = !matches!(&stop_target, StopTargetCapture::KeepExisting)
            || commit_target_capture.is_some();
        {
            let state = self.state.read().expect("backend state lock poisoned");
            ensure_active_session(&state, session_id)?;
            if state.dictation_stop_claim != Some(session_id) {
                return Err(VoiceCaptureLifecycle::cancelled_error());
            }
        }
        let processing_deadline = tokio::time::Instant::now() + processing_budget;
        let bound_session = Some(session_id);
        let stopping = self.stop_dictation_before_deadline(
            bound_session,
            options,
            output_target,
            processing_deadline,
            stop_target,
            commit_target_capture,
            early_stop,
            binding_in_progress,
        );
        let result = match tokio::time::timeout_at(processing_deadline, stopping).await {
            Ok(result) => result,
            Err(_) => {
                let error = BackendError::new(
                    BackendErrorCode::Provider,
                    "处理超过本次时限，已停止；请重试。",
                );
                if let Some(session_id) = bound_session {
                    let recovery = {
                        let state = self.state.read().expect("backend state lock poisoned");
                        (state.dictation.session_id == Some(session_id)).then(|| {
                            (
                                state.dictation_context.clone(),
                                state
                                    .transcripts
                                    .get(&session_id)
                                    .map(|transcript| transcript.text().to_owned())
                                    .unwrap_or_default(),
                            )
                        })
                    };
                    if let Some((context, raw)) = recovery {
                        self.mark_dictation_failed(session_id, &error);
                        if let Some(context) = context {
                            self.persist_failed_dictation(
                                &context,
                                session_id,
                                "transcribeFailed",
                                raw.clone(),
                                raw,
                                None,
                                None,
                                None,
                                None,
                                None,
                                false,
                                None,
                                None,
                            );
                        }
                        // Cancellation is owned independently of this bounded wait.
                        // Native resource holds remain Busy until actual cleanup ends.
                        let cleanup = self.cancel_session_adapters(session_id);
                        let _ =
                            tokio::time::timeout(std::time::Duration::from_millis(500), cleanup)
                                .await;
                        let _ = self.hide_dictation_feedback(session_id);
                        self.reset_dictation_session(session_id);
                    }
                }
                Err(error)
            }
        };
        // Any early error which still owns this binding must run its cleanup.
        // Normal terminal branches already reset the matching session, so the
        // guard is a no-op there; it can never reset a successor.
        abort_guard.armed = result.is_err();
        result
    }

    async fn stop_dictation_before_deadline(
        &self,
        mut expected_session_id: Option<SessionId>,
        options: DictationStopOptions,
        output_target: Option<DictationOutputTarget>,
        processing_deadline: tokio::time::Instant,
        stop_target: StopTargetCapture,
        mut commit_target_capture: Option<CommitTargetCapture>,
        early_stop: futures_util::future::BoxFuture<'static, Result<bool, BackendError>>,
        binding_in_progress: Arc<AtomicBool>,
    ) -> Result<DictationResult, BackendError> {
        // Stop errors are retained by the engine for finish/recovery. A failed
        // context read must never keep the microphone running.
        let _ = early_stop.await;
        let (session_id, mut context, mut context_changed) = loop {
            // Register before inspecting the phase so a Starting -> Recording
            // transition cannot be lost between the state read and await.
            let changed = self.phase_changed.notified();
            let ready = {
                let mut state = self.state.write().expect("backend state lock poisoned");
                ensure_running(&state)?;
                let session_id = state.dictation.session_id.ok_or_else(|| {
                    BackendError::new(
                        BackendErrorCode::InvalidState,
                        "no active dictation session",
                    )
                })?;
                // A caller without an explicit ID means "stop this session",
                // not "stop whichever session exists after Starting wakes".
                // Bind under the state lock before the first await: cancelling
                // A and starting B must never retarget A's queued stop to B.
                if *expected_session_id.get_or_insert(session_id) != session_id {
                    return Err(BackendError::new(
                        BackendErrorCode::InvalidState,
                        "dictation stop targets a different session",
                    ));
                }
                match state.dictation.phase {
                    DictationPhase::Starting => None,
                    DictationPhase::Recording => {
                        let captured = state.dictation_context.clone().ok_or_else(|| {
                            BackendError::new(
                                BackendErrorCode::Internal,
                                "active dictation session has no captured context",
                            )
                        })?;
                        let target = output_target.unwrap_or_else(|| match options.quick_note {
                            Some(true) => DictationOutputTarget::QuickNote,
                            Some(false)
                                if captured.output_target != DictationOutputTarget::CloudNote =>
                            {
                                DictationOutputTarget::ForegroundApp
                            }
                            None if captured.output_target == DictationOutputTarget::Undecided => {
                                DictationOutputTarget::ForegroundApp
                            }
                            None | Some(false) => captured.output_target,
                        });
                        let targeted = captured.with_output_target(target);
                        let context = match options.translation_requested {
                            Some(requested) => {
                                Arc::new(targeted.with_translation_requested(requested))
                            }
                            None => Arc::new(targeted),
                        };
                        let context = match options.raw_requested {
                            Some(true) => Arc::new(context.with_raw_requested(true)),
                            _ => context,
                        };
                        let context_changed =
                            std::mem::take(&mut state.dictation_destination_changed)
                                || state.dictation_translation_requested.take().is_some()
                                || state.dictation_context.as_ref().is_some_and(|previous| {
                                    previous.polish.translation_active
                                        != context.polish.translation_active
                                        || previous.polish.mode != context.polish.mode
                                        || previous.polish.style_system_prompt
                                            != context.polish.style_system_prompt
                                        || previous.output_target != context.output_target
                                });
                        state.dictation_context = Some(Arc::clone(&context));
                        state.dictation.translation_active = context.polish.translation_active;
                        state.dictation.phase = DictationPhase::Transcribing;
                        self.events.publish(
                            Some(session_id),
                            BackendEventKind::DictationStateChanged(state.dictation.clone()),
                        );
                        self.phase_changed.notify_waiters();
                        Some((session_id, context, context_changed))
                    }
                    _ => {
                        return Err(BackendError::new(
                            BackendErrorCode::Busy,
                            "dictation session is already being finalized",
                        ));
                    }
                }
            };
            if let Some(session) = ready {
                break session;
            }
            let session_id = expected_session_id.expect("stop is bound to an active session");
            let resources = self.voice_sessions.hold_resources(session_id)?;
            let engine = Arc::clone(&self.deps.dictation_engine);
            let state = Arc::clone(&self.state);
            let phase_changed = Arc::clone(&self.phase_changed);
            own_voice_effect(
                &self.deps.task_spawner,
                Box::pin(async move {
                    let _resources = resources;
                    loop {
                        let changed = phase_changed.notified();
                        let stopped = tokio::select! {
                            stopped = engine.stop_recording(session_id) => stopped,
                            _ = _resources.cancel.cancelled() => return Ok(()),
                        };
                        match stopped {
                            Ok(false) => {}
                            // finish() reports cached stop errors without discarding recovery audio.
                            Ok(true) | Err(_) => return Ok(()),
                        }
                        {
                            let state = state.read().expect("backend state lock poisoned");
                            if state.dictation.session_id != Some(session_id)
                                || state.dictation.phase != DictationPhase::Starting
                            {
                                return Ok(());
                            }
                        }
                        tokio::select! {
                            _ = changed => {}
                            _ = _resources.cancel.cancelled() => return Ok(()),
                        }
                    }
                }),
            )
            .await?;
            changed.await;
        };

        let mut prior_insertion_cleanup_error = None;
        if context.insertion.enabled && !matches!(&stop_target, StopTargetCapture::KeepExisting) {
            // Revocation of the old destination is unconditional. Failure to
            // bind the stop target is deferred until the transcript is safe.
            let old_cleanup = self.cancel_text_insertion(session_id).await;
            prior_insertion_cleanup_error = old_cleanup.as_ref().err().cloned();
            {
                let state = self.state.read().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
            }
            context = Arc::new(context.with_stop_host_context(None));
            let (inserter, binding_error) = match stop_target {
                StopTargetCapture::Captured(captured) => {
                    let include_cursor = context.stop_cursor_context_enabled
                        && self.preferences.get().cursor_context_enabled;
                    let mut host = captured.host_context.capture(include_cursor).await.ok();
                    if !self.preferences.get().cursor_context_enabled {
                        if let Some(host) = host.as_mut() { host.cursor_context = None; }
                    }
                    context = Arc::new(context.with_stop_host_context(host));
                    (Some(captured.inserter), old_cleanup.err())
                }
                StopTargetCapture::Unavailable(error) => (None, Some(error)),
                StopTargetCapture::KeepExisting => unreachable!(),
            };
            let insertion_context = Arc::clone(&context);
            let spawner = Arc::clone(&self.deps.task_spawner);
            let resources = self.voice_sessions.hold_resources(session_id)?;
            let preparing = Box::pin(async move {
                if let Some(error) = binding_error { return Err(error); }
                let platform = inserter.expect("captured target has an inserter")
                    .begin(session_id, Arc::clone(&insertion_context)).await?;
                Ok(ActiveTextInsertion::new(session_id, platform, &insertion_context, spawner, resources))
            }) as futures_util::future::BoxFuture<'static, Result<Arc<ActiveTextInsertion>, BackendError>>;
            let preparation = futures_util::FutureExt::shared(preparing);
            {
                let mut state = self.state.write().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                state.dictation_context = Some(Arc::clone(&context));
                self.text_insertions.lock().expect("text insertion registry lock poisoned")
                    .insert(session_id, preparation.clone());
            }
            // Register before polling native effects so cancellation owns them.
            let _ = preparation.await;
            {
                let mut state = self.state.write().expect("backend state lock poisoned");
                ensure_active_session(&state, session_id)?;
                if !self.preferences.get().cursor_context_enabled {
                    let mut cleared = (*context).clone();
                    cleared.polish.cursor_context = None;
                    context = Arc::new(cleared);
                }
                state.dictation_context = Some(Arc::clone(&context));
            }
            context_changed = true;
        }

        // Android's undecided capture prepared a non-streaming insertion
        // resource so an ordinary tap can still finish normally. A quick-note
        // gesture changes the target at the stop boundary, so cancel that
        // unused foreground insertion before the engine finalizes.
        if !context.insertion.enabled {
            let _ = self.cancel_text_insertion(session_id).await;
        }

        if context_changed {
            if let Err(error) = self
                .deps
                .dictation_engine
                .update_context(session_id, Arc::clone(&context))
                .await
            {
                self.mark_dictation_failed(session_id, &error);
                self.persist_failed_dictation(
                    &context,
                    session_id,
                    "polishFailed",
                    String::new(),
                    String::new(),
                    None,
                    None,
                    None,
                    None,
                    None,
                    false,
                    None,
                    None,
                );
                let _ = self.cancel_session_adapters(session_id).await;
                let _ = self.hide_dictation_feedback(session_id);
                self.reset_dictation_session(session_id);
                self.cleanup_voice_activation_after_dictation(session_id)
                    .await;
                return Err(error);
            }
        }

        // Only hosts that paste once may defer their final destination. Other
        // output modes and already-visible compositions keep their old contract.
        if context.output_target != DictationOutputTarget::ForegroundApp
            || context.insertion.streaming || context.insertion.composition_input
            || context.polish.selection_input || context.polish.edit_plan_input
        {
            commit_target_capture = None;
        }
        binding_in_progress.store(commit_target_capture.is_some(), Ordering::Release);
        let progress = self.engine_progress_sink();
        let resources = self.voice_sessions.hold_resources(session_id)?;
        let finishing = self.deps.dictation_engine.finish(session_id, progress);
        // finish() has taken the recorder out of the engine's registry. Cancel
        // can no longer join that stop through engine.cancel(), so its original
        // owner must retain the shared lease even without a text insertion.
        let mut engine_result = match own_voice_effect(
            &self.deps.task_spawner,
            Box::pin(async move {
                if resources.cancel.is_cancelled() {
                    return Ok(Err(crate::ports::EngineFailure::from(
                        VoiceCaptureLifecycle::cancelled_error(),
                    )));
                }
                let result = match tokio::time::timeout_at(processing_deadline, finishing).await {
                    Ok(result) => result,
                    Err(_) => Err(crate::ports::EngineFailure::from(BackendError::new(
                        BackendErrorCode::Provider,
                        "处理超过本次时限，已停止；请重试。",
                    ))),
                };
                Ok(if resources.cancel.is_cancelled() {
                    Err(crate::ports::EngineFailure::from(
                        VoiceCaptureLifecycle::cancelled_error(),
                    ))
                } else {
                    result
                })
            }),
        )
        .await
        .map_err(crate::ports::EngineFailure::from)
        .and_then(std::convert::identity)
        {
            Ok(result) => result,
            Err(failure) => {
                let asr_call_label = failure.asr_call_label.clone();
                let llm_call_label = failure.llm_call_label.clone();
                let error = failure.error;
                if error.code != BackendErrorCode::Cancelled {
                    self.mark_dictation_failed(session_id, &error);
                    let raw_text = failure
                        .raw_text
                        .filter(|text| !text.trim().is_empty())
                        .unwrap_or_else(|| {
                            self.state
                                .read()
                                .expect("backend state lock poisoned")
                                .transcripts
                                .get(&session_id)
                                .map(|transcript| transcript.text().to_owned())
                                .unwrap_or_default()
                        });
                    let (error_code, final_text, llm_used) = match failure.stage {
                        EngineFailureStage::Transcribing => {
                            ("transcribeFailed", String::new(), false)
                        }
                        EngineFailureStage::Polishing => ("polishFailed", raw_text.clone(), true),
                    };
                    self.persist_failed_dictation(
                        &context,
                        session_id,
                        error_code,
                        raw_text,
                        final_text,
                        None,
                        failure.duration_ms,
                        failure.asr_ms,
                        failure.polish_ms,
                        failure.has_audio_recording,
                        llm_used,
                        asr_call_label,
                        llm_call_label,
                    );
                }
                // A failed finish can leave provider/recorder state in the engine.
                // Close both adapters before releasing this session's voice lease.
                let _ = self.cancel_session_adapters(session_id).await;
                let _ = self.hide_dictation_feedback(session_id);
                self.reset_dictation_session(session_id);
                self.cleanup_voice_activation_after_dictation(session_id)
                    .await;
                return Err(error);
            }
        };

        if context.pipeline_mode == crate::shared_types::PipelineMode::Multimodal {
            if let Some(commands) = context.voice_activation.as_ref() {
                engine_result.raw_text = commands.clean(&engine_result.raw_text);
                engine_result.polished_text = commands.clean(&engine_result.polished_text);
                if let Some(text) = engine_result.asr_transcript.as_mut() {
                    *text = commands.clean(text);
                }
            }
        }

        if context.output_target == DictationOutputTarget::CloudNote && engine_result.polish_failed
        {
            let error =
                BackendError::new(BackendErrorCode::Provider, "cloud note polishing failed");
            self.mark_dictation_failed(session_id, &error);
            let _ = self.hide_dictation_feedback(session_id);
            self.reset_dictation_session(session_id);
            self.cleanup_voice_activation_after_dictation(session_id)
                .await;
            self.cleanup_cloud_note(session_id, true)?;
            return Err(error);
        }

        if engine_result.raw_text.trim().is_empty() {
            let error = BackendError::new(
                BackendErrorCode::Provider,
                "transcription provider returned an empty transcript",
            );
            self.mark_dictation_failed(session_id, &error);
            self.persist_failed_dictation(
                &context,
                session_id,
                "emptyTranscript",
                engine_result.raw_text.clone(),
                String::new(),
                None,
                Some(engine_result.duration_ms),
                engine_result.asr_ms,
                None,
                engine_result.has_audio_recording,
                false,
                engine_result.asr_call_label.clone(),
                engine_result.llm_call_label.clone(),
            );
            let _ = self.cancel_text_insertion(session_id).await;
            let _ = self.hide_dictation_feedback(session_id);
            self.reset_dictation_session(session_id);
            self.cleanup_voice_activation_after_dictation(session_id)
                .await;
            return Err(error);
        }

        engine_result.polished_text = crate::streaming_insert::apply_chinese_script_preference(
            &engine_result.polished_text,
            context.polish.chinese_script_preference,
        );
        // Rules belong to the session snapshot, never to settings changed during recognition.
        let correction_rules = context.correction_rules.clone();
        let streamed_text_is_visible = self
            .text_insertions
            .lock()
            .expect("text insertion registry lock poisoned")
            .get(&session_id)
            .and_then(|preparation| preparation.peek())
            .and_then(|result| result.as_ref().ok())
            .is_some_and(|insertion| insertion.has_written_text());
        if !correction_rules.is_empty() && !streamed_text_is_visible {
            engine_result.polished_text =
                apply_correction_rules(&engine_result.polished_text, &correction_rules);
        }

        // Cancellation may happen while ASR/LLM work is in flight. Never
        // insert a result after the session has been cancelled or replaced.
        let cancelled_before_insertion = {
            let state = self.state.read().expect("backend state lock poisoned");
            state.dictation.session_id != Some(session_id)
                || !matches!(
                    state.dictation.phase,
                    DictationPhase::Transcribing | DictationPhase::Polishing
                )
        };
        if cancelled_before_insertion {
            self.cleanup_voice_activation_after_dictation(session_id)
                .await;
            return Err(BackendError::new(
                BackendErrorCode::Cancelled,
                "dictation session was cancelled before insertion",
            ));
        }

        {
            let mut state = self.state.write().expect("backend state lock poisoned");
            ensure_active_session(&state, session_id)?;
            state.dictation.phase = if context.insertion.enabled {
                DictationPhase::Inserting
            } else {
                DictationPhase::Completed
            };
            self.events.publish(
                Some(session_id),
                BackendEventKind::DictationStateChanged(state.dictation.clone()),
            );
            self.phase_changed.notify_waiters();
        }

        let insert_outcome = if context.insertion.enabled {
            log::info!(
                "[insert-diagnostics] session_id={} phase=finalizing raw_chars={} raw_hash={} final_chars={} final_hash={} polish_failed={}",
                session_id,
                engine_result.raw_text.chars().count(),
                crate::output_cleaning::privacy_text_hash(&engine_result.raw_text),
                engine_result.polished_text.chars().count(),
                crate::output_cleaning::privacy_text_hash(&engine_result.polished_text),
                engine_result.polish_failed,
            );
            let insertion_result = async {
                if let Some(capture) = commit_target_capture.take() {
                    if let Some(error) = prior_insertion_cleanup_error.take() { return Err(error); }
                    self.rebind_text_insertion_for_commit(session_id, &mut context, capture).await?;
                }
                // From this point ActiveTextInsertion owns the final native
                // effect. No later focus sample can redirect this write.
                binding_in_progress.store(false, Ordering::Release);
                self.finish_text_insertion(session_id, engine_result.polished_text.clone()).await
            }.await;
            match insertion_result {
                Ok(outcome) => Some(outcome),
                Err(error) => {
                    if error.code == BackendErrorCode::Cancelled
                        || self.ensure_inserting_session(session_id).is_err()
                    {
                        if self.ensure_inserting_session(session_id).is_ok() {
                            let _ = self.cancel_session_adapters(session_id).await;
                            let _ = self.hide_dictation_feedback(session_id);
                            self.reset_dictation_session(session_id);
                        }
                        self.cleanup_voice_activation_after_dictation(session_id).await;
                        return Err(VoiceCaptureLifecycle::cancelled_error());
                    }
                    self.mark_dictation_failed(session_id, &error);
                    self.persist_failed_dictation(
                        &context,
                        session_id,
                        if error.code == BackendErrorCode::OutcomeUnknown { "outcomeUnknown" } else { "insertFailed" },
                        engine_result.raw_text.clone(),
                        engine_result.polished_text.clone(),
                        engine_result.polish_source.clone(),
                        Some(engine_result.duration_ms),
                        engine_result.asr_ms,
                        engine_result.polish_ms,
                        engine_result.has_audio_recording,
                        context.uses_llm_polisher()
                            && !context.skips_polish_for_short_text(&engine_result.raw_text),
                        engine_result.asr_call_label.clone(),
                        engine_result.llm_call_label.clone(),
                    );
                    let _ = self.cancel_text_insertion(session_id).await;
                    let _ = self.hide_dictation_feedback(session_id);
                    self.reset_dictation_session(session_id);
                    self.cleanup_voice_activation_after_dictation(session_id)
                        .await;
                    return Err(error);
                }
            }
        } else {
            None
        };
        if let Some(outcome) = insert_outcome {
            log::info!(
                "[insert-diagnostics] session_id={} phase=completed outcome={:?}",
                session_id,
                outcome,
            );
        }
        let result = DictationResult {
            session_id,
            raw_text: engine_result.raw_text.clone(),
            polished_text: engine_result.polished_text.clone(),
            polish_source: engine_result.polish_source.clone(),
            duration_ms: engine_result.duration_ms,
            inserted: insert_outcome
                .map(InsertOutcome::into_status)
                .unwrap_or(crate::types::InsertStatus::NotRequested),
        };

        let session_replaced = {
            let mut state = self.state.write().expect("backend state lock poisoned");
            let replaced = state.dictation.session_id != Some(session_id)
                || state.dictation.phase
                    != if context.insertion.enabled {
                        DictationPhase::Inserting
                    } else {
                        DictationPhase::Completed
                    };
            if !replaced {
                state.dictation.phase = DictationPhase::Completed;
                state.dictation.message = Some(match insert_outcome {
                    Some(InsertOutcome::Inserted) => "inserted".to_string(),
                    Some(InsertOutcome::PasteSent) => "paste_sent".to_string(),
                    Some(InsertOutcome::CopiedFallback) => "copied_fallback".to_string(),
                    None => "insertion_not_requested".to_string(),
                });
                if matches!(insert_outcome, Some(InsertOutcome::CopiedFallback)) {
                    self.events.publish(
                        Some(session_id),
                        BackendEventKind::InsertFallback(crate::types::InsertFallbackPayload {
                            reason: "clipboard_fallback".to_string(),
                            copied_text: Some(engine_result.polished_text.clone()),
                        }),
                    );
                }
                self.events.publish(
                    Some(session_id),
                    BackendEventKind::DictationCompleted(result.clone()),
                );
                self.events.publish(
                    Some(session_id),
                    BackendEventKind::DictationStateChanged(state.dictation.clone()),
                );
                self.phase_changed.notify_waiters();
            }
            replaced
        };
        if session_replaced {
            self.cleanup_voice_activation_after_dictation(session_id)
                .await;
            return Err(BackendError::new(
                BackendErrorCode::Cancelled,
                "dictation session was replaced before completion",
            ));
        }
        self.arm_edit_observation(
            session_id,
            context.insertion.observe_edits,
            insert_outcome,
            &result.polished_text,
        );
        let host_result = self.hide_dictation_feedback(session_id);
        // Reuse the same identity-checked reset as failure/cancellation. A
        // delayed successful completion must not clear its successor's state,
        // transcript, silence detector or physical-hotkey generation.
        self.reset_dictation_session(session_id);
        self.cleanup_voice_activation_after_dictation(session_id)
            .await;
        self.persist_completed_dictation(&context, &result, insert_outcome, &engine_result);
        self.cleanup_cloud_note(session_id, true)?;
        host_result?;
        Ok(result)
    }

    fn history_source_for_context(context: &DictationContext) -> HistorySource {
        if context.output_target == DictationOutputTarget::QuickNote {
            HistorySource::QuickNote
        } else {
            HistorySource::Voice
        }
    }

    fn persist_recording_started(&self, context: &DictationContext, session_id: SessionId) {
        if context.output_target == DictationOutputTarget::CloudNote
            || self.is_cloud_note(session_id)
        {
            return;
        }
        let preferences = self.get_preferences();
        let front_app =
            crate::shared_types::split_front_app_opt(context.history_front_app());
        let pipeline_mode = match context.pipeline_mode {
            crate::shared_types::PipelineMode::Traditional => "traditional",
            crate::shared_types::PipelineMode::Multimodal => "multimodal",
        };
        let session = DictationSession {
            id: session_id.to_string(),
            created_at: self.clock.now_utc().to_rfc3339(),
            source: Self::history_source_for_context(context),
            raw_transcript: String::new(),
            asr_transcript: None,
            final_text: String::new(),
            mode: context.polish.mode,
            style_pack_id: Some(context.polish.style_pack_id.clone()),
            translation_active: context.polish.translation_active,
            polish_source: None,
            app_bundle_id: front_app.bundle_id,
            app_name: front_app.name,
            insert_status: HistoryInsertStatus::NotRequested,
            error_code: Some("recording".to_string()),
            duration_ms: None,
            dictionary_entry_count: None,
            has_audio_recording: Some(context.recording.archive_enabled),
            asr_provider: Some(context.asr.provider_id.clone()),
            asr_model: context.asr.model.clone(),
            llm_provider: None,
            llm_model: None,
            pipeline_mode: Some(pipeline_mode.to_string()),
            asr_ms: None,
            polish_ms: None,
        };
        if let Err(error) = self.upsert_history(
            session,
            preferences.history_retention_days,
            preferences.history_max_entries,
        ) {
            log::warn!("failed to persist recording-start history: {error}");
        }
    }

    fn persist_recording_started_if_starting(
        &self,
        context: &DictationContext,
        session_id: SessionId,
    ) -> Result<(), BackendError> {
        let state = self.state.write().expect("backend state lock poisoned");
        if state.dictation.session_id != Some(session_id)
            || state.dictation.phase != DictationPhase::Starting
        {
            return Err(BackendError::new(
                BackendErrorCode::Cancelled,
                "dictation session was cancelled before recording history was persisted",
            ));
        }
        // Keep the state write lock across the draft write. Cancellation also
        // needs this lock before it can update the same history row, so it
        // cannot overwrite a terminal result with a late recording draft.
        self.persist_recording_started(context, session_id);
        Ok(())
    }

    fn remove_recording_draft(&self, session_id: SessionId) {
        let id = session_id.to_string();
        if self
            .list_history()
            .ok()
            .and_then(|entries| entries.into_iter().find(|entry| entry.id == id))
            .is_some_and(|entry| entry.error_code.as_deref() == Some("recording"))
        {
            let _ = self.delete_history(&id);
        }
    }

    fn reconcile_aborted_recording_draft(&self, session_id: SessionId, context: &DictationContext) {
        // Quick Note cancellations must keep the provisional row (rewritten to
        // cancelled) so playback/export still work. A racing cancel_dictation may
        // already have done that rewrite; only touch still-provisional rows.
        if context.output_target == DictationOutputTarget::QuickNote {
            let id = session_id.to_string();
            if let Some(mut entry) = self
                .list_history()
                .ok()
                .and_then(|entries| entries.into_iter().find(|entry| entry.id == id))
            {
                if entry.error_code.as_deref() == Some("recording") {
                    entry.error_code = Some("cancelled".to_string());
                    entry.has_audio_recording = Some(true);
                    let _ = self.update_history_entry(entry);
                }
            }
            return;
        }
        self.remove_recording_draft(session_id);
    }

    fn history_created_at(&self, session_id: &str) -> String {
        self.list_history()
            .ok()
            .and_then(|entries| entries.into_iter().find(|entry| entry.id == session_id))
            .map(|entry| entry.created_at)
            .unwrap_or_else(|| self.clock.now_utc().to_rfc3339())
    }

    fn persist_completed_dictation(
        &self,
        context: &DictationContext,
        result: &DictationResult,
        insert_outcome: Option<InsertOutcome>,
        engine_result: &crate::ports::EngineResult,
    ) {
        if context.output_target == DictationOutputTarget::Qa
            || context.output_target == DictationOutputTarget::VoiceEdit
            || context.output_target == DictationOutputTarget::CloudNote
            || self.is_cloud_note(result.session_id)
        {
            self.remove_recording_draft(result.session_id);
            return;
        }
        let preferences = self.get_preferences();
        let dictionary_entry_count = match self.record_vocabulary_hits(&result.polished_text) {
            Ok(hits) => Some(hits.min(u32::MAX as u64) as u32),
            Err(error) => {
                log::warn!("failed to record vocabulary hits for completed dictation: {error}");
                None
            }
        };
        let front_app =
            crate::shared_types::split_front_app_opt(context.history_front_app());
        let insert_status = match insert_outcome {
            Some(InsertOutcome::Inserted) => HistoryInsertStatus::Inserted,
            Some(InsertOutcome::PasteSent) => HistoryInsertStatus::PasteSent,
            Some(InsertOutcome::CopiedFallback) => HistoryInsertStatus::CopiedFallback,
            None => HistoryInsertStatus::NotRequested,
        };
        let pipeline_mode = match context.pipeline_mode {
            crate::shared_types::PipelineMode::Traditional => "traditional",
            crate::shared_types::PipelineMode::Multimodal => "multimodal",
        };
        let llm_used = context.uses_llm_polisher()
            && !context.skips_polish_for_short_text(&engine_result.raw_text);
        let attribution = HistoryProviderAttribution::from_context(
            context,
            llm_used,
            engine_result.asr_ms,
            engine_result.polish_ms,
            engine_result.asr_call_label.as_ref(),
            engine_result.llm_call_label.as_ref(),
        );
        let session = DictationSession {
            id: result.session_id.to_string(),
            created_at: self.history_created_at(&result.session_id.to_string()),
            source: Self::history_source_for_context(context),
            raw_transcript: result.raw_text.clone(),
            asr_transcript: engine_result.asr_transcript.clone(),
            final_text: result.polished_text.clone(),
            mode: context.polish.mode,
            style_pack_id: Some(context.polish.style_pack_id.clone()),
            translation_active: context.polish.translation_active,
            polish_source: result.polish_source.clone(),
            app_bundle_id: front_app.bundle_id,
            app_name: front_app.name,
            insert_status,
            error_code: engine_result
                .polish_failed
                .then(|| "polishFailed".to_string()),
            duration_ms: Some(result.duration_ms),
            dictionary_entry_count,
            has_audio_recording: engine_result.has_audio_recording,
            asr_provider: attribution.asr_provider,
            asr_model: attribution.asr_model,
            llm_provider: attribution.llm_provider,
            llm_model: attribution.llm_model,
            pipeline_mode: Some(pipeline_mode.to_string()),
            asr_ms: attribution.asr_ms,
            polish_ms: attribution.polish_ms,
        };
        if matches!(insert_outcome, Some(InsertOutcome::Inserted)) || !context.insertion.enabled {
            self.discard_recovery_source(&result.session_id.to_string());
        } else {
            self.retain_recovery_failure(result.session_id, session.clone(), Arc::new(context.clone()));
        }
        if let Err(error) = self.upsert_history(
            session,
            preferences.history_retention_days,
            preferences.history_max_entries,
        ) {
            log::warn!("failed to persist completed dictation history: {error}");
        }
        if let Err(error) = self.record_activity(
            &self.clock.today_local().format("%Y-%m-%d").to_string(),
            result.polished_text.chars().count() as u64,
            result.duration_ms,
        ) {
            log::warn!("failed to persist completed dictation activity: {error}");
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_failed_dictation(
        &self,
        context: &DictationContext,
        session_id: SessionId,
        error_code: &str,
        raw_text: String,
        final_text: String,
        polish_source: Option<String>,
        duration_ms: Option<u64>,
        asr_ms: Option<u64>,
        polish_ms: Option<u64>,
        has_audio_recording: Option<bool>,
        llm_used: bool,
        asr_call_label: Option<crate::auxiliary::AsrCallLabel>,
        llm_call_label: Option<crate::polish::LlmCallLabel>,
    ) {
        if context.output_target == DictationOutputTarget::CloudNote
            || self.is_cloud_note(session_id)
        {
            return;
        }
        let preferences = self.get_preferences();
        let front_app =
            crate::shared_types::split_front_app_opt(context.history_front_app());
        let pipeline_mode = match context.pipeline_mode {
            crate::shared_types::PipelineMode::Traditional => "traditional",
            crate::shared_types::PipelineMode::Multimodal => "multimodal",
        };
        let attribution = HistoryProviderAttribution::from_context(
            context,
            llm_used,
            asr_ms,
            polish_ms,
            asr_call_label.as_ref(),
            llm_call_label.as_ref(),
        );
        let session = DictationSession {
            id: session_id.to_string(),
            created_at: self.history_created_at(&session_id.to_string()),
            source: Self::history_source_for_context(context),
            raw_transcript: raw_text.clone(),
            asr_transcript: Some(raw_text),
            final_text,
            mode: context.polish.mode,
            style_pack_id: Some(context.polish.style_pack_id.clone()),
            translation_active: context.polish.translation_active,
            polish_source,
            app_bundle_id: front_app.bundle_id,
            app_name: front_app.name,
            insert_status: if context.insertion.enabled {
                HistoryInsertStatus::Failed
            } else {
                HistoryInsertStatus::NotRequested
            },
            error_code: Some(error_code.to_string()),
            duration_ms,
            dictionary_entry_count: None,
            has_audio_recording,
            asr_provider: attribution.asr_provider,
            asr_model: attribution.asr_model,
            llm_provider: attribution.llm_provider,
            llm_model: attribution.llm_model,
            pipeline_mode: Some(pipeline_mode.to_string()),
            asr_ms: attribution.asr_ms,
            polish_ms: attribution.polish_ms,
        };
        self.retain_recovery_failure(session_id, session.clone(), Arc::new(context.clone()));
        if let Err(error) = self.upsert_history(
            session,
            preferences.history_retention_days,
            preferences.history_max_entries,
        ) {
            log::warn!("failed to persist dictation failure history: {error}");
        }
    }

    fn hide_dictation_feedback(&self, session_id: SessionId) -> Result<(), BackendError> {
        let state = self.state.read().expect("backend state lock poisoned");
        if state
            .dictation
            .session_id
            .is_some_and(|current| current != session_id)
        {
            return Ok(());
        }
        // Cancellation resets its snapshot before awaiting native cleanup, so
        // Idle still permits its Hide. Any live successor suppresses it. Keep
        // the check and synchronous Host enqueue under one read guard so the
        // successor's Show cannot overtake an old terminal action. All success,
        // failure, cancellation and shutdown exits share this same boundary.
        self.deps
            .host_actions
            .request(HostAction::HideDictationFeedback)
    }

    fn reset_dictation_session(&self, session_id: SessionId) {
        // Match modifier-grace dispatch's hotkey -> state lock order. Clearing
        // the physical generation must precede exposing Idle/releasing audio;
        // otherwise an accepted successor press can be erased by this terminal.
        let mut hotkey = self
            .hotkey
            .lock()
            .expect("hotkey interpreter lock poisoned");
        let mut state = self.state.write().expect("backend state lock poisoned");
        if state.dictation.session_id != Some(session_id) {
            return;
        }
        {
            let mut recovery = self.recovery.lock().unwrap();
            if recovery.records.get(&session_id).is_some_and(|record| record.entry.is_none()) {
                recovery.remove(session_id);
            }
        }
        state.dictation = DictationStateSnapshot::default();
        state.dictation_context = None;
        state.dictation_start_output_target = None;
        state.dictation_stop_claim = None;
        state.dictation_start_insert_text = false;
        state.silence_monitor = None;
        state.transcripts.remove(&session_id);
        state.recording_fault_cleanup = None;
        hotkey.terminal(std::time::Instant::now());
        self.phase_changed.notify_waiters();
        drop(state);
        if let Err(error) = self.cleanup_cloud_note(session_id, false) {
            log::warn!("{error}");
        }
        self.voice_sessions.release(session_id);
    }

    fn cancel_session_adapters(
        &self,
        session_id: SessionId,
    ) -> futures_util::future::BoxFuture<'static, Result<(), BackendError>> {
        let engine = Arc::clone(&self.deps.dictation_engine);
        let resources = self.voice_sessions.hold_resources(session_id).ok();
        let insertion = self.cancel_text_insertion(session_id);
        // Revoke startup before scheduling cleanup. A queued engine.start must
        // observe cancellation even when its original caller has disappeared.
        // The owned cleanup hold keeps Busy until native stop/restore settles.
        self.voice_sessions.release(session_id);
        own_voice_effect(
            &self.deps.task_spawner,
            Box::pin(async move {
                let _resources = resources;
                let engine_result = engine.cancel(session_id).await;
                let inserter_result = insertion.await;
                engine_result?;
                inserter_result
            }),
        )
    }

    fn ensure_inserting_session(&self, session_id: SessionId) -> Result<(), BackendError> {
        let state = self.state.read().expect("backend state lock poisoned");
        ensure_active_session(&state, session_id)?;
        if state.dictation.phase != DictationPhase::Inserting {
            return Err(VoiceCaptureLifecycle::cancelled_error());
        }
        Ok(())
    }

    async fn rebind_text_insertion_for_commit(
        &self,
        session_id: SessionId,
        context: &mut Arc<DictationContext>,
        capture: CommitTargetCapture,
    ) -> Result<(), BackendError> {
        self.ensure_inserting_session(session_id)?;
        let resources = self.voice_sessions.hold_resources(session_id)?;
        let previous = self
            .text_insertions
            .lock()
            .expect("text insertion registry lock poisoned")
            .get(&session_id)
            .cloned();
        if let Some(previous) = previous {
            let initialized = previous.await;
            self.ensure_inserting_session(session_id)?;
            if initialized
                .as_ref()
                .is_ok_and(|insertion| insertion.has_written_text())
            {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "cannot retarget text that is already visible",
                ));
            }
            let cleanup = self.cancel_text_insertion(session_id).await;
            self.ensure_inserting_session(session_id)?;
            // A failed begin produced no native resource. Its old target error
            // must not prevent a valid current caret. Real cleanup errors do.
            if initialized.is_ok() {
                cleanup?;
            }
        }

        // A failed current-target capture is not a delivery attempt to the
        // old stop-time app. Preserve unknown attribution until capture succeeds.
        *context = Arc::new(context.with_commit_front_app(None));
        let captured = capture();
        self.ensure_inserting_session(session_id)?;
        let captured = captured?;
        // Formatting has finished. Request only app metadata here, without
        // collecting or sending new LLM context. Native input guards still
        // retain their local baseline checks on the captured destination.
        let host = captured.host_context.capture(false).await;
        self.ensure_inserting_session(session_id)?;
        let front_app = host.ok().and_then(|capture| capture.front_app);
        *context = Arc::new(context.with_commit_front_app(front_app));
        let insertion_context = Arc::clone(context);
        let spawner = Arc::clone(&self.deps.task_spawner);
        let preparing = Box::pin(async move {
            if resources.cancel.is_cancelled() {
                return Err(VoiceCaptureLifecycle::cancelled_error());
            }
            let platform = captured
                .inserter
                .begin(session_id, Arc::clone(&insertion_context))
                .await?;
            if resources.cancel.is_cancelled() {
                platform.cancel().await?;
                return Err(VoiceCaptureLifecycle::cancelled_error());
            }
            Ok(ActiveTextInsertion::new(
                session_id,
                platform,
                &insertion_context,
                spawner,
                resources,
            ))
        })
            as futures_util::future::BoxFuture<
                'static,
                Result<Arc<ActiveTextInsertion>, BackendError>,
            >;
        let preparation = futures_util::FutureExt::shared(preparing);
        {
            let mut state = self.state.write().expect("backend state lock poisoned");
            ensure_active_session(&state, session_id)?;
            if state.dictation.phase != DictationPhase::Inserting {
                return Err(VoiceCaptureLifecycle::cancelled_error());
            }
            state.dictation_context = Some(Arc::clone(context));
            // Register before polling begin so cancellation and an abandoned
            // stop request own the same native cleanup and resource hold.
            self.text_insertions
                .lock()
                .expect("text insertion registry lock poisoned")
                .insert(session_id, preparation.clone());
        }
        let prepared = preparation.await;
        self.ensure_inserting_session(session_id)?;
        prepared?;
        Ok(())
    }

    async fn finish_text_insertion(
        &self,
        session_id: SessionId,
        final_text: String,
    ) -> Result<InsertOutcome, BackendError> {
        let insertion = self
            .text_insertions
            .lock()
            .expect("text insertion registry lock poisoned")
            .get(&session_id)
            .cloned()
            .ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::InvalidState,
                    "text insertion session is not active",
                )
            })?;
        let insertion = insertion.await?;
        let result = insertion.finish(final_text).await;
        let keep_for_cleanup = result.is_err();
        let mut insertions = self
            .text_insertions
            .lock()
            .expect("text insertion registry lock poisoned");
        if !keep_for_cleanup
            && insertions
                .get(&session_id)
                .and_then(|preparation| preparation.peek())
                .is_some_and(
                    |current| matches!(current, Ok(current) if Arc::ptr_eq(current, &insertion)),
                )
        {
            insertions.remove(&session_id);
        }
        result
    }

    fn cancel_text_insertion(
        &self,
        session_id: SessionId,
    ) -> futures_util::future::BoxFuture<'static, Result<(), BackendError>> {
        let preparation = self
            .text_insertions
            .lock()
            .expect("text insertion registry lock poisoned")
            .get(&session_id)
            .cloned();
        let text_insertions = Arc::clone(&self.text_insertions);
        let task_spawner = Arc::clone(&self.deps.task_spawner);
        Box::pin(async move {
            let Some(preparation) = preparation else {
                return Ok(());
            };
            let insertion = match preparation.await {
                Ok(insertion) => insertion,
                Err(error) => {
                    // Preparation never created a native session, so there is nothing to retry.
                    let mut insertions = text_insertions
                        .lock()
                        .expect("text insertion registry lock poisoned");
                    if insertions
                        .get(&session_id)
                        .and_then(|current| current.peek())
                        .is_some_and(|current| {
                            matches!(current, Err(current_error) if current_error == &error)
                        })
                    {
                        insertions.remove(&session_id);
                    }
                    return if error.code == BackendErrorCode::Cancelled { Ok(()) } else { Err(error) };
                }
            };
            let result = insertion.cancel().await;
            if result.is_ok() || !cfg!(target_os = "windows") {
                // Only Windows TSF retains a native cleanup obligation after an error.
                // Never remove a newer replacement session.
                let mut insertions = text_insertions
                    .lock()
                    .expect("text insertion registry lock poisoned");
                if insertions
                    .get(&session_id)
                    .and_then(|current| current.peek())
                    .is_some_and(
                        |current| matches!(current, Ok(current) if Arc::ptr_eq(current, &insertion)),
                    )
                {
                    insertions.remove(&session_id);
                }
            } else if insertion.try_start_cleanup_retry() {
                let retry_insertion = Arc::clone(&insertion);
                let retry_map = Arc::clone(&text_insertions);
                let retry_session_id = session_id;
                task_spawner.spawn(Box::pin(async move {
                    const CLEANUP_RETRY_WINDOW: std::time::Duration =
                        std::time::Duration::from_secs(30);
                    let mut target_unavailable_since = None;
                    let mut delay_ms = 50u64;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                        match retry_insertion.cancel().await {
                            Ok(()) => {
                                let mut insertions = retry_map
                                    .lock()
                                    .expect("text insertion registry lock poisoned");
                                if insertions
                                    .get(&retry_session_id)
                                    .and_then(|current| current.peek())
                                    .is_some_and(|current| {
                                        matches!(current, Ok(current) if Arc::ptr_eq(current, &retry_insertion))
                                    })
                                {
                                    insertions.remove(&retry_session_id);
                                }
                                retry_insertion.finish_cleanup_retry();
                                return;
                            }
                            Err(error) if error.is_target_unavailable() => {
                                let unavailable_since = *target_unavailable_since
                                    .get_or_insert_with(std::time::Instant::now);
                                if unavailable_since.elapsed() < CLEANUP_RETRY_WINDOW {
                                    delay_ms = delay_ms.saturating_mul(2).min(30_000);
                                    continue;
                                }
                                log::error!(
                                    "[insertion] abandoning native cleanup after target remained unavailable"
                                );
                                let mut insertions = retry_map
                                    .lock()
                                    .expect("text insertion registry lock poisoned");
                                if insertions
                                    .get(&retry_session_id)
                                    .and_then(|current| current.peek())
                                    .is_some_and(|current| {
                                        matches!(current, Ok(current) if Arc::ptr_eq(current, &retry_insertion))
                                    })
                                {
                                    insertions.remove(&retry_session_id);
                                }
                                retry_insertion.abandon_cleanup_retry();
                                return;
                            }
                            Err(_) => {
                                // A native cleanup failure may still represent a live composition.
                                // Keep its resource hold and retry indefinitely rather than releasing
                                // it beside a composition that the host may still own.
                                target_unavailable_since = None;
                                delay_ms = delay_ms.saturating_mul(2).min(30_000);
                            }
                        }
                    }
                }));
            }
            result
        })
    }

    pub async fn report_recording_fault(
        &self,
        session_id: SessionId,
        error: BackendError,
    ) -> Result<(), BackendError> {
        let (context, duration_ms, already_failed, raw_text) = {
            let mut state = self.state.write().expect("backend state lock poisoned");
            ensure_running(&state)?;
            if state.dictation.session_id != Some(session_id) {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "recording fault belongs to an inactive session",
                ));
            }
            if state.recording_fault_cleanup == Some(session_id) {
                return Ok(());
            }
            let context = state.dictation_context.clone().ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::Internal,
                    "active recording fault has no captured context",
                )
            })?;
            state.recording_fault_cleanup = Some(session_id);
            (
                context,
                state.dictation.elapsed_ms,
                state.dictation.phase == DictationPhase::Failed,
                state
                    .transcripts
                    .get(&session_id)
                    .map(|transcript| transcript.text().to_owned())
                    .unwrap_or_default(),
            )
        };
        // RecordingProgressForwarder marks the state Failed immediately so UI
        // feedback is real-time. The adapter then calls this method to perform
        // async cancellation/persistence; accepting that already-Failed phase
        // closes the two halves without emitting a second terminal event.
        if !already_failed {
            self.mark_dictation_failed(session_id, &error);
        }
        let archive = if context.output_target == DictationOutputTarget::CloudNote
            || self.is_cloud_note(session_id)
        {
            None
        } else {
            self.deps
                .dictation_engine
                .retain_failed_recording(session_id)
        };
        let cancel_result = self.cancel_session_adapters(session_id).await;
        self.persist_failed_dictation(
            &context,
            session_id,
            "recordingFailed",
            raw_text,
            String::new(),
            None,
            Some(duration_ms),
            None,
            None,
            archive.as_ref().map(|archive| archive.is_available()),
            false,
            None,
            None,
        );
        let _ = self.hide_dictation_feedback(session_id);
        self.reset_dictation_session(session_id);
        self.cleanup_voice_activation_after_dictation(session_id)
            .await;
        cancel_result
    }

    pub async fn cancel_dictation(
        &self,
        session_id: Option<SessionId>,
    ) -> Result<(), BackendError> {
        let (active, preserve_quick_note) = {
            let mut state = self.state.write().expect("backend state lock poisoned");
            ensure_running(&state)?;
            let active = state.dictation.session_id.ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::InvalidState,
                    "no active dictation session",
                )
            })?;
            if session_id.is_some() && session_id != Some(active) {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    "session id does not match the active session",
                ));
            }
            let preserve_quick_note = state
                .dictation_context
                .as_ref()
                .is_some_and(|context| context.output_target == DictationOutputTarget::QuickNote);
            state.dictation.phase = DictationPhase::Cancelled;
            self.events.publish(
                Some(active),
                BackendEventKind::DictationStateChanged(state.dictation.clone()),
            );
            state.dictation = DictationStateSnapshot::default();
            state.dictation_context = None;
            state.dictation_start_output_target = None;
            state.silence_monitor = None;
            state.transcripts.remove(&active);
            self.phase_changed.notify_waiters();
            (active, preserve_quick_note)
        };
        self.discard_recovery_source(&active.to_string());
        // Settle history before tearing down adapters. The abandoned starter can
        // observe Cancelled as soon as cancel_session_adapters runs; rewriting or
        // deleting the draft first prevents it from racing remove_recording_draft
        // against a still-provisional Quick Note row.
        let history_result = if preserve_quick_note {
            self.list_history().map(|entries| {
                if let Some(mut entry) = entries
                    .into_iter()
                    .find(|entry| entry.id == active.to_string())
                {
                    entry.error_code = Some("cancelled".to_string());
                    entry.has_audio_recording = Some(true);
                    let _ = self.update_history_entry(entry);
                }
            })
        } else {
            // Undecided captures that are explicitly cancelled are not notes.
            let _ = self.delete_history(&active.to_string());
            Ok(())
        };
        let cancel_result = self.cancel_session_adapters(active).await;
        self.cleanup_voice_activation_after_dictation(active).await;
        // The state can already display cancellation, but native audio/input
        // cleanup still owns the shared resource. Reject new capture until that
        // cleanup finishes, including on its error path.
        self.voice_sessions.release(active);
        let host_result = self.hide_dictation_feedback(active);
        let first_error = cancel_result
            .err()
            .or_else(|| host_result.err())
            .or_else(|| history_result.err())
            .or_else(|| self.cleanup_cloud_note(active, false).err());
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    async fn capture_dictation_context(
        &self,
        options: &DictationStartOptions,
        purpose: DictationContextPurpose,
    ) -> Result<DictationContext, BackendError> {
        self.capture_dictation_context_with_host(
            options,
            purpose,
            self.deps.services.host_context.as_ref(),
        )
        .await
    }

    async fn capture_dictation_context_with_host(
        &self,
        options: &DictationStartOptions,
        purpose: DictationContextPurpose,
        host_context: &dyn HostContextAdapter,
    ) -> Result<DictationContext, BackendError> {
        let preferences = self.get_preferences();
        let mut captured_options = options.clone();
        if !preferences.cursor_context_enabled {
            // This switch controls document text, including text supplied by
            // callers. Front-application metadata is still needed for history,
            // application-aware polish, and macOS Auto newline selection.
            captured_options.cursor_context = None;
        }
        if captured_options.front_app.is_none()
            || (preferences.cursor_context_enabled && captured_options.cursor_context.is_none())
        {
            match host_context
                .capture(preferences.cursor_context_enabled)
                .await
            {
                Ok(capture) => {
                    captured_options.front_app = captured_options.front_app.or(capture.front_app);
                    if preferences.cursor_context_enabled {
                        captured_options.cursor_context =
                            captured_options.cursor_context.or(capture.cursor_context);
                    }
                }
                Err(error) => log::warn!("host context capture failed: {error}"),
            }
        }
        let options = &captured_options;
        let style_pack_id = options
            .style_pack_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(&preferences.active_style_pack_id);
        let style_pack = self.style_packs.get_or_default_active(style_pack_id)?;
        let hotwords = self
            .vocabulary
            .list()?
            .into_iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.phrase)
            .collect();
        // Auxiliary Voice (Selection / Less) and QA Voice respect multimodal
        // preferences. Skip unused traditional channels so a valid Omni route
        // is not blocked by missing ASR/LLM. QA text needs no microphone
        // provider.
        let pipeline_mode = crate::shared_types::effective_pipeline_mode(
            preferences.multimodal_pipeline_enabled,
            preferences.pipeline_mode,
        );
        let traditional = pipeline_mode == crate::shared_types::PipelineMode::Traditional;
        let active_asr_provider = if traditional && purpose != DictationContextPurpose::QaText {
            self.resolve_dictation_asr_provider(&preferences).await?
        } else {
            crate::dictation_context::ProviderInvocation::for_provider(
                &preferences.active_asr_provider,
            )
        };
        let mut deferred_llm_error = None;
        let skip_llm_at_capture = purpose == DictationContextPurpose::AuxiliaryVoice;
        let active_llm_provider = if traditional && !skip_llm_at_capture {
            match self
                .resolve_session_provider(ProviderSlot::Llm, &preferences.active_llm_provider)
                .await
            {
                Ok(provider) => provider,
                Err(error) => {
                    deferred_llm_error = Some(error);
                    crate::dictation_context::ProviderInvocation::for_provider(
                        &preferences.active_llm_provider,
                    )
                }
            }
        } else {
            crate::dictation_context::ProviderInvocation::for_provider(
                &preferences.active_llm_provider,
            )
        };
        let active_omni_provider = if traditional {
            crate::dictation_context::ProviderInvocation::for_provider(
                &preferences.active_omni_provider,
            )
        } else {
            self.resolve_session_provider(ProviderSlot::Omni, &preferences.active_omni_provider)
                .await?
        };
        let recent_history = if preferences.polish_context_window_minutes == 0 {
            Vec::new()
        } else {
            match self
                .history
                .recent_within_minutes(preferences.polish_context_window_minutes)
            {
                Ok(sessions) => sessions,
                Err(error) => {
                    log::warn!(
                        "failed to capture polish history context; using a single turn: {error}"
                    );
                    Vec::new()
                }
            }
        };
        let product_dictation = cfg!(target_os = "macos")
            && traditional
            && purpose == DictationContextPurpose::Dictation
            && options.output_target == DictationOutputTarget::ForegroundApp;
        let mut context = DictationContext::capture_with_product_contract(
            &preferences,
            &style_pack,
            DictationProviderInvocations::new(
                active_asr_provider,
                active_llm_provider,
                active_omni_provider,
            ),
            hotwords,
            recent_history,
            options,
            product_dictation,
        );
        context.pipeline_mode = pipeline_mode;
        // Issue #1032: when the LLM channel is not configured, mark the
        // session as eligible for the Raw fallback instead of dispatching a
        // polish request that cannot succeed. The context keeps its original
        // style until the destination is known, so a later Cloud Note or
        // translation choice can still take the polish path. A configured
        // channel whose call fails still takes the polish fallback path below.
        if purpose == DictationContextPurpose::Dictation
            && traditional
            && deferred_llm_error.is_none()
            && context.uses_llm_polisher()
            && !matches!(
                context.llm.provider_type.as_str(),
                "local-codex" | "local-claude-code"
            )
            && !crate::cloud_providers::llm_channel_configured(
                self.deps.credential_store.as_ref(),
                &context.llm.provider_id,
                &context.llm.provider_type,
                context.llm.model.as_deref(),
            )
            .await
        {
            if product_dictation {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "请先在设置中配置文字整理服务。",
                ));
            }
            context = context.with_unconfigured_llm_raw();
        }
        // Pure local: recognition runs on this device and the polish channel
        // is turned off too — output the raw transcript instead of refusing to
        // start. The error is kept below for a later translation request.
        if purpose == DictationContextPurpose::Dictation
            && traditional
            && deferred_llm_error.is_some()
            && context.uses_llm_polisher()
            && crate::dictation_context::is_local_asr_provider(&context.asr.provider_type)
        {
            if product_dictation {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "请先在设置中配置文字整理服务。",
                ));
            }
            context = context.with_unconfigured_llm_raw();
        }
        if let Some(error) = deferred_llm_error {
            if product_dictation && error.code == BackendErrorCode::InvalidState {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidState,
                    "请先在设置中配置文字整理服务。",
                ));
            }
            if purpose != DictationContextPurpose::Dictation || context.uses_llm_polisher() {
                return Err(error);
            }
            context.deferred_llm_error = Some(error);
        }
        context.correction_rules = self
            .correction_rules
            .list()?
            .into_iter()
            .filter(|rule| rule.enabled)
            .collect();
        if product_dictation {
            context.correction_rules.clear();
        }
        Ok(context)
    }

    async fn resolve_session_provider(
        &self,
        slot: ProviderSlot,
        preference_fallback: &str,
    ) -> Result<crate::dictation_context::ProviderInvocation, BackendError> {
        crate::provider_resolution::resolve_session_provider(
            &self.deps.credential_store,
            slot,
            preference_fallback,
        )
        .await
    }

    fn mark_dictation_failed(&self, session_id: SessionId, error: &BackendError) {
        // 诊断：失败只写 errorCode 时无法定位是录音停止、转写还是插入哪一步出的错。
        log::warn!(
            "[dictation] session {} failed: code={:?} message={}",
            session_id,
            error.code,
            error.message
        );
        let mut state = self.state.write().expect("backend state lock poisoned");
        if state.dictation.session_id != Some(session_id) {
            return;
        }
        state.dictation.failure_stage = Some(state.dictation.phase);
        state.dictation.failure_reason = Some(error.diagnostic_reason().into());
        state.dictation.phase = DictationPhase::Failed;
        state.dictation.message = Some(format!("{:?}", error.code));
        let snapshot = state.dictation.clone();
        self.events.publish(
            Some(session_id),
            BackendEventKind::DictationStateChanged(snapshot),
        );
        self.phase_changed.notify_waiters();
    }
}

fn ensure_running(state: &MutableState) -> Result<(), BackendError> {
    if state.running {
        Ok(())
    } else {
        Err(BackendError::new(
            BackendErrorCode::InvalidState,
            "backend is not started",
        ))
    }
}

fn ensure_active_session(state: &MutableState, session_id: SessionId) -> Result<(), BackendError> {
    ensure_running(state)?;
    if state.dictation.session_id == Some(session_id)
        && !matches!(
            state.dictation.phase,
            DictationPhase::Idle
                | DictationPhase::Completed
                | DictationPhase::Cancelled
                | DictationPhase::Failed
        )
    {
        Ok(())
    } else {
        Err(BackendError::new(
            BackendErrorCode::Cancelled,
            "dictation progress belongs to an inactive session",
        ))
    }
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
