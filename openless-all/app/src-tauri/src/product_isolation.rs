//! Fail closed until this fork owns its update feed and three-document sync schema.
//! Deliberately not a preference: user/imported settings cannot enable upstream services.
pub(crate) const ISOLATED_ACCEPTANCE_BUILD: bool = true;

pub(crate) fn require_updater() -> Result<(), String> {
    if ISOLATED_ACCEPTANCE_BUILD {
        return Err(
            "Speak More: updates unavailable until an independent feed is configured".into(),
        );
    }
    Ok(())
}

pub(crate) fn require_cloud_sync() -> Result<(), openless_core::BackendError> {
    if ISOLATED_ACCEPTANCE_BUILD {
        return Err(openless_core::BackendError::new(
            openless_core::BackendErrorCode::Unsupported,
            "Speak More: cloud sync unavailable until the three-document schema is configured",
        ));
    }
    Ok(())
}

/// Product policy is a read projection, not a vault/prefs migration. Imported or
/// restored legacy fields cannot activate hidden features in this native Host.
pub(crate) fn project_preferences(preferences: &mut openless_core::shared_types::UserPreferences) {
    if !ISOLATED_ACCEPTANCE_BUILD {
        return;
    }
    use openless_core::shared_types::{HotkeyMode, PipelineMode, ShortcutBinding};
    preferences.hotkey.mode = HotkeyMode::Toggle;
    preferences.qa_hotkey = None;
    preferences.qa_companion_key.clear();
    preferences.quick_note_hotkey = None;
    preferences.translation_hotkey = ShortcutBinding::unassigned();
    preferences.switch_style_hotkey = None;
    preferences.selection_polish_hotkey = None;
    preferences.style_pack_hotkeys.clear();
    preferences.selection_voice_enabled = false;
    preferences.voice_edit_enabled = false;
    preferences.coding_agent_enabled = false;
    preferences.coding_agent_voice_hotkey = None;
    preferences.coding_agent_panel_hotkey = None;
    preferences.coding_agent_quick_hotkey = None;
    preferences.voice_activation_enabled = false;
    preferences.voice_activation_wake_enabled = false;
    preferences.voice_activation_finish_enabled = false;
    preferences.voice_activation_timeout_enabled = false;
    preferences.silence_auto_stop_enabled = false;
    preferences.record_audio_for_debug = false;
    preferences.stable_transcription_enabled = false;
    preferences.low_latency_dictation_enabled = false;
    // The product now exposes automatic word learning. Legacy hidden/manual
    // learning remains disabled unless the user explicitly selects auto-add.
    preferences.vocabulary_learning_enabled &= preferences.vocabulary_learning_settings.auto_add;
    preferences.streaming_insert = false;
    preferences.capsule_transcript_enabled = false;
    preferences.show_capsule = true;
    preferences.capsule_style = openless_core::shared_types::CapsuleStyle::Classic;
    preferences.multimodal_pipeline_enabled = false;
    preferences.pipeline_mode = PipelineMode::Traditional;
}

/// Re-apply policy even to explicit runtime targets during restore/compensation.
pub(crate) fn project_hotkey_target(
    mut target: openless_core::HotkeyRuntimeTarget,
) -> openless_core::HotkeyRuntimeTarget {
    if !ISOLATED_ACCEPTANCE_BUILD {
        return target;
    }
    target.dictation_mode = openless_core::shared_types::HotkeyMode::Toggle;
    target.qa = None;
    target.qa_companion_key.clear();
    target.quick_note = None;
    target.translation = openless_core::shared_types::ShortcutBinding::unassigned();
    target.switch_style = None;
    target.selection_polish = None;
    target.style_packs.clear();
    target.coding_agent_enabled = false;
    target.coding_agent_voice = None;
    target.coding_agent_panel = None;
    target.coding_agent_quick = None;
    target
}

#[cfg(test)]
mod tests {
    #[test]
    fn legacy_siri_projects_to_interactive_classic() {
        use openless_core::shared_types::{CapsuleStyle, UserPreferences};
        let mut saved = UserPreferences::default();
        saved.capsule_style = CapsuleStyle::Siri;
        let mut runtime = saved.clone();
        super::project_preferences(&mut runtime);
        assert!(runtime.show_capsule);
        assert_eq!(runtime.capsule_style, CapsuleStyle::Classic);
        assert_eq!(saved.capsule_style, CapsuleStyle::Siri);
    }

    #[test]
    fn retired_hidden_recording_preferences_cannot_bypass_product_privacy() {
        let mut prefs = openless_core::shared_types::UserPreferences::default();
        prefs.record_audio_for_debug = true;
        prefs.stable_transcription_enabled = true;
        prefs.low_latency_dictation_enabled = true;
        prefs.vocabulary_learning_enabled = true;
        prefs.vocabulary_learning_settings.auto_add = false;
        prefs.show_capsule = false;
        let microphone = prefs.microphone_device_name.clone();
        let shortcut = prefs.dictation_hotkey.clone();
        super::project_preferences(&mut prefs);
        assert!(!prefs.record_audio_for_debug);
        assert!(!prefs.stable_transcription_enabled);
        assert!(!prefs.low_latency_dictation_enabled);
        assert!(!prefs.vocabulary_learning_enabled);
        assert!(prefs.show_capsule);
        assert_eq!(prefs.microphone_device_name, microphone);
        assert_eq!(prefs.dictation_hotkey, shortcut);
    }

    #[test]
    fn acceptance_services_fail_closed() {
        assert!(super::require_updater().is_err());
        assert_eq!(
            super::require_cloud_sync().unwrap_err().code,
            openless_core::BackendErrorCode::Unsupported
        );
    }

    #[test]
    fn explicit_automatic_word_learning_survives_product_projection() {
        let mut prefs = openless_core::shared_types::UserPreferences::default();
        assert!(prefs.vocabulary_learning_enabled);
        assert!(prefs.vocabulary_learning_settings.auto_add);
        super::project_preferences(&mut prefs);
        assert!(prefs.vocabulary_learning_enabled);
        assert!(prefs.vocabulary_learning_settings.auto_add);
        prefs.vocabulary_learning_enabled = false;
        super::project_preferences(&mut prefs);
        assert!(!prefs.vocabulary_learning_enabled);
    }
}
