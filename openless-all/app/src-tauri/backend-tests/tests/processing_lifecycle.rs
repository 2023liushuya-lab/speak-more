use openless_core::credentials::{
    CredentialKey, CredentialNamespace, CredentialStore, SecretValue, LLM_API_KEY_ACCOUNT,
};
use openless_core::testing::{FixtureDictationEngine, FixtureTextInserter, RecordingHostActions};
use openless_core::*;
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};
type Task<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
struct SlowEngine(FixtureDictationEngine);
impl DictationEngine for SlowEngine {
    fn start(
        &self,
        id: SessionId,
        context: Arc<DictationContext>,
        progress: Arc<dyn EngineProgressSink>,
    ) -> Task<Result<(), BackendError>> {
        self.0.start(id, context, progress)
    }
    fn finish(
        &self,
        id: SessionId,
        progress: Arc<dyn EngineProgressSink>,
    ) -> Task<Result<EngineResult, EngineFailure>> {
        let finish = self.0.finish(id, progress);
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(35)).await;
            finish.await
        })
    }
    fn cancel(&self, id: SessionId) -> Task<Result<(), BackendError>> {
        self.0.cancel(id)
    }
}
async fn backend(provider: &str) -> (OpenLessBackend, tempfile::TempDir) {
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
    let backend = OpenLessBackend::new(
        BackendConfig {
            data_dir: dir.path().into(),
            ..Default::default()
        },
        BackendDependencies {
            host_actions: Arc::new(RecordingHostActions::default()),
            text_inserter: Arc::new(FixtureTextInserter::with_outcome(InsertOutcome::Inserted)),
            dictation_engine: Arc::new(SlowEngine(FixtureDictationEngine::successful(
                "raw", "polished",
            ))),
            task_spawner: Arc::new(TokioTaskSpawner),
            credential_store: credentials,
            voice_activation_runtime: None,
            services: BackendServices::unsupported(),
            local_asr_runtime: None,
            selection_runtime: None,
            selection_polisher: None,
            qa_runtime: None,
            marketplace_config: None,
        },
    )
    .unwrap();
    backend.start().await.unwrap();
    let mut prefs = backend.get_preferences();
    prefs.active_asr_provider = provider.into();
    backend
        .update_settings(prefs, SettingsUpdateOptions::STRICT, &NoopSettingsRuntime)
        .unwrap();
    (backend, dir)
}
#[tokio::test]
async fn local_recording_survives_the_old_thirty_second_cutoff() {
    let (backend, _dir) = backend("experimental-sensevoice").await;
    backend.start_dictation().await.unwrap();
    let result = backend
        .stop_dictation()
        .await
        .expect("valid local inference must not be killed by a shorter outer deadline");
    assert_eq!(result.polished_text, "polished");
    assert_eq!(backend.snapshot().dictation.phase, DictationPhase::Idle);
    backend.shutdown().await.unwrap();
}

#[tokio::test]
async fn cloud_processing_still_has_a_bounded_deadline_with_precise_diagnostics() {
    let (backend, _dir) = backend("whisper").await;
    let mut events = backend.subscribe();
    backend.start_dictation().await.unwrap();
    let error = backend
        .stop_dictation()
        .await
        .expect_err("cloud processing should retain its bounded deadline");
    assert_eq!(error.diagnostic_reason(), "processingDeadlineExceeded");
    let mut failure = None;
    while let Ok(event) = events.try_recv() {
        if let BackendEventKind::DictationStateChanged(snapshot) = event.kind {
            if snapshot.phase == DictationPhase::Failed {
                failure = Some(snapshot);
            }
        }
    }
    let failure = failure.expect("deadline must publish a diagnosable failure");
    assert_eq!(
        failure.failure_reason.as_deref(),
        Some("processingDeadlineExceeded")
    );
    assert!(failure.failure_stage.is_some());
    backend.shutdown().await.unwrap();
}
