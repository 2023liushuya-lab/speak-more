//! Speak More's macOS release channel. No feed, key, URL or package bytes come from IPC.
use serde::Serialize;
use std::time::Duration;
use tauri::{ipc::Channel, Manager, Webview};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Offer {
    rid: tauri::ResourceId,
    version: String,
    notes: Option<String>,
}

fn main_window(webview: &Webview) -> Result<(), String> {
    if webview.label() != "main" {
        return Err("仅主窗口可以更新。".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn speak_more_check_update(webview: Webview) -> Result<Option<Offer>, String> {
    main_window(&webview)?;
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    if !executable.ends_with("Contents/MacOS/openless") {
        return Err("请从安装好的 Speak More.app 检查更新。".into());
    }
    let updater = webview
        .updater_builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let Some(mut update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let expected = format!("/2023liushuya-lab/speak-more-downloads/releases/download/v{}/SpeakMore-macOS-arm64.app.tar.gz", update.version);
    if update.download_url.scheme() != "https"
        || update.download_url.host_str() != Some("github.com")
        || update.download_url.path() != expected
    {
        return Err("更新包地址与 Speak More 发布版本不匹配。".into());
    }
    update.timeout = Some(Duration::from_secs(300));
    Ok(Some(Offer {
        version: update.version.clone(),
        notes: update.body.clone(),
        rid: webview.resources_table().add(update),
    }))
}

#[tauri::command]
pub(crate) async fn speak_more_install_update(
    webview: Webview,
    core: crate::commands::CoreState<'_>,
    rid: tauri::ResourceId,
    progress: Channel<u64>,
) -> Result<(), String> {
    main_window(&webview)?;
    let update = webview
        .resources_table()
        .take::<Update>(rid)
        .map_err(|e| e.to_string())?;
    let mut received = 0u64;
    let mut last_percent = 0;
    let bytes = update
        .download(
            |chunk, total| {
                received += chunk as u64;
                if let Some(total) = total.filter(|n| *n > 0) {
                    let percent = (received.saturating_mul(100) / total).min(100);
                    if percent > last_percent {
                        let _ = progress.send(percent);
                        last_percent = percent;
                    }
                }
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    // The plugin has authenticated the bytes. Atomically exclude both active and new
    // voice/configuration work from bundle replacement through process restart.
    let lease = core
        .claim_service_configuration()
        .map_err(|_| "正在录音或处理任务，请结束后再更新。")?
        .ok_or("无法锁定语音会话，请稍后重试。")?;
    tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let app = webview.app_handle().clone();
    webview
        .app_handle()
        .run_on_main_thread(move || {
            let _lease = lease;
            if let Some(coordinator) =
                app.try_state::<std::sync::Arc<crate::coordinator::Coordinator>>()
            {
                coordinator.tauri_host().stop_native_capsule();
            }
            crate::prepare_for_restart(crate::restart_preparation::RestartIntent::Ordinary);
            app.restart();
        })
        .map_err(|e| e.to_string())
}
