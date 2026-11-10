use super::*;
use crate::recovery::{
    RecoveryAvailability, RecoveryKind, RecoveryRecord, RecoveryResult, RecoveryStore,
    RecoveryTicket, RECOVERY_TTL,
};

pub(super) fn schedule_expiry(store: Arc<Mutex<RecoveryStore>>, spawner: Arc<dyn TaskSpawner>) {
    let delay = store
        .lock()
        .unwrap()
        .records
        .values()
        .map(|record| RECOVERY_TTL.saturating_sub(record.created.elapsed()))
        .max();
    let Some(delay) = delay else {
        return;
    };
    // A weak store prevents a timer from extending the lifetime of an exited backend.
    let store = Arc::downgrade(&store);
    spawner.spawn(Box::pin(async move {
        tokio::time::sleep(delay).await;
        if let Some(store) = store.upgrade() {
            store.lock().unwrap().prune();
        }
    }));
}

struct RecoveryJobGuard {
    backend: Arc<OpenLessBackend>,
    token: SessionId,
    _resources: Arc<crate::voice_session::VoiceResourceHold>,
    runtime: Option<crate::voice_session::RuntimeActivityHold>,
}
impl Drop for RecoveryJobGuard {
    fn drop(&mut self) {
        self.backend.voice_sessions.release(self.token);
        let mut store = self.backend.recovery.lock().unwrap();
        if store.active.is_some_and(|(token, _)| token == self.token) {
            store.active = None;
        }
        store.prune();
        drop(store);
        if let Some(runtime) = self.runtime.take() {
            runtime.complete();
        }
    }
}

impl OpenLessBackend {
    /// Hosts must not present recovery/toast controls over another voice owner's work.
    pub fn recovery_presentation_idle(&self) -> bool {
        self.snapshot().running
            && self.voice_sessions.runtime_restore_idle()
            && self.runtime_start_work.runtime_restore_idle()
    }

    pub fn recovery_attempt_active(&self, token: SessionId) -> bool {
        self.recovery
            .lock()
            .unwrap()
            .active
            .is_some_and(|(active, _)| active == token)
            && self
                .voice_sessions
                .owns_active(token, crate::voice_session::VoiceSessionKind::Recovery)
    }

    pub fn list_recoveries(&self) -> Vec<RecoveryAvailability> {
        let mut store = self.recovery.lock().unwrap();
        store.prune();
        let mut records: Vec<_> = store
            .records
            .iter()
            .filter_map(|(source_id, record)| {
                if record.created.elapsed() >= RECOVERY_TTL {
                    return None;
                }
                Some((
                    record.created,
                    RecoveryAvailability {
                        source_id: *source_id,
                        kind: record.kind()?,
                        expires_in_seconds: RECOVERY_TTL
                            .saturating_sub(record.created.elapsed())
                            .as_secs(),
                        requires_confirmation: requires_confirmation(record.entry.as_ref()?),
                    },
                ))
            })
            .collect();
        records.sort_by_key(|(created, _)| *created);
        records.into_iter().map(|(_, item)| item).collect()
    }

    /// Arms one non-activating recovery control. It never starts a provider or captures focus.
    pub fn arm_recovery(&self, source_id: SessionId) -> Result<RecoveryTicket, BackendError> {
        self.ensure_runtime_ready()?;
        ensure_running(&self.state.read().unwrap())?;
        let mut store = self.recovery.lock().unwrap();
        store.prune();
        if store.active.is_some() {
            return Err(recovery_busy());
        }
        let record = store.records.get(&source_id).ok_or_else(recovery_expired)?;
        let kind = record.kind().ok_or_else(recovery_expired)?;
        let ticket = RecoveryTicket {
            token: SessionId::new(),
            source_id,
            kind,
            requires_confirmation: requires_confirmation(record.entry.as_ref().unwrap()),
        };
        // Re-arming invalidates older controls, including a delayed sidecar click.
        store.tickets.clear();
        store.tickets.insert(ticket.token, ticket.clone());
        Ok(ticket)
    }

    /// Consume the opaque token once. Dropping an IPC waiter cannot abandon native cleanup.
    pub async fn retry_recovery(
        self: &Arc<Self>,
        token: SessionId,
    ) -> Result<RecoveryResult, BackendError> {
        self.ensure_runtime_ready()?;
        let (record, ticket, guard) = {
            let state = self.state.read().unwrap();
            ensure_running(&state)?;
            let mut store = self.recovery.lock().unwrap();
            store.prune();
            if store.active.is_some() {
                return Err(recovery_busy());
            }
            let ticket = store.tickets.remove(&token).ok_or_else(recovery_expired)?;
            let record = store
                .records
                .get(&ticket.source_id)
                .cloned()
                .ok_or_else(recovery_expired)?;
            if record.kind() != Some(ticket.kind) {
                return Err(recovery_expired());
            }
            self.voice_sessions
                .acquire(token, crate::voice_session::VoiceSessionKind::Recovery)?;
            let resources = match self.voice_sessions.hold_resources(token) {
                Ok(resources) => resources,
                Err(error) => {
                    self.voice_sessions.release(token);
                    return Err(error);
                }
            };
            let runtime = match self.runtime_start_work.acquire() {
                Ok(runtime) => runtime,
                Err(error) => {
                    self.voice_sessions.release(token);
                    return Err(error);
                }
            };
            store.active = Some((token, ticket.source_id));
            let guard = RecoveryJobGuard {
                backend: Arc::clone(self),
                token,
                _resources: resources,
                runtime: Some(runtime),
            };
            (record, ticket, guard)
        };
        self.disarm_edit_observation();
        let expiry_backend = Arc::downgrade(self);
        let expiry_source = ticket.source_id;
        let delay = RECOVERY_TTL.saturating_sub(record.created.elapsed());
        self.deps.task_spawner.spawn(Box::pin(async move {
            tokio::time::sleep(delay).await;
            if let Some(backend) = expiry_backend.upgrade() {
                let mut store = backend.recovery.lock().unwrap();
                store.prune();
                if store.active == Some((token, expiry_source)) {
                    // Cancel/join providers; an already started native finish
                    // still runs to its real outcome under the resource hold.
                    backend.voice_sessions.release(token);
                }
            }
        }));
        let backend = Arc::clone(self);
        let (send, receive) = tokio::sync::oneshot::channel();
        self.deps.task_spawner.spawn(Box::pin(async move {
            let result = backend.run_recovery(ticket, record, &guard).await;
            drop(guard);
            let _ = send.send(result);
        }));
        receive
            .await
            .map_err(|_| BackendError::new(BackendErrorCode::Cancelled, "恢复任务已停止"))?
    }

