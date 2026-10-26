//! Native lifetime controller. Unlock secrets remain process-only; checkpoint is allowlisted data.
use super::*;
use once_cell::sync::Lazy;
use openless_core::github_private_sync::{
    GhPrivateRepoTransport, PrivateSyncResult, PrivateSyncSession, PrivateSyncSnapshot,
    PrivateSyncStatus, SyncChoice, SyncResolution,
};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
static SESSION: Lazy<Mutex<PrivateSyncSession>> =
    Lazy::new(|| Mutex::new(PrivateSyncSession::default()));
static STATE_PATH: Lazy<Mutex<Option<std::path::PathBuf>>> = Lazy::new(|| Mutex::new(None));
static OPERATION: Lazy<tokio::sync::Mutex<()>> = Lazy::new(|| tokio::sync::Mutex::new(()));
static WORKER_STARTED: AtomicBool = AtomicBool::new(false);
fn initialize(core: &openless_core::OpenLessBackend) -> Result<(), String> {
    let mut path = STATE_PATH.lock();
    if path.is_none() {
        let target = core.config().data_dir.join("private-sync-state.v2.json");
        *SESSION.lock() =
            PrivateSyncSession::load_checkpoint(&target).map_err(|error| error.message)?;
        *path = Some(target);
    }
    Ok(())
}
fn persist() -> Result<(), String> {
    let path = STATE_PATH.lock().clone().ok_or("同步状态尚未初始化")?;
    let mut session = SESSION.lock();
    match session.save_checkpoint(&path) {
        Ok(()) => Ok(()),
        Err(failure) => {
            session.note_failure(&failure, chrono::Utc::now().timestamp());
            Err(failure.message)
        }
    }
}
fn publish(app: &AppHandle) {
    if let Some(session) = SESSION.try_lock() {
        let _ = app.emit_to("main", "private-sync:status", session.status());
    }
}
fn recording_busy(core: &openless_core::OpenLessBackend) -> bool {
    matches!(
        core.snapshot().dictation.phase,
        openless_core::DictationPhase::Starting
            | openless_core::DictationPhase::Recording
            | openless_core::DictationPhase::Transcribing
            | openless_core::DictationPhase::Polishing
            | openless_core::DictationPhase::Inserting
    )
}
async fn execute(
    core: Arc<openless_core::OpenLessBackend>,
    snapshot: PrivateSyncSnapshot,
    resolution: Option<SyncResolution>,
    choice: Option<SyncChoice>,
) -> Result<PrivateSyncResult, String> {
    if recording_busy(&core) {
        return Err("正在录音或处理文字，同步将等待本次输入结束；本机内容仍保留。".into());
    }
    if core.get_private_sync_snapshot().map_err(|e| e.message)? != snapshot {
        return Err("本机偏好已变化，请重新比较后再同步。".into());
    }
    let local = snapshot.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let mut session = SESSION.lock();
        if resolution.is_some() {
            session.sync_resolved(snapshot, resolution, &GhPrivateRepoTransport)
        } else {
            session.sync(snapshot, choice, &GhPrivateRepoTransport)
        }
    })
    .await
    .map_err(|_| "同步任务中断，请重新读取云端核对。".to_string())?;
    persist()?;
    let mut result = outcome.map_err(|error| error.message)?;
    if let Some(merged) = result.cloud_snapshot.take() {
        let preferences = core.get_preferences();
        let binding = &merged.input_preferences.dictation_hotkey;
        let platform_valid =
            binding.is_unassigned() || crate::shortcut_binding::validate_binding(binding).is_ok();
        let backend = core.clone();
        let applied = openless_core::github_private_sync::device::apply_on_device(
            &preferences,
            merged,
            local,
            platform_valid,
            move |desired, expected| {
                let backend = backend.clone();
                async move { backend.apply_private_sync_snapshot(desired, expected).await }
            },
        )
        .await;
        let applied = match applied {
            Ok(value) => value,
            Err(error) => {
                SESSION
                    .lock()
                    .note_failure(&error, chrono::Utc::now().timestamp());
                persist()?;
                return Err(error.message);
            }
        };
        result.status = SESSION
            .lock()
            .acknowledge_device_restore(&applied.snapshot, applied.warning)
            .map_err(|error| error.message)?;
        result.applied = true;
        persist()?;
    }
    Ok(result)
}
/// Call once from Host setup. It survives Settings unmount; no networking while locked/off.
pub fn start_private_sync_worker(app: AppHandle, core: Arc<openless_core::OpenLessBackend>) {
    if WORKER_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        loop {
            match initialize(&core) {
                Ok(()) => break,
                Err(error) => {
                    let _ = app.emit_to("main", "private-sync:error", error);
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                }
            }
        }
        let mut events = core.subscribe();
        let mut local_dirty = false;
        let mut last_remote_check = std::time::Instant::now() - std::time::Duration::from_secs(60);
        let mut last_change = std::time::Instant::now() - std::time::Duration::from_secs(2);
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let mut changed = false;
            loop {
                match events.try_recv() {
                    Ok(event) => match event.kind {
                        openless_core::BackendEventKind::VocabularyChanged(_)
                        | openless_core::BackendEventKind::StylePacksChanged(_)
                        | openless_core::BackendEventKind::PreferencesChanged(_) => changed = true,
                        openless_core::BackendEventKind::BackendStopping => return,
                        _ => {}
                    },
                    Err(openless_core::EventRecvError::Lagged(_)) => {
                        changed = true;
                        break;
                    }
                    Err(_) => break,
                }
            }
            if changed {
                last_change = std::time::Instant::now();
                local_dirty = true;
            }
            if local_dirty {
                if let Some(mut session) = SESSION.try_lock() {
                    if let Ok(local) = core.get_private_sync_snapshot() {
                        session.observe_local(&local);
                        local_dirty = false;
                    }
                }
                publish(&app);
            }
            let now = chrono::Utc::now().timestamp();
            let ready = if let Some(session) = SESSION.try_lock() {
                let status = session.status();
                session.can_auto_sync(now)
                    && (status.state != "synced"
                        || last_remote_check.elapsed() >= std::time::Duration::from_secs(30))
            } else {
                false
            };
            if !ready
                || recording_busy(&core)
                || last_change.elapsed() < std::time::Duration::from_secs(1)
            {
                continue;
            }
            let Ok(_operation) = OPERATION.try_lock() else {
                continue;
            };
            let snapshot = match core.get_private_sync_snapshot() {
                Ok(value) => value,
                Err(error) => {
                    SESSION.lock().note_failure(&error, now);
                    publish(&app);
                    continue;
                }
            };
            let _ = execute(core.clone(), snapshot, None, None).await;
            last_remote_check = std::time::Instant::now();
            let _ = persist();
            publish(&app);
        }
    });
}
#[tauri::command]
pub fn github_private_sync_status(
    window: Window,
    core: CoreState<'_>,
) -> Result<PrivateSyncStatus, String> {
    ensure_main_window(&window)?;
    initialize(&core)?;
    SESSION
        .try_lock()
        .map(|session| session.status())
        .ok_or("同步正在进行，请稍后重试。".into())
}
#[tauri::command]
pub async fn github_private_sync_connect(
    window: Window,
    core: CoreState<'_>,
    app: AppHandle,
    repo: String,
) -> Result<PrivateSyncStatus, String> {
    ensure_main_window(&window)?;
    initialize(&core)?;
    let _operation = OPERATION.lock().await;
    let result = tauri::async_runtime::spawn_blocking(move || {
        SESSION.lock().connect(repo, &GhPrivateRepoTransport)
    })
    .await
    .map_err(|_| "连接任务中断".to_string())?
    .map_err(|error| error.message);
    persist()?;
    publish(&app);
    result
}
#[tauri::command]
pub async fn github_private_sync_unlock(
    window: Window,
    core: CoreState<'_>,
    app: AppHandle,
    password: String,
) -> Result<PrivateSyncStatus, String> {
    ensure_main_window(&window)?;
    initialize(&core)?;
    let _operation = OPERATION.lock().await;
    let result = tauri::async_runtime::spawn_blocking(move || {
        SESSION.lock().unlock(password, &GhPrivateRepoTransport)
    })
    .await
    .map_err(|_| "解锁任务中断".to_string())?
    .map_err(|error| error.message);
    persist()?;
    publish(&app);
    result
}
#[tauri::command]
pub async fn github_private_sync_run(
    window: Window,
    core: CoreState<'_>,
    app: AppHandle,
    snapshot: PrivateSyncSnapshot,
    choice: Option<SyncChoice>,
    resolution: Option<SyncResolution>,
) -> Result<PrivateSyncResult, String> {
    ensure_main_window(&window)?;
    initialize(&core)?;
    let _operation = OPERATION.lock().await;
    SESSION.lock().request_manual_retry();
    let result = execute(core.inner().clone(), snapshot, resolution, choice).await;
    publish(&app);
    result
}
#[tauri::command]
pub fn github_private_sync_set_auto(
    window: Window,
    core: CoreState<'_>,
    app: AppHandle,
    enabled: bool,
) -> Result<PrivateSyncStatus, String> {
    ensure_main_window(&window)?;
    initialize(&core)?;
    let result = SESSION
        .try_lock()
        .ok_or("同步正在进行，请稍后重试。")?
        .set_auto_enabled(enabled)
        .map_err(|error| error.message)?;
    persist()?;
    publish(&app);
    Ok(result)
}
#[tauri::command]
pub fn github_private_sync_acknowledge_restore() -> Result<PrivateSyncStatus, String> {
    Err("恢复状态只能由通过本机CAS验证的同步事务确认，请重新同步。".into())
}

