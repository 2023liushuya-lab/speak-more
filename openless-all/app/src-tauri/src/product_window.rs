use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Window, Manager, Emitter, Runtime};
static PROMPT_DIRTY: AtomicBool = AtomicBool::new(false);
static EXIT_CONFIRMED: AtomicBool = AtomicBool::new(false);
pub fn prompt_dirty() -> bool { PROMPT_DIRTY.load(Ordering::Acquire) }
pub fn needs_exit_confirmation<R: Runtime>(app: &AppHandle<R>) -> bool {
    !EXIT_CONFIRMED.load(Ordering::Acquire) && (prompt_dirty() || app.try_state::<std::sync::Arc<openless_core::OpenLessBackend>>()
        .is_some_and(|core|core.pending_temporary_result_count() > 0))
}
pub fn request_exit_confirmation<R: Runtime>(app: &AppHandle<R>) {
    crate::show_main_window(app);
    let count = app.try_state::<std::sync::Arc<openless_core::OpenLessBackend>>()
        .map(|core|core.pending_temporary_result_count()).unwrap_or(0);
    let _ = app.emit("product:exit-requested", count);
}
#[tauri::command]
pub fn confirm_product_exit(app: AppHandle, window: Window) -> Result<(), String> {
    if window.label() != "main" { return Err("main window required".into()); }
    EXIT_CONFIRMED.store(true, Ordering::Release);
    app.exit(0);
    Ok(())
}
#[tauri::command]
pub fn set_prompt_close_guard(window: Window, dirty: bool) -> Result<(), String> {
    if window.label() != "main" { return Err("main window required".into()); }
    PROMPT_DIRTY.store(dirty, Ordering::Release);
    Ok(())
}
#[tauri::command]
pub fn complete_product_window_close(app: AppHandle, window: Window) -> Result<(), String> {
    if window.label() != "main" { return Err("main window required".into()); }
    crate::hide_main_window(&app);
    Ok(())
}
