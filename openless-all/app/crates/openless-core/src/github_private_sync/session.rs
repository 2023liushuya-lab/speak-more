use super::*;
use std::collections::BTreeMap;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncConflict {
    pub remote_sha: String,
    pub local: PrivateSyncSnapshot,
    pub cloud: PrivateSyncSnapshot,
    pub fields: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncResolution {
    pub remote_sha: String,
    pub local: PrivateSyncSnapshot,
    pub choices: BTreeMap<String, FieldChoice>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSyncStatus {
    pub repo: Option<String>,
    pub login: Option<String>,
    pub unlocked: bool,
    pub state: String,
    pub remote_sha: Option<String>,
    pub error: Option<String>,
    pub auto_enabled: bool,
    pub pending: bool,
    pub last_success_at: Option<i64>,
    pub retry_count: usize,
    pub next_retry_at: Option<i64>,
    pub conflict: Option<SyncConflict>,
    pub warning: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateSyncResult {
    pub status: PrivateSyncStatus,
    pub cloud_snapshot: Option<PrivateSyncSnapshot>,
    pub cloud_vocabulary_count: Option<usize>,
    pub applied: bool,
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncChoice {
    Local,
    Cloud,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeviceHotkeyOverride {
    local: crate::shared_types::ShortcutBinding,
    cloud: crate::shared_types::ShortcutBinding,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Checkpoint {
    version: u32,
    repo: Option<String>,
    login: Option<String>,
    baseline_sha: Option<String>,
    baseline: Option<CloudDocument>,
    auto_enabled: bool,
    last_success_at: Option<i64>,
    conflict: Option<SyncConflict>,
    cloud_deleted: bool,
    device_hotkey_override: Option<DeviceHotkeyOverride>,
    warning: Option<String>,
}
#[derive(Default)]
pub struct PrivateSyncSession {
    repo: Option<String>,
    login: Option<String>,
    password: Option<NormalizedPassword>,
    baseline_sha: Option<String>,
    baseline: Option<CloudDocument>,
    state: String,
    last_error: Option<String>,
    auto_enabled: bool,
    last_success_at: Option<i64>,
    retry_count: usize,
    next_retry_at: Option<i64>,
    conflict: Option<SyncConflict>,
    pending_document: Option<(String, CloudDocument)>,
    observed_local: Option<PrivateSyncSnapshot>,
    cloud_deleted: bool,
    device_hotkey_override: Option<DeviceHotkeyOverride>,
    warning: Option<String>,
}
impl PrivateSyncSession {
    pub fn status(&self) -> PrivateSyncStatus {
        PrivateSyncStatus {
            repo: self.repo.clone(),
            login: self.login.clone(),
            unlocked: self.password.is_some(),
            state: if self.state.is_empty() {
                "disconnected".into()
            } else {
                self.state.clone()
            },
            remote_sha: self.baseline_sha.clone(),
            error: self.last_error.clone(),
            auto_enabled: self.auto_enabled,
            pending: matches!(
                self.state.as_str(),
                "pending" | "error" | "outcome_unknown" | "restore_pending"
            ),
            last_success_at: self.last_success_at,
            retry_count: self.retry_count,
            next_retry_at: self.next_retry_at,
            conflict: self.conflict.clone(),
            warning: self.warning.clone(),
        }
    }
    pub fn connect(
        &mut self,
        repo: String,
        transport: &dyn PrivateRepoTransport,
    ) -> Result<PrivateSyncStatus, BackendError> {
        validate_repo(&repo)?;
        let login = transport.verify_owned_private_repo(&repo)?;
        *self = Self {
            repo: Some(repo),
            login: Some(login),
            state: "locked".into(),
            ..Default::default()
        };
        Ok(self.status())
    }
    pub fn unlock(
        &mut self,
        password: String,
        transport: &dyn PrivateRepoTransport,
    ) -> Result<PrivateSyncStatus, BackendError> {
        let repo = self
            .repo
            .as_deref()
            .ok_or_else(|| error(BackendErrorCode::InvalidState, "请先连接私有仓库。"))?;
        let login = transport.verify_owned_private_repo(repo)?;
        if self.login.as_deref() != Some(&login) {
            return Err(error(
                BackendErrorCode::PermissionDenied,
                "GitHub账号已改变，请重新连接并确认同步范围。",
            ));
        }
        let password = new_password(password)?;
        if let Some(remote) = transport.read(repo)? {
            open_document(&remote, repo, &password)?;
        }
        self.password = Some(password);
        self.state = if self.conflict.is_some() {
            "conflict"
        } else if self.auto_enabled {
            "pending"
        } else {
            "ready"
        }
        .into();
        self.last_error = None;
        Ok(self.status())
    }
    pub fn lock(&mut self) -> PrivateSyncStatus {
        self.password = None;
        self.state = if self.repo.is_some() {
            "locked"
        } else {
            "disconnected"
        }
        .into();
        self.next_retry_at = None;
        self.status()
    }
    pub fn disconnect(&mut self) -> PrivateSyncStatus {
        *self = Self::default();
        self.status()
    }
    pub fn set_auto_enabled(&mut self, enabled: bool) -> Result<PrivateSyncStatus, BackendError> {
        if enabled && (self.baseline.is_none() || self.cloud_deleted) {
            return Err(error(
                BackendErrorCode::InvalidState,
                "请先比较本机与云端数据并完成一次手动同步，再开启自动同步。",
            ));
        }
        self.auto_enabled = enabled;
        self.next_retry_at = None;
        self.retry_count = 0;
        if self.password.is_none() {
            self.state = "locked".into();
        } else if !matches!(self.state.as_str(), "conflict" | "restore_pending") {
            self.state = if enabled { "pending" } else { "ready" }.into();
        }
        Ok(self.status())
    }
    fn local_for_merge(&mut self, local: &PrivateSyncSnapshot) -> PrivateSyncSnapshot {
        let mut effective = local.clone();
        if let Some(override_value) = &self.device_hotkey_override {
            if local.input_preferences.dictation_hotkey == override_value.local {
                effective.input_preferences.dictation_hotkey = self
                    .baseline
                    .as_ref()
                    .map(|doc| doc.input_preferences.dictation_hotkey.clone())
                    .unwrap_or_else(|| override_value.cloud.clone());
            } else {
                self.device_hotkey_override = None;
                self.warning = None;
            }
        }
        effective
    }
    pub fn observe_local(&mut self, local: &PrivateSyncSnapshot) {
        let effective = self.local_for_merge(local);
        let local = &effective;
        if self.observed_local.as_ref() == Some(local) {
            return;
        }
        self.observed_local = Some(local.clone());
        if self.auto_enabled
            && self.password.is_some()
            && !matches!(self.state.as_str(), "conflict" | "restore_pending")
            && self
                .baseline
                .as_ref()
                .is_some_and(|base| base.snapshot() != *local)
        {
            self.state = "pending".into();
            self.next_retry_at = None;
            self.retry_count = 0;
        }
    }
    pub fn request_manual_retry(&mut self) {
        self.retry_count = 0;
        self.next_retry_at = None;
        if self.auto_enabled
            && self.password.is_some()
            && !self.cloud_deleted
            && !matches!(self.state.as_str(), "conflict" | "restore_pending")
        {
            self.state = "pending".into();
        }
    }
    pub fn can_auto_sync(&self, now: i64) -> bool {
        self.auto_enabled
            && self.password.is_some()
            && !self.cloud_deleted
            && match self.state.as_str() {
                "pending" | "ready" | "synced" => true,
                "error" | "outcome_unknown" => self.next_retry_at.is_some_and(|time| now >= time),
                _ => false,
            }
    }
    pub fn note_failure(&mut self, failure: &BackendError, now: i64) {
        self.last_error = Some(failure.message.clone());
        if failure.code == BackendErrorCode::PermissionDenied {
            self.password = None;
            self.auto_enabled = false;
            self.state = "locked".into();
            self.next_retry_at = None;
            return;
        }
        self.state = if failure.code == BackendErrorCode::OutcomeUnknown {
            "outcome_unknown"
        } else {
            "error"
        }
        .into();
        self.retry_count += 1;
        let delays = [2, 5, 15, 30, 60];
        self.next_retry_at = if self.auto_enabled
            && self.retry_count <= delays.len()
            && matches!(
                failure.code,
                BackendErrorCode::Provider
                    | BackendErrorCode::OutcomeUnknown
                    | BackendErrorCode::Busy
                    | BackendErrorCode::InvalidState
            ) {
            Some(now + delays[self.retry_count - 1])
        } else {
            None
        };
    }
    pub fn sync(
        &mut self,
        local: PrivateSyncSnapshot,
        choice: Option<SyncChoice>,
        transport: &dyn PrivateRepoTransport,
    ) -> Result<PrivateSyncResult, BackendError> {
        let resolution = choice.and_then(|choice| {
            self.conflict.as_ref().map(|conflict| SyncResolution {
                remote_sha: conflict.remote_sha.clone(),
                local: conflict.local.clone(),
                choices: conflict
                    .fields
                    .iter()
                    .map(|field| {
                        (
                            field.clone(),
                            match choice {
                                SyncChoice::Local => FieldChoice::Local,
                                SyncChoice::Cloud => FieldChoice::Cloud,
                            },
                        )
                    })
                    .collect(),
            })
        });
        self.sync_resolved(local, resolution, transport)
    }
    pub fn sync_resolved(
        &mut self,
        local: PrivateSyncSnapshot,
        resolution: Option<SyncResolution>,
        transport: &dyn PrivateRepoTransport,
    ) -> Result<PrivateSyncResult, BackendError> {
        self.last_error = None;
        let result = self.sync_inner(local, resolution, transport);
        if let Err(failure) = &result {
            self.note_failure(failure, chrono::Utc::now().timestamp());
        }
        result
    }
    fn sync_inner(
        &mut self,
        local: PrivateSyncSnapshot,
        resolution: Option<SyncResolution>,
        transport: &dyn PrivateRepoTransport,
    ) -> Result<PrivateSyncResult, BackendError> {
        validate_snapshot(&local)?;
        let original_local = local.clone();
        let local = self.local_for_merge(&local);
        let repo = self
            .repo
            .clone()
            .ok_or_else(|| error(BackendErrorCode::InvalidState, "请先连接私有仓库。"))?;
        let password = self
            .password
            .as_ref()
            .ok_or_else(|| error(BackendErrorCode::InvalidState, "请先解锁同步。"))?;
        let login = transport.verify_owned_private_repo(&repo)?;
        if self.login.as_deref() != Some(&login) {
            return Err(error(
                BackendErrorCode::PermissionDenied,
                "GitHub账号已改变；已停止同步，请重新连接并确认范围。",
            ));
        }
        let version = transport.read_version(&repo)?;
        if version.is_none() && (self.baseline_sha.is_some() || self.cloud_deleted) {
            self.auto_enabled = false;
            self.cloud_deleted = true;
            return Err(error(
                BackendErrorCode::InvalidState,
                "云端已删除，已停止自动上传；只有重新连接并明确确认后才能创建。",
            ));
        }
        if self.baseline_sha == version
            && self
                .baseline
                .as_ref()
                .is_some_and(|base| base.snapshot() == local)
            && resolution.is_none()
        {
            self.state = "synced".into();
            self.last_error = None;
            self.retry_count = 0;
            self.next_retry_at = None;
            return Ok(self.result(None));
        }
        let remote = transport.read(&repo)?;
        if remote.is_none() && self.baseline_sha.is_some() {
            self.auto_enabled = false;
            self.cloud_deleted = true;
            return Err(error(
                BackendErrorCode::InvalidState,
                "云端已删除，未重新创建。",
            ));
        }
        let cloud = match &remote {
            Some(remote) => open_document(remote, &repo, password)?,
            None => CloudDocument::seed(&local),
        };
        let remote_sha = remote
            .as_ref()
            .map(|remote| remote.sha.clone())
            .unwrap_or_default();
        let reviewed = resolution.as_ref().is_some_and(|resolution| {
            resolution.remote_sha == remote_sha
                && resolution.local == original_local
                && self.conflict.as_ref().is_some_and(|conflict| {
                    conflict.remote_sha == resolution.remote_sha
                        && conflict.local == resolution.local
                })
        });
        let choices = if reviewed {
            resolution.as_ref().unwrap().choices.clone()
        } else {
            BTreeMap::new()
        };
        if choices.keys().any(|field| {
            !matches!(
                field.as_str(),
                "prompt" | "dictationHotkey" | "audioCueOnRecord" | "cursorContextEnabled"
            )
        }) {
            return Err(error(
                BackendErrorCode::InvalidArgument,
                "冲突选择包含未知字段。",
            ));
        }
        let (merged, fields) = merge::merge(self.baseline.as_ref(), &local, &cloud, &choices);
        validate_document(&merged)?;
        if !fields.is_empty() {
            self.conflict = Some(SyncConflict {
                remote_sha,
                local: original_local,
                cloud: cloud.snapshot(),
                fields,
            });
            self.state = "conflict".into();
            self.next_retry_at = None;
            self.pending_document = None;
            return Ok(self.result(None));
        }
        if resolution.is_some() && !reviewed {
            return Err(error(
                BackendErrorCode::InvalidState,
                "预览后本机或云端发生变化，请重新比较。",
            ));
        }
        let sha = if remote.is_none() || merged != cloud {
            let encrypted = seal_value(&merged, 2, &repo, password)?;
            let bytes = serde_json::to_vec(&encrypted).map_err(|_| crypto_error())?;
            transport.write(
                &repo,
                remote.as_ref().map(|remote| remote.sha.as_str()),
                &bytes,
            )?
        } else {
            remote_sha
        };
        self.conflict = None;
        self.retry_count = 0;
        self.next_retry_at = None;
        if merged.snapshot() != local {
            self.pending_document = Some((sha, merged.clone()));
            self.state = "restore_pending".into();
            Ok(self.result(Some(merged.snapshot())))
        } else {
            self.complete(sha, merged);
            Ok(self.result(None))
        }
    }
    fn result(&self, snapshot: Option<PrivateSyncSnapshot>) -> PrivateSyncResult {
        PrivateSyncResult {
            status: self.status(),
            cloud_vocabulary_count: self
                .conflict
                .as_ref()
                .map(|conflict| conflict.cloud.vocabulary.len()),
            cloud_snapshot: snapshot,
            applied: false,
        }
    }
    fn complete(&mut self, sha: String, document: CloudDocument) {
        self.baseline_sha = Some(sha);
        self.observed_local = Some(document.snapshot());
        self.baseline = Some(document);
        self.pending_document = None;
        self.conflict = None;
        self.state = "synced".into();
        self.last_error = None;
        self.last_success_at = Some(chrono::Utc::now().timestamp());
        self.retry_count = 0;
        self.next_retry_at = None;
    }
    pub fn acknowledge_device_restore(
        &mut self,
        applied: &PrivateSyncSnapshot,
        warning: Option<String>,
    ) -> Result<PrivateSyncStatus, BackendError> {
        let cloud_key = self
            .pending_document
            .as_ref()
            .ok_or_else(|| error(BackendErrorCode::InvalidState, "没有待确认的恢复操作。"))?
            .1
            .input_preferences
            .dictation_hotkey
            .clone();
        self.device_hotkey_override = if applied.input_preferences.dictation_hotkey != cloud_key {
            Some(DeviceHotkeyOverride {
                local: applied.input_preferences.dictation_hotkey.clone(),
                cloud: cloud_key,
            })
        } else {
            None
        };
        self.warning = warning;
        self.acknowledge_restore()
    }
    pub fn acknowledge_restore(&mut self) -> Result<PrivateSyncStatus, BackendError> {
        let (sha, document) = self
            .pending_document
            .take()
            .ok_or_else(|| error(BackendErrorCode::InvalidState, "没有待确认的恢复操作。"))?;
        self.complete(sha, document);
        Ok(self.status())
    }
    pub fn delete_cloud(
        &mut self,
        transport: &dyn PrivateRepoTransport,
    ) -> Result<PrivateSyncStatus, BackendError> {
        self.auto_enabled = false;
        self.next_retry_at = None;
        let repo = self
            .repo
            .as_deref()
            .ok_or_else(|| error(BackendErrorCode::InvalidState, "请先连接私有仓库。"))?;
        if self.password.is_none() {
            return Err(error(BackendErrorCode::InvalidState, "请先解锁同步。"));
        }
        let login = transport.verify_owned_private_repo(repo)?;
        if self.login.as_deref() != Some(&login) {
            return Err(error(
                BackendErrorCode::PermissionDenied,
                "GitHub账号已改变。",
            ));
        }
        if let Some(remote) = transport.read(repo)? {
            transport.delete(repo, &remote.sha)?;
        }
        self.baseline = None;
        self.baseline_sha = None;
        self.conflict = None;
        self.pending_document = None;
        self.cloud_deleted = true;
        self.state = "deleted".into();
        Ok(self.status())
    }
    pub fn save_checkpoint(&self, path: &std::path::Path) -> Result<(), BackendError> {
        let checkpoint = Checkpoint {
            version: 2,
            repo: self.repo.clone(),
            login: self.login.clone(),
            baseline_sha: self.baseline_sha.clone(),
            baseline: self.baseline.clone(),
            auto_enabled: self.auto_enabled,
            last_success_at: self.last_success_at,
            conflict: self.conflict.clone(),
            cloud_deleted: self.cloud_deleted,
            device_hotkey_override: self.device_hotkey_override.clone(),
            warning: self.warning.clone(),
        };
        let bytes = serde_json::to_vec(&checkpoint)
            .map_err(|_| error(BackendErrorCode::Persistence, "无法编码同步状态。"))?;
        if std::fs::read(path).ok().as_deref() == Some(bytes.as_slice()) {
            return Ok(());
        }
        crate::persistence::atomic_write(path, &bytes)
    }
    pub fn load_checkpoint(path: &std::path::Path) -> Result<Self, BackendError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| {
                file.take((MAX_SNAPSHOT_BYTES * 4 + 1) as u64)
                    .read_to_end(&mut bytes)
            })
            .map_err(|_| error(BackendErrorCode::Persistence, "读取同步状态失败。"))?;
        if bytes.len() > MAX_SNAPSHOT_BYTES * 4 {
            return Err(error(
                BackendErrorCode::Persistence,
                "同步状态文件超过安全预算。",
            ));
        }
        let state: Checkpoint = serde_json::from_slice(&bytes).map_err(|_| {
            error(
                BackendErrorCode::Persistence,
                "同步状态损坏，请重新连接；不会上传数据。",
            )
        })?;
        if state.version != 2 {
            return Err(error(BackendErrorCode::Persistence, "同步状态版本不兼容。"));
        }
        if let Some(repo) = &state.repo {
            validate_repo(repo)?;
        }
        if let Some(document) = &state.baseline {
            validate_document(document)?;
        }
        if let Some(conflict) = &state.conflict {
            validate_snapshot(&conflict.local)?;
            validate_snapshot(&conflict.cloud)?;
        }
        let auto_enabled = state.auto_enabled && state.baseline.is_some() && !state.cloud_deleted;
        Ok(Self {
            repo: state.repo.clone(),
            login: state.login,
            baseline_sha: state.baseline_sha,
            baseline: state.baseline,
            auto_enabled,
            last_success_at: state.last_success_at,
            conflict: state.conflict,
            cloud_deleted: state.cloud_deleted,
            device_hotkey_override: state.device_hotkey_override,
            warning: state.warning,
            state: if state.repo.is_some() {
                "locked"
            } else {
                "disconnected"
            }
            .into(),
            ..Self::default()
        })
    }
}
