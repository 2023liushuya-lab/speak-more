//! The macOS dispatch sequence. The parent owns the OS boundary and clipboard
//! restoration; this module never selects or activates a different target.
use super::*;

pub(crate) fn insert_guarded(
    text: &str,
    restore_clipboard_after_paste: bool,
    _paste_shortcut: PasteShortcut,
    target_current: impl Fn() -> bool,
    session_id: Option<uuid::Uuid>,
    target_bundle: Option<&str>,
) -> InsertStatus {
    if !target_current() {
        crate::failure_cases::record(
            crate::failure_cases::Phase::Dispatch,
            "dictationTargetChanged",
            session_id,
            target_bundle,
        );
        return InsertStatus::Failed;
    }
    if text.is_empty() {
        return InsertStatus::CopiedFallback;
    }
    if !matches!(
        crate::permissions::check_accessibility(),
        crate::permissions::PermissionStatus::Granted
    ) {
        crate::failure_cases::record(
            crate::failure_cases::Phase::Dispatch,
            "accessibilityDenied",
            session_id,
            target_bundle,
        );
        return InsertStatus::Failed;
    }
    if crate::unicode_keystroke::is_secure_input_enabled() {
        crate::failure_cases::record(
            crate::failure_cases::Phase::Dispatch,
            "secureInputActive",
            session_id,
            target_bundle,
        );
        return InsertStatus::Failed;
    }
    let restore_plan = match copy_to_clipboard_with_restore_plan(text) {
        Ok(plan) => plan,
        Err(err) => {
            crate::failure_cases::record(
                crate::failure_cases::Phase::Dispatch,
                "clipboardWriteFailed",
                session_id,
                target_bundle,
            );
            log::error!("[insertion] clipboard write failed: {}", err);
            return InsertStatus::Failed;
        }
    };
    if let Err(err) = simulate_paste_with_target(target_current) {
        crate::failure_cases::record(
            crate::failure_cases::Phase::Dispatch,
            "pasteDispatchFailed",
            session_id,
            target_bundle,
        );
        log::warn!("[insertion] simulated paste failed: {}", err);
        let (restore_id, original) = remember_pending_clipboard_restore_generation(
            restore_plan.previous_text.clone(),
            restore_plan.previous_generation,
            restore_plan.generation,
            true,
        );
        restore_clipboard_after_delay(restore_plan, original, restore_id, Duration::ZERO);
        return InsertStatus::Failed;
    }
    if restore_clipboard_after_paste {
        schedule_clipboard_restore(restore_plan);
    }
    insertion_success_status()
}
