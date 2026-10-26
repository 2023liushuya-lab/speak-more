use super::*;
use crate::github_private_sync::device::apply_on_device;
#[tokio::test]
async fn cloud_key_conflict_preserves_device_key_and_applies_other_allowed_data() {
    let fixture = Fixture::new();
    let cloud_key = crate::shared_types::ShortcutBinding {
        primary: "F11".into(),
        modifiers: vec!["cmd".into(), "ctrl".into()],
    };
    let mut preferences = fixture.repo.preferences.get();
    preferences.open_app_hotkey = Some(cloud_key.clone());
    fixture.repo.preferences.set(preferences.clone()).unwrap();
    let expected = fixture.store.capture_private_preferences().unwrap();
    let mut desired = expected.clone();
    desired.input_preferences.dictation_hotkey = cloud_key;
    desired.prompt = "new synchronized prompt".into();
    desired.vocabulary = vec!["Exact Term".into()];
    desired.input_preferences.audio_cue_on_record = !expected.input_preferences.audio_cue_on_record;
    let store = &fixture.store;
    let result = apply_on_device(
        &preferences,
        desired,
        expected.clone(),
        true,
        move |desired, expected| async move {
            store
                .apply_private_preferences(desired, expected)
                .await
                .map_err(|error| {
                    BackendError::new(crate::BackendErrorCode::InvalidState, error.to_string())
                })
        },
    )
    .await
    .unwrap();
    assert!(result.warning.is_some());
    assert_eq!(
        fixture.store.capture_private_preferences().unwrap(),
        result.snapshot
    );
    assert_eq!(
        result.snapshot.input_preferences.dictation_hotkey,
        expected.input_preferences.dictation_hotkey
    );
    assert_eq!(result.snapshot.prompt, "new synchronized prompt");
    assert_eq!(result.snapshot.vocabulary, vec!["Exact Term"]);
    assert_eq!(
        fixture.repo.preferences.get().open_app_hotkey,
        preferences.open_app_hotkey
    );
}
#[tokio::test]
async fn native_registration_rollback_keeps_key_but_still_applies_prompt_and_dictionary() {
    let fixture = Fixture::new();
    let preferences = fixture.repo.preferences.get();
    let expected = fixture.store.capture_private_preferences().unwrap();
    let mut desired = expected.clone();
    desired.input_preferences.dictation_hotkey = crate::shared_types::ShortcutBinding {
        primary: "F11".into(),
        modifiers: vec!["cmd".into(), "ctrl".into()],
    };
    desired.prompt = "still apply other fields".into();
    desired.vocabulary = vec!["other term".into()];
    fixture.effects.failures.lock().unwrap().push_back(true);
    let store = &fixture.store;
    let result = apply_on_device(
        &preferences,
        desired,
        expected.clone(),
        true,
        move |desired, expected| async move {
            store
                .apply_private_preferences(desired, expected)
                .await
                .map_err(|error| {
                    BackendError::new(crate::BackendErrorCode::InvalidState, error.to_string())
                })
        },
    )
    .await
    .unwrap();
    assert!(result.warning.is_some());
    assert_eq!(
        result.snapshot.input_preferences.dictation_hotkey,
        expected.input_preferences.dictation_hotkey
    );
    assert_eq!(
        fixture.store.capture_private_preferences().unwrap(),
        result.snapshot
    );
    assert_eq!(result.snapshot.prompt, "still apply other fields");
    assert_eq!(result.snapshot.vocabulary, vec!["other term"]);
}
