#[cfg(test)]
use super::error;
use super::PrivateSyncSnapshot;
use crate::{BackendError, UserPreferences};
#[derive(Clone)]
pub struct DeviceRestore {
    pub snapshot: PrivateSyncSnapshot,
    pub warning: Option<String>,
}
const KEY_WARNING: &str = "云端录音快捷键在本机冲突或无法使用，已保留本机键；其他同步项已应用。";
pub fn reconcile_device_shortcut(
    preferences: &UserPreferences,
    mut snapshot: PrivateSyncSnapshot,
    platform_valid: bool,
) -> DeviceRestore {
    let mut candidate = preferences.clone();
    candidate.dictation_hotkey = snapshot.input_preferences.dictation_hotkey.clone();
    crate::sync_dictation_hotkey_legacy_fields(&mut candidate);
    let warning = if !platform_valid || crate::reject_hotkey_collisions(&candidate).is_err() {
        snapshot.input_preferences.dictation_hotkey = preferences.dictation_hotkey.clone();
        Some(KEY_WARNING.into())
    } else {
        None
    };
    DeviceRestore { snapshot, warning }
}
pub async fn apply_on_device<F, Fut>(
    preferences: &UserPreferences,
    desired: PrivateSyncSnapshot,
    expected: PrivateSyncSnapshot,
    platform_valid: bool,
    mut apply: F,
) -> Result<DeviceRestore, BackendError>
where
    F: FnMut(PrivateSyncSnapshot, PrivateSyncSnapshot) -> Fut,
    Fut: std::future::Future<Output = Result<(), BackendError>>,
{
    let mut result = reconcile_device_shortcut(preferences, desired, platform_valid);
    match apply(result.snapshot.clone(), expected.clone()).await {
        Ok(()) => Ok(result),
        Err(failure)
            if failure.message == "sync_restore_rolled_back"
                && result.warning.is_none()
                && result.snapshot.input_preferences.dictation_hotkey
                    != expected.input_preferences.dictation_hotkey =>
        {
            result.snapshot.input_preferences.dictation_hotkey =
                expected.input_preferences.dictation_hotkey.clone();
            apply(result.snapshot.clone(), expected).await?;
            result.warning = Some(KEY_WARNING.into());
            Ok(result)
        }
        Err(failure) => Err(failure),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receiving_device_keeps_its_key_when_cloud_key_clashes_without_changing_other_keys() {
        let mut preferences = UserPreferences::default();
        let conflicting = crate::shared_types::ShortcutBinding {
            primary: "F11".into(),
            modifiers: vec!["cmd".into(), "ctrl".into()],
        };
        preferences.open_app_hotkey = Some(conflicting.clone());
        assert!(crate::reject_hotkey_collisions(&preferences).is_ok());
        let snapshot = PrivateSyncSnapshot {
            vocabulary: vec!["keep".into()],
            prompt: "new prompt".into(),
            input_preferences: super::super::InputPreferences {
                dictation_hotkey: conflicting,
                audio_cue_on_record: false,
                cursor_context_enabled: true,
            },
        };
        let reconciled = reconcile_device_shortcut(&preferences, snapshot.clone(), true);
        assert_eq!(
            reconciled.snapshot.input_preferences.dictation_hotkey,
            preferences.dictation_hotkey
        );
        assert_eq!(reconciled.snapshot.prompt, snapshot.prompt);
        assert_eq!(reconciled.snapshot.vocabulary, snapshot.vocabulary);
        assert!(reconciled.warning.is_some());
    }
    #[tokio::test]
    async fn verified_runtime_rollback_retries_only_once_with_local_key() {
        let preferences = UserPreferences::default();
        let expected = PrivateSyncSnapshot {
            vocabulary: vec![],
            prompt: "old".into(),
            input_preferences: super::super::InputPreferences {
                dictation_hotkey: preferences.dictation_hotkey.clone(),
                audio_cue_on_record: true,
                cursor_context_enabled: false,
            },
        };
        let mut desired = expected.clone();
        desired.prompt = "new".into();
        desired.input_preferences.dictation_hotkey = crate::shared_types::ShortcutBinding {
            primary: "F11".into(),
            modifiers: vec!["cmd".into(), "ctrl".into()],
        };
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = calls.clone();
        let applied = apply_on_device(
            &preferences,
            desired,
            expected.clone(),
            true,
            move |value, _| {
                let calls = calls.clone();
                async move {
                    let mut calls = calls.lock().unwrap();
                    calls.push(value);
                    if calls.len() == 1 {
                        Err(error(
                            crate::BackendErrorCode::InvalidState,
                            "sync_restore_rolled_back",
                        ))
                    } else {
                        Ok(())
                    }
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(observed.lock().unwrap().len(), 2);
        assert_eq!(
            applied.snapshot.input_preferences.dictation_hotkey,
            expected.input_preferences.dictation_hotkey
        );
        assert_eq!(applied.snapshot.prompt, "new");
        assert!(applied.warning.is_some());
    }
}
