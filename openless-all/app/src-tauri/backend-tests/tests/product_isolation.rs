// Execute the production fail-closed guard without starting Tauri or touching user data.
#[path = "../../src/product_isolation.rs"]
mod product_isolation;

#[test]
fn automatic_learning_toggle_persists_through_native_store_and_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    let store = openless_core::PreferencesStore::open(&path).unwrap();
    store.bind_host_projection(product_isolation::project_preferences).unwrap();
    let mut prefs = store.get();
    assert!(prefs.vocabulary_learning_enabled);
    assert!(prefs.vocabulary_learning_settings.auto_add);
    #[cfg(target_os = "macos")]
    assert_eq!(prefs.dictation_hotkey.primary, "Fn");
    store.set(prefs).unwrap();
    let reopened = openless_core::PreferencesStore::open(&path).unwrap();
    reopened.bind_host_projection(product_isolation::project_preferences).unwrap();
    assert!(reopened.get().vocabulary_learning_enabled);
    assert!(reopened.get().vocabulary_learning_settings.auto_add);
    let mut prefs = reopened.get();
    prefs.vocabulary_learning_enabled = false;
    prefs.vocabulary_learning_settings.auto_add = false;
    prefs.dictation_hotkey = openless_core::shared_types::ShortcutBinding {
        primary: "D".into(), modifiers: vec!["cmd".into(), "shift".into()],
    };
    let custom = prefs.dictation_hotkey.clone();
    reopened.set(prefs).unwrap();
    let restored = openless_core::PreferencesStore::open(&path).unwrap();
    restored.bind_host_projection(product_isolation::project_preferences).unwrap();
    assert!(!restored.get().vocabulary_learning_enabled);
    assert!(!restored.get().vocabulary_learning_settings.auto_add);
    assert_eq!(restored.get().dictation_hotkey, custom);
}

#[test]
fn product_host_projects_existing_ghost_keys_and_omni_without_rewriting_private_data() {
    use openless_core::shared_types::{HotkeyMode, PipelineMode, ShortcutBinding, UserPreferences};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("preferences.json");
    let mut old = UserPreferences::default();
    let dictation = ShortcutBinding {
        primary: "D".into(),
        modifiers: vec!["cmd".into(), "shift".into()],
    };
    old.dictation_hotkey = dictation.clone();
    old.hotkey.mode = HotkeyMode::Hold;
    old.translation_hotkey = dictation.clone();
    old.switch_style_hotkey = Some(dictation.clone());
    old.qa_hotkey = Some(dictation.clone());
    old.quick_note_hotkey = Some(dictation.clone());
    old.selection_polish_hotkey = Some(dictation.clone());
    old.coding_agent_enabled = true;
    old.testing_features_enabled = true;
    old.voice_activation_enabled = true;
    old.coding_agent_voice_hotkey = Some(dictation.clone());
    old.coding_agent_panel_hotkey = Some(dictation.clone());
    old.coding_agent_quick_hotkey = Some(dictation.clone());
    old.style_pack_hotkeys = vec![openless_core::shared_types::StylePackHotkey {
        pack_id: "test".into(),
        binding: dictation.clone(),
    }];
    old.multimodal_pipeline_enabled = true;
    old.pipeline_mode = PipelineMode::Multimodal;
    old.microphone_device_name = "preserved microphone".into();
    old.active_llm_provider = "preserved-provider".into();
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let store = openless_core::PreferencesStore::open(&path).unwrap();
    let before = std::fs::read(&path).unwrap();
    assert!(
        store.get().multimodal_pipeline_enabled,
        "Core default identity must leave other Hosts unchanged"
    );
    assert_eq!(store.get().hotkey.mode, HotkeyMode::Hold);
    store
        .bind_host_projection(product_isolation::project_preferences)
        .unwrap();
    let projected = store.get();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "binding/reading policy must not mutate disk or user vault"
    );
    assert_eq!(projected.dictation_hotkey, dictation);
    assert_eq!(projected.hotkey.mode, HotkeyMode::Toggle);
    assert!(!projected.multimodal_pipeline_enabled);
    assert_eq!(projected.pipeline_mode, PipelineMode::Traditional);
    assert!(!projected.voice_activation_enabled);
    assert_eq!(projected.microphone_device_name, "preserved microphone");
    assert_eq!(projected.active_llm_provider, "preserved-provider");
    assert!(
        openless_core::reject_hotkey_collisions(&projected).is_ok(),
        "retired ghost shortcuts must not create false conflicts"
    );
    let target = product_isolation::project_hotkey_target((&old).into());
    assert_eq!(target.dictation, dictation);
    assert_eq!(target.dictation_mode, HotkeyMode::Toggle);
    assert!(
        target.qa.is_none()
            && target.quick_note.is_none()
            && target.switch_style.is_none()
            && target.selection_polish.is_none()
    );
    assert!(target.translation.is_unassigned() && target.style_packs.is_empty());
    assert!(
        !target.coding_agent_enabled
            && target.coding_agent_voice.is_none()
            && target.coding_agent_panel.is_none()
            && target.coding_agent_quick.is_none()
    );
    assert!(target.open_app.is_some());
}
