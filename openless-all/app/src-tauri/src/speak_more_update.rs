//! Speak More's macOS release channel. No feed, key, URL or package bytes come from IPC.
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{ipc::Channel, Manager, Webview};
use tauri_plugin_updater::{Update, UpdaterExt};

const MAX_PRE_UPDATE_BACKUPS: usize = 5;
const BACKUP_CONFIG_FILES: &[&str] = &[
    "preferences.json",
    "vocabulary.json",
    "style_packs.json",
    "history.json",
];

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

pub(crate) fn backup_user_data_before_update(
    data_dir: &Path,
    target_version: &str,
) -> Result<PathBuf, String> {
    let backups_root = data_dir.join("backups");
    std::fs::create_dir_all(&backups_root).map_err(|e| e.to_string())?;
    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let sanitized_version: String = target_version
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let mut snapshot_dir =
        backups_root.join(format!("pre-update-{unix_secs}-to-{sanitized_version}"));
    if snapshot_dir.exists() {
        snapshot_dir = backups_root.join(format!(
            "pre-update-{unix_secs}-{}-to-{sanitized_version}",
            uuid::Uuid::new_v4().simple()
        ));
    }
    std::fs::create_dir_all(&snapshot_dir).map_err(|e| e.to_string())?;
    for file_name in BACKUP_CONFIG_FILES {
        let src = data_dir.join(file_name);
        if src.is_file() {
            std::fs::copy(&src, snapshot_dir.join(file_name)).map_err(|e| e.to_string())?;
        }
    }
    prune_old_pre_update_backups(&backups_root, MAX_PRE_UPDATE_BACKUPS)?;
    Ok(snapshot_dir)
}

fn prune_old_pre_update_backups(backups_root: &Path, keep: usize) -> Result<(), String> {
    let mut entries: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(backups_root)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if !name.starts_with("pre-update-") || !path.is_dir() {
                return None;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();
    if entries.len() <= keep {
        return Ok(());
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (_, stale_dir) in entries.into_iter().skip(keep) {
        let _ = std::fs::remove_dir_all(stale_dir);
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
    let expected = format!(
        "/2023liushuya-lab/speak-more-downloads/releases/download/v{}/SpeakMore-macOS-arm64.app.tar.gz",
        update.version
    );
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
    let target_version = update.version.clone();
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
    if let Ok(dir) = crate::persistence::data_dir() {
        if let Err(err) = backup_user_data_before_update(&dir, &target_version) {
            log::warn!("[updater] pre-update config backup skipped: {err}");
        }
    }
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

#[cfg(test)]
mod tests {
    use super::backup_user_data_before_update;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn pre_update_backup_copies_present_user_configs_and_prunes_oldest_snapshots() {
        let root: PathBuf = std::env::temp_dir().join(format!(
            "speak-more-update-backup-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("preferences.json"), b"{\"hotkey\":\"Fn\"}").unwrap();
        fs::write(root.join("vocabulary.json"), b"[\"SpeakMore\"]").unwrap();
        fs::write(root.join("ignored_secret.txt"), b"do-not-copy").unwrap();

        let snap = backup_user_data_before_update(&root, "0.1.0-beta.5").unwrap();
        assert!(snap.join("preferences.json").is_file());
        assert!(snap.join("vocabulary.json").is_file());
        assert!(!snap.join("style_packs.json").exists());
        assert!(!snap.join("ignored_secret.txt").exists());
        assert_eq!(
            fs::read_to_string(snap.join("vocabulary.json")).unwrap(),
            "[\"SpeakMore\"]"
        );

        let backups_root = root.join("backups");
        for i in 1..=7 {
            let extra = backups_root.join(format!("pre-update-100000{i}-to-0.1.0-beta.{i}"));
            fs::create_dir_all(&extra).unwrap();
        }
        let _latest = backup_user_data_before_update(&root, "0.1.0-beta.99").unwrap();
        let kept: Vec<_> = fs::read_dir(&backups_root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("pre-update-"))
            .collect();
        assert_eq!(kept.len(), 5);

        let _ = fs::remove_dir_all(&root);
    }
}
