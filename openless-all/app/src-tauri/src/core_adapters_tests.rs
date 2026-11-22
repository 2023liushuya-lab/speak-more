use super::*;

#[cfg(target_os = "windows")]
#[test]
fn foundry_notices_publish_before_transcription_finishes_and_stop_after_release() {
    use crate::asr::local::foundry_runtime::FoundryFallbackNotice;
    let directory =
        std::env::temp_dir().join(format!("openless-foundry-notice-{}", uuid::Uuid::new_v4()));
    let backend = Arc::new(
        openless_core::OpenLessBackend::new(
            openless_core::BackendConfig {
                data_dir: directory.clone(),
                ..Default::default()
            },
            openless_core::BackendDependencies::unsupported(),
        )
        .unwrap(),
    );
    let slot = backend_slot();
    *slot.lock() = Some(Arc::downgrade(&backend));
    let session_id = SessionId::new();
    let released = Arc::new(AtomicBool::new(false));
    let callback = foundry_transcription_notices(slot, session_id, Arc::clone(&released));
    let mut events = backend.subscribe();
    for notice in [
        FoundryFallbackNotice::SwitchingToCpu,
        FoundryFallbackNotice::DownloadingCpu,
    ] {
        callback(notice);
        let event = events
            .try_recv()
            .expect("native notice must reach the UI while transcription is still pending");
        assert_eq!(event.session_id, Some(session_id));
        assert!(matches!(event.kind,
            openless_core::BackendEventKind::Notification(ref payload)
                if payload.message == notice.message()));
    }
    released.store(true, Ordering::Release);
    callback(FoundryFallbackNotice::DownloadingCpu);
    assert_eq!(
        events.try_recv().unwrap_err(),
        openless_core::EventRecvError::Empty
    );
    drop(backend);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn optional_recording_preparation_failure_keeps_microphone_options_usable() {
    // Replace only the filesystem/output-mute boundaries here; don't start a real microphone
    // or change system volume. Both 1.x preparations are allowed to fail, and their results
    // must still be handed to Recorder::start.
    let mut options = Vec::new();
    for (archive_fails, mute_fails) in [(true, false), (false, true), (true, true)] {
        let archive_result = if archive_fails {
            Err("recordings directory cannot be created")
        } else {
            Ok(Some(PathBuf::from("fixture.wav")))
        };
        let (archive, mute) = prepare_recording_options(archive_result, true, || {
            if mute_fails {
                Err("default render endpoint is unavailable".to_string())
            } else {
                Ok(())
            }
        });
        options.push((archive.is_some(), mute.is_some()));
    }
    assert_eq!(
        options,
        vec![(false, true), (true, false), (false, false)],
        "optional effects must not prevent capture"
    );
}

#[test]
fn optional_recording_preparation_preserves_guard_ownership_and_disabled_behavior() {
    struct MuteGuard(Arc<AtomicU64>);
    impl Drop for MuteGuard {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let restored = Arc::new(AtomicU64::new(0));
    let path = PathBuf::from("fixture.wav");
    let (archive, mute) =
        prepare_recording_options(Ok::<_, String>(Some(path.clone())), true, || {
            Ok(MuteGuard(Arc::clone(&restored)))
        });
    assert_eq!(archive, Some(path.clone()));
    assert_eq!(restored.load(Ordering::SeqCst), 0);
    // A successful guard must be handed to the recording resources, not restore the volume early at the end of preparation.
    drop(mute);
    assert_eq!(restored.load(Ordering::SeqCst), 1);
    let (archive, mute) =
        prepare_recording_options(Ok::<_, String>(None), false, || -> Result<(), String> {
            panic!("disabled muting must not call the platform")
        });
    assert!(archive.is_none());
    assert!(mute.is_none());
    let (archive, mute) = prepare_recording_options(
        Ok::<_, String>(Some(path.clone())),
        false,
        || -> Result<(), String> { panic!("disabled muting must not call the platform") },
    );
    assert_eq!(archive, Some(path));
    assert!(mute.is_none());
}

#[test]
fn native_callback_tasks_run_on_the_tauri_host_runtime() {
    use openless_core::TaskSpawner;

    // The application executor is alive, but cpal callbacks and native
    // destructors run on ordinary OS threads without Tokio's thread-local
    // context. Test that boundary instead of calling spawn inside tokio::test.
    let _host_runtime = tauri::async_runtime::handle();
    let (completed, completion) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        TauriTaskSpawner.spawn(Box::pin(async move {
            // A timer also proves the task has the host's runtime services,
            // not merely a manually polled future on the callback thread.
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            completed.send(()).unwrap();
        }));
    })
    .join()
    .unwrap();
    assert_eq!(
        completion.recv_timeout(std::time::Duration::from_secs(2)),
        Ok(()),
        "native audio/cancellation work must not be dropped outside Tokio threads"
    );
}

