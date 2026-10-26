use super::*;
#[tokio::test]
async fn product_service_configuration_blocks_writes_until_native_cleanup_finishes() {
    let dir = TestDataDir::new("product-config-admission");
    let backend = backend_with_dictation_engine(dir.path().into(), Arc::new(FakeEngine));
    backend.start().await.unwrap();
    let channel = backend.create_channel(ChannelKind::Llm, "custom".into(), "fixture".into()).await.unwrap();
    backend.preferences.bind_host_projection(|_| {}).unwrap();
    backend.voice_sessions.bind_configuration_starts(&backend.runtime_start_work);
    let key = crate::CredentialKey::new(crate::CredentialNamespace::Llm, Some(channel.clone()), "ark.endpoint").unwrap();
    let before = backend.list_channels(ChannelKind::Llm).await.unwrap();
    let claim = backend.claim_service_configuration().unwrap();
    assert_eq!(backend.reserve_dictation_session(false, DictationOutputTarget::ForegroundApp, None).err().unwrap().code, BackendErrorCode::Busy);
    assert!(backend.runtime_start_work.acquire().is_err());
    drop(claim);
    let session = SessionId::new();
    backend.voice_sessions.acquire(session, crate::voice_session::VoiceSessionKind::Dictation).unwrap();
    let native = backend.voice_sessions.hold_resources(session).unwrap();
    for cancelled in [false, true] {
        if cancelled { backend.voice_sessions.release(session); }
        assert_eq!(backend.set_credential(key.clone(), crate::SecretValue::new("https://fixture.invalid/v1")).await.unwrap_err().code, BackendErrorCode::Busy);
        assert!(backend.read_credential(key.clone()).await.unwrap().is_none());
        assert_eq!(backend.set_channel_enabled(ChannelKind::Llm, channel.clone(), false).await.unwrap_err().code, BackendErrorCode::Busy);
        assert_eq!(backend.set_active_provider(ProviderSlot::Llm, channel.clone()).await.unwrap_err().code, BackendErrorCode::Busy);
        assert_eq!(serde_json::to_value(backend.list_channels(ChannelKind::Llm).await.unwrap()).unwrap(), serde_json::to_value(&before).unwrap());
    }
    drop(native);
    backend.set_credential(key.clone(), crate::SecretValue::new("https://fixture.invalid/v1")).await.unwrap();
    assert!(backend.read_credential(key).await.unwrap().is_some());
    backend.set_channel_enabled(ChannelKind::Llm, channel, false).await.unwrap();
}
