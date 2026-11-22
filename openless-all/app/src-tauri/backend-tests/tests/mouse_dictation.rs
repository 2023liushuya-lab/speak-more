//! Run the production mouse monitor without loading Tauri's ASR native DLLs.
mod types {
    pub use openless_core::shared_types::ShortcutBinding;
}

mod shortcut_binding {
    pub use openless_core::binding_requires_mouse_hook;
}

// Only the shared event/error DTOs are used, never the stub's registration methods.
#[allow(dead_code)]
mod combo_hotkey {
    use std::sync::mpsc::Sender;
    use std::time::Instant;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ComboHotkeyEvent {
        Pressed { at: Instant },
        Released { at: Instant },
    }

    #[derive(Debug, thiserror::Error)]
    pub enum ComboHotkeyError {
        #[error("不支持的修饰键: {0}")]
        UnsupportedModifier(String),
        #[error("不支持的主键: {0}")]
        UnsupportedKey(String),
        #[error("注册全局快捷键失败: {0}")]
        RegisterFailed(String),
        #[error("初始化全局快捷键管理器失败: {0}")]
        ManagerInitFailed(String),
    }

    pub struct ComboHotkeyMonitor;

    impl ComboHotkeyMonitor {
        pub fn start(
            _binding: super::types::ShortcutBinding,
            _tx: Sender<ComboHotkeyEvent>,
        ) -> Result<Self, ComboHotkeyError> {
            Err(ComboHotkeyError::RegisterFailed(
                "Combo hotkeys are not available in isolated mouse tests".into(),
            ))
        }

        pub fn update_binding(
            &self,
            _binding: super::types::ShortcutBinding,
        ) -> Result<(), ComboHotkeyError> {
            Ok(())
        }
    }
}

#[allow(dead_code)]
#[path = "../../src/recording_companion.rs"]
mod recording_companion;

#[allow(dead_code)]
#[path = "../../src/mouse_dictation.rs"]
mod mouse_dictation;