#[cfg(not(mobile))]
#[derive(Default)]
struct TestSelectionPlatformBridge {
    capture_calls: std::sync::atomic::AtomicUsize,
    apply_calls: Mutex<Vec<(String, String, bool)>>,
    revert_calls: Mutex<usize>,
}

#[cfg(not(mobile))]
impl SelectionPlatformBridge for TestSelectionPlatformBridge {
    fn capture(
        &self,
    ) -> Result<
        (
            openless_core::SelectionCapture,
            crate::selection::SelectionInsertionTarget,
        ),
        BackendError,
    > {
        self.capture_calls
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok((
            openless_core::SelectionCapture {
                text: "source".to_string(),
                source_app: Some("Editor".to_string()),
            },
            crate::selection::SelectionInsertionTarget::default(),
        ))
    }

    fn apply(
        &self,
        _target: &crate::selection::SelectionInsertionTarget,
        source_text: &str,
        replacement_text: &str,
        reactivate: bool,
    ) -> Result<InsertOutcome, BackendError> {
        self.apply_calls.lock().push((
            source_text.to_string(),
            replacement_text.to_string(),
            reactivate,
        ));
        Ok(InsertOutcome::Inserted)
    }

    fn revert(
        &self,
        _target: &crate::selection::SelectionInsertionTarget,
    ) -> Result<InsertOutcome, BackendError> {
        *self.revert_calls.lock() += 1;
        Ok(InsertOutcome::Inserted)
    }
}

struct IgnoreTextStreamSink;

#[test]
fn local_asr_keep_loaded_delay_distinguishes_immediate_finite_and_forever() {
    assert_eq!(
        super::local_asr_release_delay(0),
        Some(std::time::Duration::ZERO)
    );
    assert_eq!(
        super::local_asr_release_delay(300),
        Some(std::time::Duration::from_secs(300))
    );
    assert_eq!(
        super::local_asr_release_delay(openless_core::LOCAL_ASR_KEEP_LOADED_FOREVER_SECS),
        None
    );
}

#[cfg(target_os = "windows")]
#[tokio::test]
async fn windows_preload_requires_the_requested_model_to_be_prepared() {
    use openless_core::{LocalAsrRuntime, LocalAsrTarget, ModelRuntimeAdapter};

    let adapter = TauriLocalAsrRuntimeAdapter::new(TauriNativeAsrDependencies::new(
        Arc::new(crate::asr::local::FoundryLocalRuntime::new()),
        Arc::new(crate::asr::local::SherpaOnnxRuntime::new()),
    ));
    // This is the production adapter's real unprepared state; a standalone preload call must
    // not fake success nor claim the whole Windows runtime Unsupported. The test does not
    // download/load device models.
    for runtime in [LocalAsrRuntime::Foundry, LocalAsrRuntime::SherpaOnnx] {
        let target = LocalAsrTarget::parse(runtime, runtime.default_model()).unwrap();
        let error = adapter
            .preload(target, PathBuf::new(), runtime.provider_id().to_string())
            .await
            .unwrap_err();
        assert_eq!(error.code, BackendErrorCode::InvalidState);
    }
}

#[cfg(target_os = "windows")]
#[tokio::test]
async fn windows_scheduled_release_invalidation_is_runtime_scoped() {
    use openless_core::{LocalAsrRuntime, ModelRuntimeAdapter};

    let adapter = TauriLocalAsrRuntimeAdapter::new(TauriNativeAsrDependencies::new(
        Arc::new(crate::asr::local::FoundryLocalRuntime::new()),
        Arc::new(crate::asr::local::SherpaOnnxRuntime::new()),
    ));
    let stale_foundry_generation = adapter.native.foundry_generation.load(Ordering::Acquire);
    adapter.invalidate_scheduled_release(LocalAsrRuntime::Foundry);
    assert_eq!(adapter.native.foundry_generation.load(Ordering::Acquire), 1);
    assert_eq!(adapter.native.sherpa_generation.load(Ordering::Acquire), 0);
    assert!(!adapter
        .native
        .foundry
        .release_if_generation(
            adapter.native.foundry_generation.as_ref(),
            stale_foundry_generation,
        )
        .await
        .unwrap());
    adapter.invalidate_scheduled_release(LocalAsrRuntime::SherpaOnnx);
    assert_eq!(adapter.native.foundry_generation.load(Ordering::Acquire), 1);
    assert_eq!(adapter.native.sherpa_generation.load(Ordering::Acquire), 1);
}