    /// Cancels an armed token or invalidates an active attempt. Its owned job still joins cleanup.
    pub fn cancel_recovery(&self, token: SessionId) -> Result<(), BackendError> {
        let mut store = self.recovery.lock().unwrap();
        store.tickets.remove(&token);
        let active = store.active.filter(|(active, _)| *active == token);
        if let Some((active, _)) = active {
            self.voice_sessions.release(active);
        }
        drop(store);
        if active.is_some() {
            self.disarm_edit_observation();
        }
        Ok(())
    }

    pub(super) fn retain_recovery_failure(
        &self,
        id: SessionId,
        entry: DictationSession,
        context: Arc<DictationContext>,
    ) {
        if context.output_target != DictationOutputTarget::ForegroundApp {
            return;
        }
        self.recovery.lock().unwrap().failure(id, entry, context);
        schedule_expiry(
            Arc::clone(&self.recovery),
            Arc::clone(&self.deps.task_spawner),
        );
    }

    pub(super) fn discard_recovery_source(&self, id: &str) {
        let Ok(id) = uuid::Uuid::parse_str(id).map(SessionId::from_uuid) else {
            return;
        };
        let mut store = self.recovery.lock().unwrap();
        if let Some((token, _)) = store.active.filter(|(_, source)| *source == id) {
            self.voice_sessions.release(token);
        }
        store.remove(id);
    }

    pub(super) fn clear_recoveries(&self) {
        let mut store = self.recovery.lock().unwrap();
        if let Some((token, _)) = store.active {
            self.voice_sessions.release(token);
        }
        store.clear();
    }

    fn recovery_still_owned(
        &self,
        ticket: &RecoveryTicket,
        guard: &RecoveryJobGuard,
    ) -> Result<(), BackendError> {
        if guard._resources.cancel.is_cancelled()
            || self.backend_shutdown_requested.load(Ordering::Acquire)
        {
            return Err(VoiceCaptureLifecycle::cancelled_error());
        }
        let mut store = self.recovery.lock().unwrap();
        store.prune();
        if !store
            .records
            .get(&ticket.source_id)
            .is_some_and(|r| r.created.elapsed() < RECOVERY_TTL)
            || store.active != Some((ticket.token, ticket.source_id))
        {
            return Err(VoiceCaptureLifecycle::cancelled_error());
        }
        Ok(())
    }

    async fn run_recovery(
        &self,
        ticket: RecoveryTicket,
        mut record: RecoveryRecord,
        guard: &RecoveryJobGuard,
    ) -> Result<RecoveryResult, BackendError> {
        self.recovery_still_owned(&ticket, guard)?;
        let mut entry = record.entry.clone().ok_or_else(recovery_expired)?;
        if ticket.kind == RecoveryKind::Transcription {
            let pcm = record.pcm.take().ok_or_else(recovery_expired)?.bytes();
            let started = std::time::Instant::now();
            let transcript = self
                .services()
                .auxiliary
                .retranscribe_pcm_cancellable(pcm, guard._resources.cancel.clone())
                .await
                .map_err(|f| f.error)?;
            self.recovery_still_owned(&ticket, guard)?;
            if transcript.text.trim().is_empty() {
                return Err(BackendError::new(
                    BackendErrorCode::Provider,
                    "仍未识别到文字，可再次重试或重新录音",
                ));
            }
            entry.raw_transcript =
                apply_correction_rules(&transcript.text, &record.context.correction_rules);
            entry.asr_transcript =
                (entry.raw_transcript != transcript.text).then_some(transcript.text);
            entry.final_text = entry.raw_transcript.clone();
            entry.asr_provider = Some(transcript.asr.provider);
            entry.asr_model = transcript.asr.model;
            entry.asr_ms = Some(started.elapsed().as_millis() as u64);
            entry.llm_provider = None;
            entry.llm_model = None;
            entry.polish_ms = None;
            entry.polish_source = None;
            entry.error_code = Some("insertFailed".into());
            // Recognized text is retained even if polishing or final delivery now fails.
            record.pcm = None;
            record.entry = Some(entry.clone());
            self.save_recovery_entry(&ticket, entry.clone(), true)?;
        }
        if matches!(
            ticket.kind,
            RecoveryKind::Transcription | RecoveryKind::Polishing
        ) {
            let polish_started = std::time::Instant::now();
            let polished = self
                .services()
                .auxiliary
                .repolish_cancellable(
                    crate::auxiliary::RepolishRequest {
                        raw_text: entry.raw_transcript.clone(),
                        style_pack_id: entry.style_pack_id.clone(),
                        front_app: None,
                    },
                    guard._resources.cancel.clone(),
                )
                .await
                .and_then(|text| {
                    if text.trim().is_empty() {
                        Err(BackendError::new(
                            BackendErrorCode::Provider,
                            "整理未返回文字，识别结果已保留",
                        ))
                    } else {
                        Ok(text)
                    }
                });
            self.recovery_still_owned(&ticket, guard)?;
            entry.polish_ms = Some(polish_started.elapsed().as_millis() as u64);
            match polished {
                Ok(text) => entry.final_text = text,
                Err(error) => {
                    entry.error_code = Some("polishFailed".into());
                    self.save_recovery_entry(&ticket, entry, true)?;
                    return Err(error);
                }
            }
            entry.final_text =
                apply_correction_rules(&entry.final_text, &record.context.correction_rules);
            entry.final_text = crate::streaming_insert::apply_chinese_script_preference(
                &entry.final_text,
                record.context.polish.chinese_script_preference,
            );
            // Formatting is complete. A later target failure retries delivery
            // without invoking ASR or polishing again.
            entry.error_code = Some("insertFailed".into());
            self.save_recovery_entry(&ticket, entry.clone(), true)?;
        }
        self.recovery_still_owned(&ticket, guard)?;
        if entry.final_text.trim().is_empty() {
            return Err(recovery_expired());
        }
        // No focus is sampled until recognition and formatting have both finished.
        let capture = self.deps.text_inserter.commit_target_capture(ticket.token);
        let captured = match capture {
            Some(capture) => Some(capture()?),
            None => self.deps.text_inserter.capture_target(),
        };
        let mut context = record.context.with_commit_front_app(None);
        context.insertion.enabled = true;
        context.insertion.streaming = false;
        context.insertion.composition_input = false;
        let inserter = if let Some(captured) = captured {
            let host = captured.host_context.capture(false).await;
            self.recovery_still_owned(&ticket, guard)?;
            context = context.with_commit_front_app(host.ok().and_then(|h| h.front_app));
            captured.inserter
        } else {
            Arc::clone(&self.deps.text_inserter)
        };
        let platform = inserter
            .begin(ticket.token, Arc::new(context.clone()))
            .await?;
        let insertion = ActiveTextInsertion::new(
            ticket.token,
            platform,
            &context,
            Arc::clone(&self.deps.task_spawner),
            Arc::clone(&guard._resources),
        );
        let front_app = crate::shared_types::split_front_app_opt(context.history_front_app());
        entry.app_bundle_id = front_app.bundle_id;
        entry.app_name = front_app.name;
        // Once finish starts, await its actual native effect even if the user cancels.
        let owned = Arc::clone(&insertion);
        let ready = Box::pin(async move { Ok(owned) })
            as futures_util::future::BoxFuture<
                'static,
                Result<Arc<ActiveTextInsertion>, BackendError>,
            >;
        self.text_insertions
            .lock()
            .unwrap()
            .insert(ticket.token, futures_util::FutureExt::shared(ready));
        if let Err(error) = self.recovery_still_owned(&ticket, guard) {
            let _ = self.cancel_text_insertion(ticket.token).await;
            return Err(error);
        }
        let result = insertion.finish(entry.final_text.clone()).await;
        let cleanup = self.cancel_text_insertion(ticket.token).await;
        match result {
            Ok(outcome) => {
                self.arm_recovery_edit_observation(
                    ticket.token,
                    context.insertion.observe_edits,
                    Some(outcome),
                    &entry.final_text,
                );
                entry.insert_status = match outcome {
                    InsertOutcome::Inserted => HistoryInsertStatus::Inserted,
                    InsertOutcome::PasteSent => HistoryInsertStatus::PasteSent,
                    InsertOutcome::CopiedFallback => HistoryInsertStatus::CopiedFallback,
                };
                entry.error_code = None;
                self.save_recovery_entry(&ticket, entry, outcome != InsertOutcome::Inserted)?;
                cleanup?;
                Ok(RecoveryResult {
                    source_id: ticket.source_id,
                    attempt_id: ticket.token,
                    inserted: outcome.into_status(),
                })
            }
            Err(error) => {
                entry.insert_status = HistoryInsertStatus::Failed;
                entry.error_code = Some(
                    if error.code == BackendErrorCode::OutcomeUnknown {
                        "outcomeUnknown"
                    } else {
                        "insertFailed"
                    }
                    .into(),
                );
                // A deleted/cancelled source must not be resurrected by late completion.
                let _ = self.save_recovery_entry(&ticket, entry, true);
                cleanup?;
                Err(error)
            }
        }
    }

