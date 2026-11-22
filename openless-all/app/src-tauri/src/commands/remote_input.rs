//! Host tray locale command retained after pruning the LAN phone remote-input server.

use super::*;

/// Sync the macOS UI language to the native tray menu.
#[tauri::command]
pub async fn set_remote_locale(
    app: AppHandle,
    locale: String,
) -> Result<(), String> {
    crate::set_tray_locale(locale);
    let refresh_app = app.clone();
    if let Err(err) = app.run_on_main_thread(move || {
        if let Err(err) = crate::refresh_tray_microphone_menu(&refresh_app) {
            log::warn!("[tray] refresh menu after locale change failed: {err}");
        }
    }) {
        log::warn!("[tray] dispatch locale refresh failed: {err}");
    }
    Ok(())
}