#[tokio::test]
async fn input_source_preparation_skips_one_shot_and_degrades_on_tis_failure() {
    let (previous, streaming) = prepare_streaming_input_source(false, || async {
        panic!("one-shot insertion must not access TIS");
        #[allow(unreachable_code)]
        Ok::<Option<u8>, &str>(Some(1))
    })
    .await;
    assert_eq!(previous, None);
    assert!(!streaming);
    let (previous, streaming) = prepare_streaming_input_source(true, || async {
        Err::<Option<u8>, _>("TIS select failed")
    })
    .await;
    assert_eq!(previous, None);
    assert!(!streaming);
    assert_eq!(
        prepare_streaming_input_source(true, || async { Ok::<_, &str>(Some(7_u8)) }).await,
        (Some(7), true)
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn legacy_runtime_rejects_prepare_and_preload_without_any_engine() {
    use openless_core::{LocalAsrRuntime, LocalAsrTarget, ModelRuntimeAdapter};
    let adapter = TauriLocalAsrRuntimeAdapter::new(TauriNativeAsrDependencies::new());
    let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "qwen3-asr-0.6b").unwrap();
    let error = adapter
        .prepare(
            target.clone(),
            openless_core::FoundryRuntimeSource::Auto,
            PathBuf::new(),
            Arc::new(|_| {}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, BackendErrorCode::Unsupported);
    let error = adapter
        .preload(target, PathBuf::new(), "local-qwen3-c".into())
        .await
        .unwrap_err();
    assert_eq!(error.code, BackendErrorCode::Unsupported);
}

impl TextStreamSink for IgnoreTextStreamSink {
    fn publish(&self, _chunk: TextStreamChunk) -> Result<(), BackendError> {
        Ok(())
    }
}

#[test]
fn insertion_status_mapping_preserves_fallback_and_failure_semantics() {
    assert_eq!(
        map_insert_status(crate::types::InsertStatus::Inserted).unwrap(),
        InsertOutcome::Inserted
    );
    assert_eq!(
        map_insert_status(crate::types::InsertStatus::CopiedFallback).unwrap(),
        InsertOutcome::CopiedFallback
    );
    assert_eq!(
        map_insert_status(crate::types::InsertStatus::PasteSent).unwrap(),
        InsertOutcome::PasteSent
    );
    assert_eq!(
        map_insert_status(crate::types::InsertStatus::Failed)
            .unwrap_err()
            .code,
        BackendErrorCode::Platform
    );
}

#[test]
fn platform_permission_mapping_preserves_every_legacy_state() {
    let cases = [
        (
            crate::permissions::PermissionStatus::Granted,
            openless_core::PermissionState::Granted,
        ),
        (
            crate::permissions::PermissionStatus::Denied,
            openless_core::PermissionState::Denied,
        ),
        (
            crate::permissions::PermissionStatus::NotDetermined,
            openless_core::PermissionState::Unknown,
        ),
        (
            crate::permissions::PermissionStatus::Restricted,
            openless_core::PermissionState::Restricted,
        ),
        (
            crate::permissions::PermissionStatus::NotApplicable,
            openless_core::PermissionState::Unsupported,
        ),
        (
            crate::permissions::PermissionStatus::NoDevice,
            openless_core::PermissionState::NoDevice,
        ),
    ];

    for (legacy, core) in cases {
        assert_eq!(map_permission_state(legacy), core);
    }
}

#[cfg(not(mobile))]
#[tokio::test]
async fn cancelled_selection_target_rejects_an_unpolled_apply() {
    let bridge = Arc::new(TestSelectionPlatformBridge::default());
    let runtime = TauriSelectionRuntime::with_bridge(bridge.clone());
    let session_id = SessionId::new();
    openless_core::SelectionRuntimeAdapter::capture(&runtime, session_id, None)
        .await
        .unwrap();

    let pending_apply = openless_core::SelectionRuntimeAdapter::apply(
        &runtime,
        session_id,
        "source".to_string(),
        "replacement".to_string(),
    );
    openless_core::SelectionRuntimeAdapter::cancel(&runtime, session_id)
        .await
        .unwrap();

    let error = pending_apply.await.unwrap_err();
    assert_eq!(error.code, BackendErrorCode::Cancelled);
    assert!(bridge.apply_calls.lock().is_empty());
}

#[cfg(not(mobile))]
#[tokio::test]
async fn direct_selection_apply_does_not_reactivate_the_capture_target() {
    let bridge = Arc::new(TestSelectionPlatformBridge::default());
    let runtime = TauriSelectionRuntime::with_bridge(bridge.clone());
    let session_id = SessionId::new();
    openless_core::SelectionRuntimeAdapter::capture(&runtime, session_id, None)
        .await
        .unwrap();

    openless_core::SelectionRuntimeAdapter::apply(
        &runtime,
        session_id,
        "source".to_string(),
        "replacement".to_string(),
    )
    .await
    .unwrap();

    assert_eq!(
        bridge.apply_calls.lock().as_slice(),
        &[("source".to_string(), "replacement".to_string(), false)]
    );
}

#[cfg(not(mobile))]
#[tokio::test]
async fn a_new_selection_capture_invalidates_the_previous_target() {
    let bridge = Arc::new(TestSelectionPlatformBridge::default());
    let runtime = TauriSelectionRuntime::with_bridge(bridge.clone());
    let previous_session = SessionId::new();
    let current_session = SessionId::new();
    openless_core::SelectionRuntimeAdapter::capture(&runtime, previous_session, None)
        .await
        .unwrap();
    openless_core::SelectionRuntimeAdapter::capture(&runtime, current_session, None)
        .await
        .unwrap();

    let error = openless_core::SelectionRuntimeAdapter::apply(
        &runtime,
        previous_session,
        "source".to_string(),
        "stale replacement".to_string(),
    )
    .await
    .unwrap_err();

    assert_eq!(error.code, BackendErrorCode::Cancelled);
    assert!(bridge.apply_calls.lock().is_empty());
}

#[cfg(not(mobile))]
#[tokio::test]
async fn preview_selection_apply_reactivates_the_capture_target() {
    let bridge = Arc::new(TestSelectionPlatformBridge::default());
    let runtime = TauriSelectionRuntime::with_bridge(bridge.clone());
    let session_id = SessionId::new();
    openless_core::SelectionRuntimeAdapter::capture(&runtime, session_id, None)
        .await
        .unwrap();
    openless_core::SelectionRuntimeAdapter::prepare_preview(&runtime, session_id)
        .await
        .unwrap();

    openless_core::SelectionRuntimeAdapter::apply(
        &runtime,
        session_id,
        "source".to_string(),
        "replacement".to_string(),
    )
    .await
    .unwrap();

    assert_eq!(
        bridge.apply_calls.lock().as_slice(),
        &[("source".to_string(), "replacement".to_string(), true)]
    );
}

#[cfg(not(mobile))]
#[tokio::test]
async fn cancelled_selection_target_rejects_apply_and_revert() {
    let bridge = Arc::new(TestSelectionPlatformBridge::default());
    let runtime = TauriSelectionRuntime::with_bridge(bridge.clone());
    let session_id = SessionId::new();
    openless_core::SelectionRuntimeAdapter::capture(&runtime, session_id, None)
        .await
        .unwrap();
    openless_core::SelectionRuntimeAdapter::cancel(&runtime, session_id)
        .await
        .unwrap();

    let apply_error = openless_core::SelectionRuntimeAdapter::apply(
        &runtime,
        session_id,
        "source".to_string(),
        "replacement".to_string(),
    )
    .await
    .unwrap_err();
    let revert_error = openless_core::SelectionRuntimeAdapter::revert(&runtime, session_id)
        .await
        .unwrap_err();

    assert_eq!(apply_error.code, BackendErrorCode::Cancelled);
    assert_eq!(revert_error.code, BackendErrorCode::Cancelled);
    assert!(bridge.apply_calls.lock().is_empty());
    assert_eq!(*bridge.revert_calls.lock(), 0);
}

#[cfg(not(mobile))]
#[tokio::test]
async fn duplicate_selection_capture_does_not_replace_the_original_target() {
    let bridge = Arc::new(TestSelectionPlatformBridge::default());
    let runtime = TauriSelectionRuntime::with_bridge(bridge.clone());
    let session_id = SessionId::new();
    openless_core::SelectionRuntimeAdapter::capture(&runtime, session_id, None)
        .await
        .unwrap();

    let error = openless_core::SelectionRuntimeAdapter::capture(&runtime, session_id, None)
        .await
        .unwrap_err();
    openless_core::SelectionRuntimeAdapter::apply(
        &runtime,
        session_id,
        "source".to_string(),
        "replacement".to_string(),
    )
    .await
    .expect("the original target should remain active");

    assert_eq!(error.code, BackendErrorCode::Busy);
    assert_eq!(
        bridge
            .capture_calls
            .load(std::sync::atomic::Ordering::Acquire),
        2
    );
    assert_eq!(bridge.apply_calls.lock().len(), 1);
}

#[cfg(not(mobile))]
#[tokio::test]
async fn selection_revert_is_delegated_once_to_the_platform_bridge() {
    let bridge = Arc::new(TestSelectionPlatformBridge::default());
    let runtime = TauriSelectionRuntime::with_bridge(bridge.clone());
    let session_id = SessionId::new();
    openless_core::SelectionRuntimeAdapter::capture(&runtime, session_id, None)
        .await
        .unwrap();

    let outcome = openless_core::SelectionRuntimeAdapter::revert(&runtime, session_id)
        .await
        .unwrap();

    assert_eq!(outcome, InsertOutcome::Inserted);
    assert_eq!(*bridge.revert_calls.lock(), 1);
}