#[tauri::command]
pub fn github_private_sync_lock(
    window: Window,
    core: CoreState<'_>,
    app: AppHandle,
) -> Result<PrivateSyncStatus, String> {
    ensure_main_window(&window)?;
    initialize(&core)?;
    let status = SESSION
        .try_lock()
        .ok_or("同步正在进行，请稍后锁定。")?
        .lock();
    persist()?;
    publish(&app);
    Ok(status)
}
#[tauri::command]
pub fn github_private_sync_disconnect(
    window: Window,
    core: CoreState<'_>,
    app: AppHandle,
) -> Result<PrivateSyncStatus, String> {
    ensure_main_window(&window)?;
    // Explicit disconnect can also reset a damaged checkpoint; local working data is untouched.
    let _ = initialize(&core);
    *STATE_PATH.lock() = Some(core.config().data_dir.join("private-sync-state.v2.json"));
    let status = SESSION
        .try_lock()
        .ok_or("同步正在进行，请稍后退出。")?
        .disconnect();
    persist()?;
    publish(&app);
    Ok(status)
}
#[tauri::command]
pub async fn github_private_sync_delete_cloud(
    window: Window,
    core: CoreState<'_>,
    app: AppHandle,
) -> Result<PrivateSyncStatus, String> {
    ensure_main_window(&window)?;
    initialize(&core)?;
    let _operation = OPERATION.lock().await;
    let result = tauri::async_runtime::spawn_blocking(|| {
        SESSION.lock().delete_cloud(&GhPrivateRepoTransport)
    })
    .await
    .map_err(|_| "删除结果未知，请重新读取云端。".to_string())?
    .map_err(|error| error.message);
    persist()?;
    publish(&app);
    result
}
#[tauri::command]
pub fn get_private_sync_snapshot(
    window: Window,
    core: CoreState<'_>,
) -> Result<PrivateSyncSnapshot, String> {
    ensure_main_window(&window)?;
    core.get_private_sync_snapshot()
        .map_err(|error| error.message)
}
#[tauri::command]
pub async fn apply_private_sync_snapshot(
    window: Window,
    core: CoreState<'_>,
    snapshot: PrivateSyncSnapshot,
    expected: PrivateSyncSnapshot,
) -> Result<(), String> {
    ensure_main_window(&window)?;
    core.apply_private_sync_snapshot(snapshot, expected)
        .await
        .map_err(|error| error.message)
}