    fn save_recovery_entry(
        &self,
        ticket: &RecoveryTicket,
        entry: DictationSession,
        keep: bool,
    ) -> Result<(), BackendError> {
        let mut store = self.recovery.lock().unwrap();
        let record = store
            .records
            .get_mut(&ticket.source_id)
            .ok_or_else(recovery_expired)?;
        record.entry = Some(entry.clone());
        record.pcm = None;
        // Update the original storage kind, even when preferences changed after failure.
        let persisted = match self.history.update_entry(entry.clone()) {
            Ok(updated) => updated,
            Err(error) => {
                // The native effect is authoritative. A storage failure must
                // never turn a delivered result into another paste opportunity.
                log::warn!(
                    "[recovery] source_id={} history_update_failed code={:?}",
                    ticket.source_id,
                    error.code
                );
                false
            }
        };
        if !persisted {
            self.temporary_results.lock().unwrap().keep(entry);
        }
        if !keep {
            store.remove(ticket.source_id);
        }
        drop(store);
        self.publish_history_changed();
        Ok(())
    }
}

fn requires_confirmation(entry: &DictationSession) -> bool {
    entry.insert_status == HistoryInsertStatus::PasteSent
        || entry.error_code.as_deref() == Some("outcomeUnknown")
}
fn recovery_expired() -> BackendError {
    BackendError::new(
        BackendErrorCode::InvalidState,
        "恢复结果已过期或已使用，请重新录音",
    )
}
fn recovery_busy() -> BackendError {
    BackendError::new(
        BackendErrorCode::Busy,
        "已有录音或恢复任务正在处理，请稍后重试",
    )
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use crate::auxiliary::{
        AsrCallLabel, AuxiliaryApi, RepolishRequest, RetranscriptionFailure, RetranscriptionResult,
    };
    use crate::ports::{CapturedTextTarget, NoopHostContextAdapter};
    use crate::testing::{FixtureInsertionAction, FixtureTextInserter};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SyntheticAuxiliary {
        pcm: Arc<Mutex<Vec<u8>>>,
        polish_gate: Option<Arc<tokio::sync::Notify>>,
    }
    impl AuxiliaryApi for SyntheticAuxiliary {
        fn retranscribe_pcm(
            &self,
            pcm: Vec<u8>,
        ) -> BoxFuture<'static, Result<RetranscriptionResult, RetranscriptionFailure>> {
            *self.pcm.lock().unwrap() = pcm;
            Box::pin(async {
                Ok(RetranscriptionResult {
                    text: "synthetic recovered".into(),
                    duration_ms: 10,
                    asr: AsrCallLabel::new("fixture", Some("fixed-model".into())),
                })
            })
        }
        fn repolish(
            &self,
            _request: RepolishRequest,
        ) -> BoxFuture<'static, Result<String, BackendError>> {
            let gate = self.polish_gate.clone();
            Box::pin(async move {
                if let Some(gate) = gate {
                    gate.notified().await;
                }
                Ok("synthetic final".into())
            })
        }
    }
    struct CurrentTarget {
        sampled: Arc<AtomicUsize>,
        target: FixtureTextInserter,
        deny: bool,
    }
    impl TextInserter for CurrentTarget {
        fn commit_target_capture(&self, _id: SessionId) -> Option<CommitTargetCapture> {
            let sampled = Arc::clone(&self.sampled);
            let target = self.target.clone();
            let deny = self.deny;
            Some(Box::new(move || {
                sampled.fetch_add(1, Ordering::AcqRel);
                if deny {
                    return Err(BackendError::new(
                        BackendErrorCode::PermissionDenied,
                        "synthetic secure target",
                    ));
                }
                Ok(CapturedTextTarget {
                    inserter: Arc::new(target),
                    host_context: Arc::new(NoopHostContextAdapter),
                })
            }))
        }
        fn begin(
            &self,
            id: SessionId,
            context: Arc<DictationContext>,
        ) -> BoxFuture<'static, Result<Arc<dyn TextInsertionSession>, BackendError>> {
            self.target.begin(id, context)
        }
    }
    async fn fixture_components(
        deny: bool,
        polish_gate: Option<Arc<tokio::sync::Notify>>,
        engine: Option<Arc<dyn crate::ports::DictationEngine>>,
        observation: Option<Arc<dyn crate::ports::EditObservationAdapter>>,
        inserter: Option<Arc<dyn TextInserter>>,
        auxiliary: Option<Arc<dyn AuxiliaryApi>>,
    ) -> (
        Arc<OpenLessBackend>,
        FixtureTextInserter,
        Arc<AtomicUsize>,
        Arc<Mutex<Vec<u8>>>,
    ) {
        let target = FixtureTextInserter::with_outcome(InsertOutcome::Inserted);
        let sampled = Arc::new(AtomicUsize::new(0));
        let pcm = Arc::new(Mutex::new(Vec::new()));
        let mut dependencies = BackendDependencies::unsupported();
        if let Some(engine) = engine {
            dependencies.dictation_engine = engine;
        }
        if let Some(observation) = observation {
            dependencies.services.edit_observation = observation;
        }
        dependencies.text_inserter = Arc::new(CurrentTarget {
            sampled: sampled.clone(),
            target: target.clone(),
            deny,
        });
        dependencies.services.auxiliary = auxiliary.unwrap_or_else(|| {
            Arc::new(SyntheticAuxiliary {
                pcm: pcm.clone(),
                polish_gate,
            })
        });
        if let Some(inserter) = inserter {
            dependencies.text_inserter = inserter;
        }
        let backend = Arc::new(
            OpenLessBackend::new(
                BackendConfig {
                    data_dir: std::env::temp_dir()
                        .join(format!("speak-more-recovery-test-{}", SessionId::new())),
                    ..BackendConfig::default()
                },
                dependencies,
            )
            .unwrap(),
        );
        backend.start().await.unwrap();
        (backend, target, sampled, pcm)
    }
    async fn fixture_with_engine(
        deny: bool,
        polish_gate: Option<Arc<tokio::sync::Notify>>,
        engine: Option<Arc<dyn crate::ports::DictationEngine>>,
        observation: Option<Arc<dyn crate::ports::EditObservationAdapter>>,
    ) -> (
        Arc<OpenLessBackend>,
        FixtureTextInserter,
        Arc<AtomicUsize>,
        Arc<Mutex<Vec<u8>>>,
    ) {
        fixture_components(deny, polish_gate, engine, observation, None, None).await
    }
    async fn fixture(
        deny: bool,
        polish_gate: Option<Arc<tokio::sync::Notify>>,
    ) -> (
        Arc<OpenLessBackend>,
        FixtureTextInserter,
        Arc<AtomicUsize>,
        Arc<Mutex<Vec<u8>>>,
    ) {
        fixture_with_engine(deny, polish_gate, None, None).await
    }
    fn seed(backend: &OpenLessBackend, transcription: bool, history: bool) -> SessionId {
        let id = SessionId::new();
        let entry: DictationSession = serde_json::from_value(serde_json::json!({
            "id": id.to_string(), "createdAt":backend.clock.now_utc().to_rfc3339(), "rawTranscript":"",
            "finalText": if transcription { "" } else { "synthetic final" }, "mode":"structured",
            "insertStatus":"failed", "errorCode": if transcription { "transcribeFailed" } else { "insertFailed" }
        })).unwrap();
        let mut context = DictationContext::default();
        context.insertion.observe_edits = true;
        let context = Arc::new(context);
        if transcription {
            backend.recovery.lock().unwrap().audio(
                id,
                crate::recovery::RecoveryPcm::new(Arc::new(vec![1, 0, 2, 0])).unwrap(),
                context.clone(),
            );
        }
        backend.retain_recovery_failure(id, entry.clone(), context);
        if history {
            backend
                .history
                .upsert_with_retention(entry, 30, None)
                .unwrap();
        } else {
            assert!(backend.temporary_results.lock().unwrap().keep(entry));
        }
        id
    }
    #[tokio::test]
    async fn recovery_tests_transcription_reuses_pcm_and_updates_original_temporary_entry() {
        let (backend, target, sampled, pcm) = fixture(false, None).await;
        let id = seed(&backend, true, false);
        let ticket = backend.arm_recovery(id).unwrap();
        let result = backend.retry_recovery(ticket.token).await.unwrap();
        assert_eq!(*pcm.lock().unwrap(), vec![1, 0, 2, 0]);
        assert_eq!(result.source_id, id);
        assert_eq!(result.inserted, crate::types::InsertStatus::Inserted);
        assert_eq!(sampled.load(Ordering::Acquire), 1);
        let entry = backend
            .temporary_results()
            .into_iter()
            .find(|e| e.id == id.to_string())
            .unwrap();
        assert_eq!(entry.final_text, "synthetic final");
        assert_eq!(entry.insert_status, HistoryInsertStatus::Inserted);
        assert!(backend.list_recoveries().is_empty());
        assert!(backend.retry_recovery(ticket.token).await.is_err());
        assert_eq!(
            target
                .actions()
                .iter()
                .filter(|a| matches!(a, FixtureInsertionAction::Insert { .. }))
                .count(),
            1
        );
        assert!(backend.recovery_presentation_idle());
    }
    fn seed_polish_failure(backend: &OpenLessBackend) -> SessionId {
        let id = SessionId::new();
        let entry: DictationSession = serde_json::from_value(serde_json::json!({
            "id": id.to_string(), "createdAt": backend.clock.now_utc().to_rfc3339(),
            "rawTranscript": "synthetic unpolished", "finalText": "synthetic unpolished",
            "mode": "structured", "insertStatus": "failed", "errorCode": "polishFailed"
        }))
        .unwrap();
        backend.retain_recovery_failure(
            id,
            entry.clone(),
            Arc::new(DictationContext::default()),
        );
        backend.history.upsert_with_retention(entry, 30, None).unwrap();
        id
    }

    #[tokio::test]
    async fn recovery_tests_polish_failure_retries_polish_before_inserting() {
        let (backend, target, sampled, pcm) = fixture(false, None).await;
        let id = seed_polish_failure(&backend);
        let ticket = backend.arm_recovery(id).unwrap();
        assert_eq!(ticket.kind, RecoveryKind::Polishing);
        backend.retry_recovery(ticket.token).await.unwrap();
        assert!(
            pcm.lock().unwrap().is_empty(),
            "polish retry must not repeat recognition"
        );
        assert_eq!(sampled.load(Ordering::Acquire), 1);
        assert!(target.actions().iter().any(
            |a| matches!(a, FixtureInsertionAction::Insert { text, .. } if text == "synthetic final")
        ), "retry must insert the newly polished result, never the unpolished fallback");
        let entry = backend.list_history().unwrap().into_iter()
            .find(|entry| entry.id == id.to_string()).unwrap();
        assert_eq!(entry.raw_transcript, "synthetic unpolished");
        assert_eq!(entry.final_text, "synthetic final");
        assert_eq!(entry.insert_status, HistoryInsertStatus::Inserted);
        assert_eq!(entry.error_code, None);
    }

    struct UnfinishedPolish {
        empty: bool,
    }
    impl AuxiliaryApi for UnfinishedPolish {
        fn retranscribe_pcm(
            &self,
            _: Vec<u8>,
        ) -> BoxFuture<'static, Result<RetranscriptionResult, RetranscriptionFailure>> {
            panic!("a polishing retry must not restart recognition");
        }
        fn repolish(&self, _: RepolishRequest) -> BoxFuture<'static, Result<String, BackendError>> {
            let empty = self.empty;
            Box::pin(async move {
                if empty {
                    Ok(" \n ".into())
                } else {
                    Err(BackendError::new(BackendErrorCode::Provider, "synthetic polish failure"))
                }
            })
        }
    }

    #[tokio::test]
    async fn recovery_tests_unfinished_polish_never_pastes_raw_or_clears_failure() {
        for empty in [false, true] {
            let (backend, target, sampled, _) = fixture_components(
                false, None, None, None, None, Some(Arc::new(UnfinishedPolish { empty })),
            ).await;
            let id = seed_polish_failure(&backend);
            let ticket = backend.arm_recovery(id).unwrap();
            assert!(backend.retry_recovery(ticket.token).await.is_err());
            assert_eq!(sampled.load(Ordering::Acquire), 0);
            assert!(target.actions().is_empty());
            assert_eq!(backend.list_recoveries()[0].kind, RecoveryKind::Polishing);
            let entry = backend.list_history().unwrap().into_iter()
                .find(|entry| entry.id == id.to_string()).unwrap();
            assert_eq!(entry.error_code.as_deref(), Some("polishFailed"));
            assert_eq!(entry.raw_transcript, "synthetic unpolished");
            assert_eq!(entry.final_text, "synthetic unpolished");
            assert!(backend.arm_recovery(id).is_ok());
        }
    }

    #[tokio::test]
    async fn recovery_tests_polished_result_survives_secure_target_rejection() {
        let (backend, target, sampled, _) = fixture(true, None).await;
        let id = seed_polish_failure(&backend);
        let ticket = backend.arm_recovery(id).unwrap();
        assert!(backend.retry_recovery(ticket.token).await.is_err());
        assert_eq!(sampled.load(Ordering::Acquire), 1);
        assert!(target.actions().is_empty());
        let entry = backend.list_history().unwrap().into_iter()
            .find(|entry| entry.id == id.to_string()).unwrap();
        assert_eq!(entry.final_text, "synthetic final");
        assert_eq!(entry.error_code.as_deref(), Some("insertFailed"));
        assert_eq!(backend.list_recoveries()[0].kind, RecoveryKind::Insertion);
    }

    #[tokio::test]
    async fn recovery_tests_delivery_only_uses_final_text_and_repairs_original_history() {
        let (backend, target, sampled, pcm) = fixture(false, None).await;
        let id = seed(&backend, false, true);
        let ticket = backend.arm_recovery(id).unwrap();
        backend.retry_recovery(ticket.token).await.unwrap();
        assert!(pcm.lock().unwrap().is_empty());
        assert_eq!(sampled.load(Ordering::Acquire), 1);
        assert!(target.actions().iter().any(
            |a| matches!(a, FixtureInsertionAction::Insert {text,..} if text == "synthetic final")
        ));
        assert_eq!(
            backend
                .list_history()
                .unwrap()
                .iter()
                .find(|e| e.id == id.to_string())
                .unwrap()
                .insert_status,
            HistoryInsertStatus::Inserted
        );
    }
    #[tokio::test]
    async fn recovery_tests_secure_target_failure_keeps_text_without_native_write() {
        let (backend, target, sampled, _) = fixture(true, None).await;
        let id = seed(&backend, false, true);
        let ticket = backend.arm_recovery(id).unwrap();
        assert!(backend.retry_recovery(ticket.token).await.is_err());
        assert_eq!(sampled.load(Ordering::Acquire), 1);
        assert!(target.actions().is_empty());
        assert_eq!(backend.list_recoveries().len(), 1);
        assert!(backend.arm_recovery(id).is_ok());
        assert!(backend.recovery_presentation_idle());
    }
    #[tokio::test]
    async fn recovery_tests_no_target_capture_before_polish_and_cancel_blocks_commit() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let (backend, target, sampled, pcm) = fixture(false, Some(gate.clone())).await;
        let id = seed(&backend, true, true);
        let ticket = backend.arm_recovery(id).unwrap();
        let worker_backend = backend.clone();
        let worker = tokio::spawn(async move { worker_backend.retry_recovery(ticket.token).await });
        while pcm.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(sampled.load(Ordering::Acquire), 0);
        assert!(!backend.recovery_presentation_idle());
        assert!(backend.voice_sessions.claim_configuration().is_err());
        assert!(backend
            .voice_sessions
            .acquire(
                SessionId::new(),
                crate::voice_session::VoiceSessionKind::Dictation
            )
            .is_err());
        backend.cancel_recovery(ticket.token).unwrap();
        gate.notify_one();
        assert!(worker.await.unwrap().is_err());
        assert!(target.actions().is_empty());
        assert_eq!(backend.list_recoveries().len(), 1);
        assert!(backend.recovery_presentation_idle());
    }
    #[tokio::test]
    async fn recovery_tests_delete_dismiss_clear_and_timer_release_pcm_and_tokens() {
        let (backend, _, _, _) = fixture(false, None).await;
        let id = seed(&backend, true, true);
        let ticket = backend.arm_recovery(id).unwrap();
        backend.delete_history(&id.to_string()).unwrap();
        assert!(backend.retry_recovery(ticket.token).await.is_err());
        let id = seed(&backend, true, false);
        backend.dismiss_temporary_result(&id.to_string());
        assert!(backend.list_recoveries().is_empty());
        let id = seed(&backend, true, false);
        backend
            .recovery
            .lock()
            .unwrap()
            .records
            .get_mut(&id)
            .unwrap()
            .created =
            std::time::Instant::now() - (RECOVERY_TTL - std::time::Duration::from_millis(10));
        schedule_expiry(backend.recovery.clone(), backend.deps.task_spawner.clone());
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
        assert!(!backend.recovery.lock().unwrap().records.contains_key(&id));
        seed(&backend, true, false);
        backend.clear_history().unwrap();
        assert!(backend.recovery.lock().unwrap().records.is_empty());
    }
    #[tokio::test]
    async fn recovery_tests_dismissing_armed_control_keeps_source_available_for_history() {
        let (backend, _, _, _) = fixture(false, None).await;
        let id = seed(&backend, true, false);
        let first = backend.arm_recovery(id).unwrap();
        backend.cancel_recovery(first.token).unwrap();
        assert!(backend.retry_recovery(first.token).await.is_err());
        let second = backend.arm_recovery(id).unwrap();
        assert_ne!(first.token, second.token);
        assert_eq!(
            backend.list_recoveries()[0].kind,
            RecoveryKind::Transcription
        );
        backend.retry_recovery(second.token).await.unwrap();
    }
    #[tokio::test]
    async fn recovery_tests_core_stop_pipeline_archive_disabled_failure_is_recoverable() {
        let engine = Arc::new(crate::dictation_engine::PipelineDictationEngine::new(
            Arc::new(crate::testing::FixtureAudioRecorder::new(
                vec![vec![7, 0, 8, 0]],
                vec![],
            )),
            Arc::new(crate::testing::FixtureTranscriptionEngine::failing(
                BackendError::new(BackendErrorCode::Provider, "synthetic pipeline ASR failure"),
            )),
            Arc::new(crate::testing::FixtureTextPolisher::successful("unused")),
        ));
        let (backend, _, sampled, pcm) =
            fixture_with_engine(false, None, Some(engine.clone()), None).await;
        let id = SessionId::new();
        let mut context = DictationContext::default();
        context.recording.archive_enabled = false;
        context.recording.archive_successful_recording = false;
        let context = Arc::new(context);
        backend
            .voice_sessions
            .acquire(id, crate::voice_session::VoiceSessionKind::Dictation)
            .unwrap();
        {
            let mut state = backend.state.write().unwrap();
            state.dictation.session_id = Some(id);
            state.dictation.phase = DictationPhase::Recording;
            state.dictation_context = Some(context.clone());
            state.dictation_start_output_target = Some(DictationOutputTarget::ForegroundApp);
            state.dictation_start_insert_text = true;
        }
        crate::ports::DictationEngine::start(&*engine, id, context, backend.engine_progress_sink())
            .await
            .unwrap();
        assert!(backend.stop_dictation_session(id).await.is_err());
        let available = backend.list_recoveries();
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].source_id, id);
        assert_eq!(available[0].kind, RecoveryKind::Transcription);
        let history = backend.list_history().unwrap();
        let failed = history
            .iter()
            .find(|entry| entry.id == id.to_string())
            .unwrap();
        assert_ne!(failed.has_audio_recording, Some(true));
        let ticket = backend.arm_recovery(id).unwrap();
        backend.retry_recovery(ticket.token).await.unwrap();
        assert_eq!(*pcm.lock().unwrap(), vec![7, 0, 8, 0]);
        assert_eq!(sampled.load(Ordering::Acquire), 1);
    }

    #[tokio::test]
    async fn recovery_tests_successful_native_effect_survives_history_write_failure() {
        let (backend, target, _, _) = fixture(false, None).await;
        let id = seed(&backend, false, true);
        let ticket = backend.arm_recovery(id).unwrap();
        let path = backend.config.data_dir.join("history.json");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let result = backend.retry_recovery(ticket.token).await.unwrap();
        assert_eq!(result.inserted, crate::types::InsertStatus::Inserted);
        assert!(backend.list_recoveries().is_empty());
        assert!(backend.arm_recovery(id).is_err());
        let recovered = backend
            .temporary_results()
            .into_iter()
            .find(|entry| entry.id == id.to_string())
            .unwrap();
        assert_eq!(recovered.insert_status, HistoryInsertStatus::Inserted);
        assert_eq!(
            target
                .actions()
                .iter()
                .filter(|action| matches!(action, FixtureInsertionAction::Insert { .. }))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn recovery_tests_each_source_timer_reclaims_without_read_side_prune() {
        let (backend, _, _, _) = fixture(false, None).await;
        let first = seed(&backend, true, false);
        backend
            .recovery
            .lock()
            .unwrap()
            .records
            .get_mut(&first)
            .unwrap()
            .created =
            std::time::Instant::now() - (RECOVERY_TTL - std::time::Duration::from_millis(10));
        schedule_expiry(backend.recovery.clone(), backend.deps.task_spawner.clone());
        let second = seed(&backend, true, false);
        backend
            .recovery
            .lock()
            .unwrap()
            .records
            .get_mut(&second)
            .unwrap()
            .created =
            std::time::Instant::now() - (RECOVERY_TTL - std::time::Duration::from_millis(35));
        schedule_expiry(backend.recovery.clone(), backend.deps.task_spawner.clone());
        tokio::time::sleep(std::time::Duration::from_millis(65)).await;
        assert!(backend.recovery.lock().unwrap().records.is_empty());
    }
    #[derive(Default)]
    struct RecoveryObservation {
        sinks: Mutex<Vec<Arc<dyn EditObservationSink>>>,
    }
    impl crate::ports::EditObservationAdapter for RecoveryObservation {
        fn arm(&self, _: String, sink: Arc<dyn EditObservationSink>) -> Result<(), BackendError> {
            self.sinks.lock().unwrap().push(sink);
            Ok(())
        }
        fn disarm(&self) {}
    }
    #[tokio::test]
    async fn recovery_tests_successful_recovery_arms_learning_and_next_session_rejects_stale_edits()
    {
        let observation = Arc::new(RecoveryObservation::default());
        let (backend, _, _, _) =
            fixture_with_engine(false, None, None, Some(observation.clone())).await;
        let id = seed(&backend, false, false);
        {
            let mut store = backend.recovery.lock().unwrap();
            store
                .records
                .get_mut(&id)
                .unwrap()
                .entry
                .as_mut()
                .unwrap()
                .final_text = "project ZIP tomorrow".into();
        }
        let ticket = backend.arm_recovery(id).unwrap();
        backend.retry_recovery(ticket.token).await.unwrap();
        let sink = observation.sinks.lock().unwrap()[0].clone();
        assert_eq!(observation.sinks.lock().unwrap().len(), 1);
        assert!(sink.publish(
            crate::host_document::minimal_edit("project ZIP tomorrow", "project VIP tomorrow")
                .unwrap()
        ));
        assert!(backend
            .list_vocabulary()
            .unwrap()
            .iter()
            .any(|word| word.phrase == "VIP"));
        let second = seed(&backend, false, false);
        let second_ticket = backend.arm_recovery(second).unwrap();
        backend.retry_recovery(second_ticket.token).await.unwrap();
        assert_eq!(observation.sinks.lock().unwrap().len(), 2);
        assert!(!sink.publish(
            crate::host_document::minimal_edit("project ZIP tomorrow", "project NEW tomorrow")
                .unwrap()
        ));
        assert!(!backend
            .list_vocabulary()
            .unwrap()
            .iter()
            .any(|word| word.phrase == "NEW"));
    }

    struct GatedNativeInserter {
        target: FixtureTextInserter,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    struct GatedNativeSession {
        target: Arc<dyn TextInsertionSession>,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    impl TextInserter for GatedNativeInserter {
        fn begin(
            &self,
            id: SessionId,
            context: Arc<DictationContext>,
        ) -> BoxFuture<'static, Result<Arc<dyn TextInsertionSession>, BackendError>> {
            let work = self.target.begin(id, context);
            let entered = self.entered.clone();
            let release = self.release.clone();
            Box::pin(async move {
                Ok(Arc::new(GatedNativeSession {
                    target: work.await?,
                    entered,
                    release,
                }) as Arc<dyn TextInsertionSession>)
            })
        }
    }
    impl TextInsertionSession for GatedNativeSession {
        fn write(
            &self,
            text: String,
        ) -> BoxFuture<'static, Result<crate::ports::InsertWriteResult, BackendError>> {
            self.target.write(text)
        }
        fn copy(&self, text: String) -> BoxFuture<'static, Result<(), BackendError>> {
            self.target.copy(text)
        }
        fn finish(&self, text: String) -> BoxFuture<'static, Result<InsertOutcome, BackendError>> {
            let target = self.target.clone();
            let entered = self.entered.clone();
            let release = self.release.clone();
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
                target.finish(text).await
            })
        }
        fn cancel(&self) -> BoxFuture<'static, Result<(), BackendError>> {
            self.target.cancel()
        }
    }
    #[tokio::test]
    async fn recovery_tests_waiter_abort_and_expiry_do_not_abandon_actual_native_outcome() {
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let target = FixtureTextInserter::with_outcome(InsertOutcome::Inserted);
        let inserter = Arc::new(GatedNativeInserter {
            target: target.clone(),
            entered: entered.clone(),
            release: release.clone(),
        });
        let (backend, _, _, _) =
            fixture_components(false, None, None, None, Some(inserter), None).await;
        let id = seed(&backend, false, true);
        backend
            .recovery
            .lock()
            .unwrap()
            .records
            .get_mut(&id)
            .unwrap()
            .created =
            std::time::Instant::now() - (RECOVERY_TTL - std::time::Duration::from_millis(60));
        let ticket = backend.arm_recovery(id).unwrap();
        let worker_backend = backend.clone();
        let waiter = tokio::spawn(async move { worker_backend.retry_recovery(ticket.token).await });
        entered.notified().await;
        waiter.abort();
        assert!(backend.recovery_attempt_active(ticket.token));
        assert!(!backend.recovery_presentation_idle());
        tokio::time::sleep(std::time::Duration::from_millis(85)).await;
        {
            let store = backend.recovery.lock().unwrap();
            assert!(store.records.contains_key(&id));
            assert!(store.records[&id].pcm.is_none());
        }
        assert!(!backend.recovery_attempt_active(ticket.token));
        assert!(!backend.recovery_presentation_idle());
        release.notify_one();
        while !backend.recovery_presentation_idle() {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            backend
                .list_history()
                .unwrap()
                .iter()
                .find(|entry| entry.id == id.to_string())
                .unwrap()
                .insert_status,
            HistoryInsertStatus::Inserted
        );
        assert!(backend.list_recoveries().is_empty());
        assert_eq!(
            target
                .actions()
                .iter()
                .filter(|action| matches!(action, FixtureInsertionAction::Insert { .. }))
                .count(),
            1
        );
    }
    struct FlakyAuxiliary {
        calls: AtomicUsize,
        pcm: Arc<Mutex<Vec<Vec<u8>>>>,
    }
    impl AuxiliaryApi for FlakyAuxiliary {
        fn retranscribe_pcm(
            &self,
            pcm: Vec<u8>,
        ) -> BoxFuture<'static, Result<RetranscriptionResult, RetranscriptionFailure>> {
            self.pcm.lock().unwrap().push(pcm);
            let first = self.calls.fetch_add(1, Ordering::AcqRel) == 0;
            Box::pin(async move {
                if first {
                    Err(RetranscriptionFailure {
                        error: BackendError::new(
                            BackendErrorCode::Provider,
                            "synthetic retry failed",
                        ),
                        attempted_asr: None,
                    })
                } else {
                    Ok(RetranscriptionResult {
                        text: "synthetic recognized".into(),
                        duration_ms: 10,
                        asr: AsrCallLabel::new("fixture", None),
                    })
                }
            })
        }
        fn repolish(&self, _: RepolishRequest) -> BoxFuture<'static, Result<String, BackendError>> {
            Box::pin(async { Ok("synthetic final".into()) })
        }
    }
    struct FirstBeginFails {
        attempts: AtomicUsize,
        target: FixtureTextInserter,
    }
    impl TextInserter for FirstBeginFails {
        fn begin(
            &self,
            id: SessionId,
            context: Arc<DictationContext>,
        ) -> BoxFuture<'static, Result<Arc<dyn TextInsertionSession>, BackendError>> {
            if self.attempts.fetch_add(1, Ordering::AcqRel) == 0 {
                return Box::pin(async {
                    Err(BackendError::new(
                        BackendErrorCode::PermissionDenied,
                        "synthetic missing focus",
                    ))
                });
            }
            self.target.begin(id, context)
        }
    }
    #[tokio::test]
    async fn recovery_tests_explicit_second_transcription_reuses_pcm_then_delivery_retry_skips_asr()
    {
        let pcm = Arc::new(Mutex::new(Vec::new()));
        let auxiliary = Arc::new(FlakyAuxiliary {
            calls: AtomicUsize::new(0),
            pcm: pcm.clone(),
        });
        let target = FixtureTextInserter::with_outcome(InsertOutcome::Inserted);
        let inserter = Arc::new(FirstBeginFails {
            attempts: AtomicUsize::new(0),
            target: target.clone(),
        });
        let (backend, _, _, _) = fixture_components(
            false,
            None,
            None,
            None,
            Some(inserter),
            Some(auxiliary.clone()),
        )
        .await;
        let id = seed(&backend, true, true);
        let first = backend.arm_recovery(id).unwrap();
        assert!(backend.retry_recovery(first.token).await.is_err());
        assert_eq!(
            backend.list_recoveries()[0].kind,
            RecoveryKind::Transcription
        );
        let second = backend.arm_recovery(id).unwrap();
        assert!(backend.retry_recovery(second.token).await.is_err());
        assert_eq!(backend.list_recoveries()[0].kind, RecoveryKind::Insertion);
        let third = backend.arm_recovery(id).unwrap();
        backend.retry_recovery(third.token).await.unwrap();
        assert_eq!(auxiliary.calls.load(Ordering::Acquire), 2);
        assert_eq!(
            *pcm.lock().unwrap(),
            vec![vec![1, 0, 2, 0], vec![1, 0, 2, 0]]
        );
        assert_eq!(
            target
                .actions()
                .iter()
                .filter(|action| matches!(action, FixtureInsertionAction::Insert { .. }))
                .count(),
            1
        );
    }

    struct ExpirationAuxiliary {
        entered: Arc<tokio::sync::Notify>,
        cleaned: Arc<AtomicUsize>,
    }
    impl AuxiliaryApi for ExpirationAuxiliary {
        fn retranscribe_pcm(
            &self,
            _: Vec<u8>,
        ) -> BoxFuture<'static, Result<RetranscriptionResult, RetranscriptionFailure>> {
            unreachable!("cancellable path required")
        }
        fn retranscribe_pcm_cancellable(
            &self,
            _: Vec<u8>,
            cancel: crate::CancellationToken,
        ) -> BoxFuture<'static, Result<RetranscriptionResult, RetranscriptionFailure>> {
            let entered = self.entered.clone();
            let cleaned = self.cleaned.clone();
            Box::pin(async move {
                entered.notify_one();
                cancel.cancelled().await;
                cleaned.fetch_add(1, Ordering::AcqRel);
                Err(RetranscriptionFailure {
                    error: BackendError::new(
                        BackendErrorCode::Cancelled,
                        "synthetic expiry cleanup complete",
                    ),
                    attempted_asr: None,
                })
            })
        }
        fn repolish(&self, _: RepolishRequest) -> BoxFuture<'static, Result<String, BackendError>> {
            unreachable!("expired ASR must never polish")
        }
    }
    #[tokio::test]
    async fn recovery_tests_active_expiry_cancels_and_joins_provider_before_releasing_lease() {
        let entered = Arc::new(tokio::sync::Notify::new());
        let cleaned = Arc::new(AtomicUsize::new(0));
        let auxiliary = Arc::new(ExpirationAuxiliary {
            entered: entered.clone(),
            cleaned: cleaned.clone(),
        });
        let (backend, target, _, _) =
            fixture_components(false, None, None, None, None, Some(auxiliary)).await;
        let id = seed(&backend, true, false);
        backend
            .recovery
            .lock()
            .unwrap()
            .records
            .get_mut(&id)
            .unwrap()
            .created =
            std::time::Instant::now() - (RECOVERY_TTL - std::time::Duration::from_millis(40));
        let ticket = backend.arm_recovery(id).unwrap();
        let worker_backend = backend.clone();
        let worker = tokio::spawn(async move { worker_backend.retry_recovery(ticket.token).await });
        entered.notified().await;
        assert!(!backend.recovery_presentation_idle());
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), worker)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert_eq!(cleaned.load(Ordering::Acquire), 1);
        assert!(target.actions().is_empty());
        assert!(backend.recovery.lock().unwrap().records.is_empty());
        assert!(backend.recovery_presentation_idle());
    }
}
