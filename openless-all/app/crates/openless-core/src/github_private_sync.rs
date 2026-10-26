#[path = "github_private_sync/device.rs"]
pub mod device;
#[path = "github_private_sync/merge.rs"]
mod merge;
use crate::cloud_sync_e2ee_protocol::{
    crypto::{derive_key, NormalizedPassword},
    types::{Kdf, Salt, SecretInput},
};
use crate::errors::{BackendError, BackendErrorCode};
use base64::{engine::general_purpose::STANDARD, Engine};
use chacha20poly1305::{
    aead::{AeadInOut, KeyInit},
    XChaCha20Poly1305,
};
pub use merge::{CloudDocument, FieldChoice};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PROMPT_BYTES: usize = 1024 * 1024;
pub const SYNC_FILENAME: &str = "speak-more-preferences.v1.enc.json";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputPreferences {
    pub dictation_hotkey: crate::shared_types::ShortcutBinding,
    pub audio_cue_on_record: bool,
    pub cursor_context_enabled: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrivateSyncSnapshot {
    pub vocabulary: Vec<String>,
    pub prompt: String,
    pub input_preferences: InputPreferences,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EncryptedPreferences {
    version: u32,
    repo: String,
    salt: String,
    nonce: String,
    ciphertext: String,
}
fn error(code: BackendErrorCode, message: &str) -> BackendError {
    BackendError::new(code, message)
}
pub fn validate_repo(repo: &str) -> Result<(), BackendError> {
    let parts: Vec<_> = repo.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|s| {
            s.is_empty()
                || s.len() > 100
                || s.starts_with('-')
                || s.starts_with('.')
                || s.contains("..")
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    {
        return Err(error(
            BackendErrorCode::InvalidArgument,
            "仓库格式应为 本人用户名/仓库名。",
        ));
    }
    Ok(())
}
fn new_password(value: String) -> Result<NormalizedPassword, BackendError> {
    let password = NormalizedPassword::new(SecretInput::new(value)).map_err(|_| {
        error(
            BackendErrorCode::InvalidArgument,
            "加密密码需12–128个字符，并含大小写字母和数字。",
        )
    })?;
    password.validate_new().map_err(|_| {
        error(
            BackendErrorCode::InvalidArgument,
            "请使用更难猜测的加密密码。",
        )
    })?;
    Ok(password)
}
pub(crate) fn validate_snapshot(snapshot: &PrivateSyncSnapshot) -> Result<(), BackendError> {
    if !snapshot.input_preferences.dictation_hotkey.is_unassigned() {
        crate::shortcut_types::validate_shortcut_binding(
            &snapshot.input_preferences.dictation_hotkey,
        )
        .map_err(|_| {
            error(
                BackendErrorCode::InvalidArgument,
                "同步快捷键无效，请先在本机设置有效快捷键。",
            )
        })?;
    }
    if snapshot.vocabulary.len() > 10000
        || snapshot.vocabulary.iter().any(|s| {
            s.trim().is_empty()
                || s.chars().count() > 100
                || s.chars().any(char::is_control)
                || s.trim() != s
                || unicode_normalization::UnicodeNormalization::nfc(s.as_str()).collect::<String>()
                    != *s
        })
        || snapshot.prompt.len() > MAX_PROMPT_BYTES
    {
        return Err(error(
            BackendErrorCode::InvalidArgument,
            "同步偏好超过限制或词典格式无效。",
        ));
    }
    Ok(())
}
fn crypto_error() -> BackendError {
    error(
        BackendErrorCode::PermissionDenied,
        "密码错误、密文损坏或同步范围不匹配。",
    )
}
fn seal_value(
    value: &impl Serialize,
    version: u32,
    repo: &str,
    password: &NormalizedPassword,
) -> Result<EncryptedPreferences, BackendError> {
    let mut plaintext = Zeroizing::new(serde_json::to_vec(value).map_err(|_| crypto_error())?);
    if plaintext.len() > MAX_SNAPSHOT_BYTES {
        return Err(error(
            BackendErrorCode::InvalidArgument,
            "同步文档超过16MB安全预算。",
        ));
    }
    let salt = Salt::random().map_err(|_| crypto_error())?;
    let key = derive_key(password, &Kdf::fixed(salt.clone())).map_err(|_| crypto_error())?;
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut nonce).map_err(|_| crypto_error())?;
    XChaCha20Poly1305::new(key.expose_bytes().into())
        .encrypt_in_place(
            (&nonce).into(),
            format!("speak-more-private-sync-v{version}:{repo}").as_bytes(),
            &mut *plaintext,
        )
        .map_err(|_| crypto_error())?;
    Ok(EncryptedPreferences {
        version,
        repo: repo.into(),
        salt: salt.encoded(),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(&*plaintext),
    })
}
fn open_value(
    envelope: &EncryptedPreferences,
    repo: &str,
    password: &NormalizedPassword,
) -> Result<Zeroizing<Vec<u8>>, BackendError> {
    if !matches!(envelope.version, 1 | 2)
        || envelope.repo != repo
        || envelope.ciphertext.len() > MAX_SNAPSHOT_BYTES * 2
    {
        return Err(crypto_error());
    }
    let salt = Salt::parse(&envelope.salt).map_err(|_| crypto_error())?;
    let nonce: [u8; 24] = STANDARD
        .decode(&envelope.nonce)
        .map_err(|_| crypto_error())?
        .try_into()
        .map_err(|_| crypto_error())?;
    let key = derive_key(password, &Kdf::fixed(salt)).map_err(|_| crypto_error())?;
    let mut plaintext = Zeroizing::new(
        STANDARD
            .decode(&envelope.ciphertext)
            .map_err(|_| crypto_error())?,
    );
    XChaCha20Poly1305::new(key.expose_bytes().into())
        .decrypt_in_place(
            (&nonce).into(),
            format!("speak-more-private-sync-v{}:{repo}", envelope.version).as_bytes(),
            &mut *plaintext,
        )
        .map_err(|_| crypto_error())?;
    if plaintext.len() > MAX_SNAPSHOT_BYTES {
        return Err(crypto_error());
    }
    Ok(plaintext)
}
#[cfg(test)]
fn encrypt(
    snapshot: &PrivateSyncSnapshot,
    repo: &str,
    password: &NormalizedPassword,
) -> Result<EncryptedPreferences, BackendError> {
    validate_snapshot(snapshot)?;
    seal_value(snapshot, 1, repo, password)
}
#[cfg(test)]
fn decrypt(
    envelope: &EncryptedPreferences,
    repo: &str,
    password: &NormalizedPassword,
) -> Result<PrivateSyncSnapshot, BackendError> {
    let plaintext = open_value(envelope, repo, password)?;
    let snapshot = if envelope.version == 1 {
        serde_json::from_slice(&plaintext).map_err(|_| crypto_error())?
    } else {
        let document: CloudDocument =
            serde_json::from_slice(&plaintext).map_err(|_| crypto_error())?;
        document.snapshot()
    };
    validate_snapshot(&snapshot)?;
    Ok(snapshot)
}
fn validate_document(document: &CloudDocument) -> Result<(), BackendError> {
    validate_snapshot(&document.snapshot())?;
    if document.dictionary.len() > 100_000
        || document.dictionary.iter().any(|(word, state)| {
            word.trim().is_empty()
                || word.chars().count() > 100
                || word.chars().any(char::is_control)
                || word.trim() != word
                || state.revision > document.revision
        })
    {
        return Err(error(
            BackendErrorCode::InvalidArgument,
            "同步词典记录格式无效或删除历史超过安全预算。",
        ));
    }
    Ok(())
}
fn open_document(
    remote: &RemotePreferences,
    repo: &str,
    password: &NormalizedPassword,
) -> Result<CloudDocument, BackendError> {
    let envelope: EncryptedPreferences =
        serde_json::from_slice(&remote.envelope_bytes).map_err(|_| crypto_error())?;
    let plaintext = open_value(&envelope, repo, password)?;
    let document = if envelope.version == 1 {
        let snapshot: PrivateSyncSnapshot =
            serde_json::from_slice(&plaintext).map_err(|_| crypto_error())?;
        validate_snapshot(&snapshot)?;
        CloudDocument::seed(&snapshot)
    } else {
        serde_json::from_slice(&plaintext).map_err(|_| crypto_error())?
    };
    validate_document(&document)?;
    Ok(document)
}

#[derive(Clone)]
pub struct RemotePreferences {
    pub sha: String,
    pub envelope_bytes: Vec<u8>,
}
/// Implementations own official GitHub authentication; tokens never enter Core.
pub trait PrivateRepoTransport {
    fn verify_owned_private_repo(&self, repo: &str) -> Result<String, BackendError>;
    fn read(&self, repo: &str) -> Result<Option<RemotePreferences>, BackendError>;
    fn read_version(&self, repo: &str) -> Result<Option<String>, BackendError> {
        self.read(repo).map(|remote| remote.map(|value| value.sha))
    }
    fn write(
        &self,
        repo: &str,
        expected_sha: Option<&str>,
        envelope: &[u8],
    ) -> Result<String, BackendError>;
    fn delete(&self, repo: &str, expected_sha: &str) -> Result<(), BackendError>;
}
#[path = "github_private_sync/session.rs"]
mod session;
pub use session::{
    PrivateSyncResult, PrivateSyncSession, PrivateSyncStatus, SyncChoice, SyncConflict,
    SyncResolution,
};

// Narrow GitHub-private-repository preference sync. No history, audio or credentials.
/// Official gh CLI transport. This code never reads or exports the CLI credential store.
pub struct GhPrivateRepoTransport;
fn parse_gh_response(bytes: &[u8]) -> Result<(u16, serde_json::Value), BackendError> {
    let separator = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| (i, 4))
        .or_else(|| bytes.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2)))
        .ok_or_else(|| error(BackendErrorCode::Provider, "GitHub响应无效。"))?;
    let header = std::str::from_utf8(&bytes[..separator.0])
        .map_err(|_| error(BackendErrorCode::Provider, "GitHub响应无效。"))?;
    let status = header
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| error(BackendErrorCode::Provider, "GitHub响应无效。"))?;
    let body = &bytes[separator.0 + separator.1..];
    let value = if body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(body)
            .map_err(|_| error(BackendErrorCode::Provider, "GitHub响应无效。"))?
    };
    Ok((status, value))
}
fn classify_http(status: u16, writing: bool) -> BackendError {
    match status {
        401 => error(
            BackendErrorCode::PermissionDenied,
            "GitHub登录已失效，请在官方gh客户端重新登录。",
        ),
        403 => error(
            BackendErrorCode::PermissionDenied,
            "GitHub权限不足或受到限流，请检查私有仓库访问权限后重试。",
        ),
        409 | 422 => error(
            BackendErrorCode::InvalidState,
            "云端已变化，未覆盖；请重新同步并选择保留哪一份。",
        ),
        _ if writing => error(
            BackendErrorCode::OutcomeUnknown,
            "写入结果未知；请先重新读取云端状态，不要重复覆盖。",
        ),
        _ => error(
            BackendErrorCode::Provider,
            "GitHub连接失败，请检查网络后重试。",
        ),
    }
}
impl GhPrivateRepoTransport {
    fn request(
        &self,
        method: &str,
        endpoint: &str,
        body: Option<serde_json::Value>,
    ) -> Result<(u16, serde_json::Value), BackendError> {
        use std::sync::{atomic::AtomicBool, Arc};
        let mut paths = vec![
            std::path::PathBuf::from("/opt/homebrew/bin/gh"),
            std::path::PathBuf::from("/usr/local/bin/gh"),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            paths.insert(0, std::path::PathBuf::from(home).join(".local/bin/gh"));
        }
        let path = paths.into_iter().find(|p| p.is_file()).ok_or_else(|| {
            error(
                BackendErrorCode::Unsupported,
                "请先安装官方GitHub CLI并运行gh auth login。",
            )
        })?;
        let mut args: Vec<String> = [
            "api",
            "--hostname",
            "github.com",
            "--method",
            method,
            "--include",
            "--header",
            "Accept: application/vnd.github+json",
            endpoint,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let input = body.map(|v| v.to_string()).unwrap_or_default();
        if !input.is_empty() {
            args.extend(["--input".into(), "-".into()]);
        }
        let writing = method != "GET";
        let output = crate::local_cli::run_process_with_limit(
            &path,
            &args,
            input.as_bytes(),
            std::time::Duration::from_secs(20),
            Arc::new(AtomicBool::new(false)),
            64 * 1024 * 1024,
        )
        .map_err(|_| classify_http(0, writing))?;
        let parsed = parse_gh_response(&output.stdout).map_err(|_| classify_http(0, writing))?;
        if !output.success && parsed.0 < 400 {
            return Err(classify_http(0, writing));
        }
        Ok(parsed)
    }
    fn content_endpoint(repo: &str) -> String {
        format!("/repos/{repo}/contents/{SYNC_FILENAME}")
    }
}
impl PrivateRepoTransport for GhPrivateRepoTransport {
    fn verify_owned_private_repo(&self, repo: &str) -> Result<String, BackendError> {
        validate_repo(repo)?;
        let (status, user) = self.request("GET", "/user", None)?;
        if status != 200 {
            return Err(classify_http(status, false));
        }
        let login = user["login"]
            .as_str()
            .ok_or_else(|| error(BackendErrorCode::PermissionDenied, "无法确认GitHub账号。"))?;
        let user_id = user["id"]
            .as_u64()
            .ok_or_else(|| error(BackendErrorCode::PermissionDenied, "无法确认GitHub账号。"))?;
        let (status, metadata) = self.request("GET", &format!("/repos/{repo}"), None)?;
        if status != 200 {
            return Err(classify_http(status, false));
        }
        if metadata["private"] != true
            || metadata["owner"]["id"].as_u64() != Some(user_id)
            || metadata["permissions"]["push"] != true
            || !repo
                .split('/')
                .next()
                .unwrap_or("")
                .eq_ignore_ascii_case(login)
        {
            return Err(error(
                BackendErrorCode::PermissionDenied,
                "只支持本人拥有且可写的私有仓库。请先创建专用私有仓库。",
            ));
        }
        Ok(login.into())
    }
    fn read_version(&self, repo: &str) -> Result<Option<String>, BackendError> {
        let (status, value) = self.request("GET", &Self::content_endpoint(repo), None)?;
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            return Err(classify_http(status, false));
        }
        let sha = value["sha"]
            .as_str()
            .filter(|sha| sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| error(BackendErrorCode::Provider, "云端文件版本无效。"))?;
        Ok(Some(sha.into()))
    }
    fn read(&self, repo: &str) -> Result<Option<RemotePreferences>, BackendError> {
        let (status, value) = self.request("GET", &Self::content_endpoint(repo), None)?;
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            return Err(classify_http(status, false));
        }
        if value["type"] != "file" {
            return Err(error(BackendErrorCode::Provider, "云端同步文件类型无效。"));
        }
        let sha = value["sha"]
            .as_str()
            .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| error(BackendErrorCode::Provider, "云端文件版本无效。"))?;
        let blob;
        let value = if value["encoding"] == "none" {
            let (status, response) =
                self.request("GET", &format!("/repos/{repo}/git/blobs/{sha}"), None)?;
            if status != 200 {
                return Err(classify_http(status, false));
            }
            if response["sha"] != sha || response["encoding"] != "base64" {
                return Err(error(
                    BackendErrorCode::Provider,
                    "云端Blob版本或编码不匹配。",
                ));
            }
            blob = response;
            &blob
        } else {
            &value
        };
        if value["encoding"] != "base64" {
            return Err(error(BackendErrorCode::Provider, "云端同步文件编码无效。"));
        }
        let content = value["content"]
            .as_str()
            .ok_or_else(|| error(BackendErrorCode::Provider, "云端同步文件为空。"))?;
        let content: String = content
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        if content.len() > MAX_SNAPSHOT_BYTES * 3 {
            return Err(error(BackendErrorCode::Provider, "云端文件超过大小限制。"));
        }
        let bytes = STANDARD
            .decode(content)
            .map_err(|_| error(BackendErrorCode::Provider, "云端同步文件编码无效。"))?;
        Ok(Some(RemotePreferences {
            sha: sha.into(),
            envelope_bytes: bytes,
        }))
    }
    fn write(
        &self,
        repo: &str,
        expected_sha: Option<&str>,
        envelope: &[u8],
    ) -> Result<String, BackendError> {
        let mut body = serde_json::json!({"message":"Update encrypted Speak More preferences", "content":STANDARD.encode(envelope)});
        if let Some(sha) = expected_sha {
            body["sha"] = sha.into();
        }
        let (status, value) = self.request("PUT", &Self::content_endpoint(repo), Some(body))?;
        if status != 200 && status != 201 {
            return Err(classify_http(status, true));
        }
        let sha = value["content"]["sha"]
            .as_str()
            .ok_or_else(|| classify_http(0, true))?;
        let readback = self
            .read(repo)
            .map_err(|_| classify_http(0, true))?
            .ok_or_else(|| classify_http(0, true))?;
        if readback.sha != sha || readback.envelope_bytes != envelope {
            return Err(classify_http(0, true));
        }
        Ok(sha.into())
    }
    fn delete(&self, repo: &str, expected_sha: &str) -> Result<(), BackendError> {
        let body = serde_json::json!({"message":"Delete encrypted Speak More preference snapshot", "sha":expected_sha});
        let (status, _) = self.request("DELETE", &Self::content_endpoint(repo), Some(body))?;
        if status != 200 {
            return Err(classify_http(status, true));
        }
        if self
            .read(repo)
            .map_err(|_| classify_http(0, true))?
            .is_some()
        {
            return Err(classify_http(0, true));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> PrivateSyncSnapshot {
        PrivateSyncSnapshot {
            vocabulary: vec!["Codex".into()],
            prompt: "只整理文字".into(),
            input_preferences: InputPreferences {
                dictation_hotkey: crate::shared_types::ShortcutBinding::unassigned(),
                audio_cue_on_record: true,
                cursor_context_enabled: false,
            },
        }
    }
    fn client(transport: &dyn PrivateRepoTransport) -> PrivateSyncSession {
        let mut session = PrivateSyncSession::default();
        session.connect("me/repo".into(), transport).unwrap();
        session
            .unlock("Cedar7!Moonlight".into(), transport)
            .unwrap();
        session
    }
    #[test]
    fn keeping_a_device_key_after_conflict_does_not_upload_it_as_a_new_user_change() {
        let transport = FakeTransport::default();
        let mut a = client(&transport);
        a.sync(sample(), None, &transport).unwrap();
        let mut b = client(&transport);
        b.sync(sample(), None, &transport).unwrap();
        let mut remote = sample();
        remote.input_preferences.dictation_hotkey = crate::shared_types::ShortcutBinding {
            primary: "F11".into(),
            modifiers: vec!["cmd".into(), "ctrl".into()],
        };
        a.sync(remote, None, &transport).unwrap();
        let pending = b.sync(sample(), None, &transport).unwrap();
        let mut applied = pending.cloud_snapshot.unwrap();
        applied.input_preferences.dictation_hotkey = sample().input_preferences.dictation_hotkey;
        b.acknowledge_device_restore(&applied, Some("kept local key".into()))
            .unwrap();
        let sha = transport.0.borrow().as_ref().unwrap().sha.clone();
        assert_eq!(
            b.sync(applied.clone(), None, &transport)
                .unwrap()
                .status
                .state,
            "synced"
        );
        assert_eq!(transport.0.borrow().as_ref().unwrap().sha, sha);
        assert!(b.status().warning.is_some());
        applied.input_preferences.dictation_hotkey = crate::shared_types::ShortcutBinding {
            primary: "F12".into(),
            modifiers: vec!["cmd".into(), "ctrl".into()],
        };
        b.sync(applied.clone(), None, &transport).unwrap();
        assert_ne!(transport.0.borrow().as_ref().unwrap().sha, sha);
        let envelope =
            serde_json::from_slice(&transport.0.borrow().as_ref().unwrap().envelope_bytes).unwrap();
        assert_eq!(
            decrypt(
                &envelope,
                "me/repo",
                &new_password("Cedar7!Moonlight".into()).unwrap()
            )
            .unwrap()
            .input_preferences
            .dictation_hotkey,
            applied.input_preferences.dictation_hotkey
        );
    }
    #[test]
    fn auto_sync_is_opt_in_backoff_is_bounded_and_checkpoint_never_stores_password() {
        let transport = FakeTransport::default();
        let mut session = client(&transport);
        assert!(!session.status().auto_enabled);
        assert!(session.set_auto_enabled(true).is_err());
        session.sync(sample(), None, &transport).unwrap();
        session.set_auto_enabled(true).unwrap();
        let failure = error(BackendErrorCode::Provider, "offline");
        session.note_failure(&failure, 100);
        assert_eq!(session.status().next_retry_at, Some(102));
        assert!(!session.can_auto_sync(101));
        assert!(session.can_auto_sync(102));
        for _ in 0..5 {
            session.note_failure(&failure, 100);
        }
        assert_eq!(session.status().next_retry_at, None);
        assert!(!session.can_auto_sync(100000));
        session.observe_local(&sample());
        assert!(!session.can_auto_sync(100000));
        let mut changed = sample();
        changed.prompt = "new local change".into();
        session.observe_local(&changed);
        assert!(session.can_auto_sync(100000));
        let path = std::env::temp_dir().join(format!(
            "speak-more-sync-checkpoint-{}",
            uuid::Uuid::new_v4()
        ));
        session.save_checkpoint(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("Cedar7!Moonlight"));
        assert!(!String::from_utf8_lossy(&bytes).contains("password"));
        let restored = PrivateSyncSession::load_checkpoint(&path).unwrap();
        assert!(!restored.status().unlocked);
        assert!(restored.status().auto_enabled);
        assert!(!restored.can_auto_sync(100000));
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn two_clients_merge_independent_preferences_and_keep_prompt_conflict_review_bound_to_sha() {
        let transport = FakeTransport::default();
        let mut a = client(&transport);
        a.sync(sample(), None, &transport).unwrap();
        let mut b = client(&transport);
        b.sync(sample(), None, &transport).unwrap();
        let mut av = sample();
        av.input_preferences.audio_cue_on_record = false;
        av.prompt = "A".into();
        a.sync(av.clone(), None, &transport).unwrap();
        let mut bv = sample();
        bv.input_preferences.cursor_context_enabled = true;
        bv.prompt = "B".into();
        let conflict = b
            .sync(bv.clone(), None, &transport)
            .unwrap()
            .status
            .conflict
            .unwrap();
        assert_eq!(conflict.fields, vec!["prompt"]);
        assert_eq!(conflict.local.prompt, "B");
        assert_eq!(conflict.cloud.prompt, "A");
        av.prompt = "A2".into();
        a.sync(av, None, &transport).unwrap();
        let sha = transport.0.borrow().as_ref().unwrap().sha.clone();
        let stale = SyncResolution {
            remote_sha: conflict.remote_sha,
            local: conflict.local,
            choices: std::collections::BTreeMap::from([("prompt".into(), FieldChoice::Local)]),
        };
        let reviewed = b
            .sync_resolved(bv.clone(), Some(stale), &transport)
            .unwrap();
        assert_eq!(reviewed.status.state, "conflict");
        assert_eq!(transport.0.borrow().as_ref().unwrap().sha, sha);
        let conflict = reviewed.status.conflict.unwrap();
        assert_eq!(conflict.cloud.prompt, "A2");
        let chosen = b
            .sync_resolved(
                bv,
                Some(SyncResolution {
                    remote_sha: conflict.remote_sha,
                    local: conflict.local,
                    choices: std::collections::BTreeMap::from([(
                        "prompt".into(),
                        FieldChoice::Local,
                    )]),
                }),
                &transport,
            )
            .unwrap();
        let restored = chosen.cloud_snapshot.unwrap();
        assert_eq!(restored.prompt, "B");
        assert!(!restored.input_preferences.audio_cue_on_record);
        assert!(restored.input_preferences.cursor_context_enabled);
        b.acknowledge_restore().unwrap();
    }
    #[test]
    fn cloud_deletion_is_not_recreated_by_an_old_device_after_restart() {
        let transport = FakeTransport::default();
        let mut a = client(&transport);
        a.sync(sample(), None, &transport).unwrap();
        let mut b = client(&transport);
        b.sync(sample(), None, &transport).unwrap();
        b.set_auto_enabled(true).unwrap();
        let path =
            std::env::temp_dir().join(format!("speak-more-sync-delete-{}", uuid::Uuid::new_v4()));
        b.save_checkpoint(&path).unwrap();
        a.delete_cloud(&transport).unwrap();
        let mut old = PrivateSyncSession::load_checkpoint(&path).unwrap();
        old.unlock("Cedar7!Moonlight".into(), &transport).unwrap();
        assert!(old.sync(sample(), None, &transport).is_err());
        assert!(!old.status().auto_enabled);
        assert!(transport.0.borrow().is_none());
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn outcome_unknown_retries_read_back_before_any_second_write() {
        struct Unknown {
            inner: FakeTransport,
            writes: std::cell::Cell<usize>,
        }
        impl PrivateRepoTransport for Unknown {
            fn verify_owned_private_repo(&self, repo: &str) -> Result<String, BackendError> {
                self.inner.verify_owned_private_repo(repo)
            }
            fn read(&self, repo: &str) -> Result<Option<RemotePreferences>, BackendError> {
                self.inner.read(repo)
            }
            fn write(
                &self,
                repo: &str,
                sha: Option<&str>,
                bytes: &[u8],
            ) -> Result<String, BackendError> {
                self.writes.set(self.writes.get() + 1);
                self.inner.write(repo, sha, bytes)?;
                Err(error(
                    BackendErrorCode::OutcomeUnknown,
                    "network interrupted after commit",
                ))
            }
            fn delete(&self, repo: &str, sha: &str) -> Result<(), BackendError> {
                self.inner.delete(repo, sha)
            }
        }
        let transport = Unknown {
            inner: FakeTransport::default(),
            writes: std::cell::Cell::new(0),
        };
        let mut session = client(&transport);
        assert!(session.sync(sample(), None, &transport).is_err());
        assert_eq!(
            session
                .sync(sample(), None, &transport)
                .unwrap()
                .status
                .state,
            "synced"
        );
        assert_eq!(transport.writes.get(), 1);
    }
    #[test]
    fn account_switch_locks_before_upload_and_new_connection_does_not_inherit_auto_or_baseline() {
        struct Account {
            inner: FakeTransport,
            login: std::cell::RefCell<String>,
        }
        impl PrivateRepoTransport for Account {
            fn verify_owned_private_repo(&self, _: &str) -> Result<String, BackendError> {
                Ok(self.login.borrow().clone())
            }
            fn read(&self, repo: &str) -> Result<Option<RemotePreferences>, BackendError> {
                self.inner.read(repo)
            }
            fn write(
                &self,
                repo: &str,
                sha: Option<&str>,
                bytes: &[u8],
            ) -> Result<String, BackendError> {
                self.inner.write(repo, sha, bytes)
            }
            fn delete(&self, repo: &str, sha: &str) -> Result<(), BackendError> {
                self.inner.delete(repo, sha)
            }
        }
        let transport = Account {
            inner: FakeTransport::default(),
            login: std::cell::RefCell::new("me".into()),
        };
        let mut session = client(&transport);
        session.sync(sample(), None, &transport).unwrap();
        session.set_auto_enabled(true).unwrap();
        let previous = transport
            .inner
            .0
            .borrow()
            .as_ref()
            .unwrap()
            .envelope_bytes
            .clone();
        *transport.login.borrow_mut() = "other".into();
        let mut changed = sample();
        changed.prompt = "must not upload".into();
        assert_eq!(
            session.sync(changed, None, &transport).unwrap_err().code,
            BackendErrorCode::PermissionDenied
        );
        assert!(!session.status().auto_enabled);
        assert!(!session.status().unlocked);
        assert_eq!(
            transport.inner.0.borrow().as_ref().unwrap().envelope_bytes,
            previous
        );
        session
            .connect("other/new-repo".into(), &transport)
            .unwrap();
        assert!(!session.status().auto_enabled);
        assert!(session.status().remote_sha.is_none());
        assert!(session.set_auto_enabled(true).is_err());
    }
    #[test]
    fn valid_large_dictionary_can_be_encrypted_beyond_two_megabytes() {
        let mut value = sample();
        value.vocabulary = (0..8500)
            .map(|i| format!("{i:05}{}", "界".repeat(90)))
            .collect();
        assert!(serde_json::to_vec(&value).unwrap().len() > 2 * 1024 * 1024);
        let password = new_password("Cedar7!Moonlight".into()).unwrap();
        let encrypted = encrypt(&value, "me/repo", &password).unwrap();
        assert_eq!(decrypt(&encrypted, "me/repo", &password).unwrap(), value);
    }
    #[test]
    fn two_clients_merge_concurrent_word_deletion_and_addition_without_resurrection() {
        let transport = FakeTransport::default();
        let mut a = PrivateSyncSession::default();
        let mut b = PrivateSyncSession::default();
        a.connect("me/repo".into(), &transport).unwrap();
        a.unlock("Cedar7!Moonlight".into(), &transport).unwrap();
        a.sync(sample(), None, &transport).unwrap();
        b.connect("me/repo".into(), &transport).unwrap();
        b.unlock("Cedar7!Moonlight".into(), &transport).unwrap();
        b.sync(sample(), None, &transport).unwrap();
        let mut deleted = sample();
        deleted.vocabulary.clear();
        a.sync(deleted, None, &transport).unwrap();
        let mut added = sample();
        added.vocabulary.push("other".into());
        let merged = b.sync(added, None, &transport).unwrap();
        assert_eq!(merged.status.state, "restore_pending");
        assert_eq!(merged.cloud_snapshot.unwrap().vocabulary, vec!["other"]);
    }
    #[test]
    fn strict_scope_rejects_history_credentials_and_device_fields() {
        let mut value = serde_json::to_value(sample()).unwrap();
        for key in ["history", "audio", "apiKey", "microphone", "model"] {
            value[key] = serde_json::json!("SECRET");
            assert!(serde_json::from_value::<PrivateSyncSnapshot>(value.clone()).is_err());
            value.as_object_mut().unwrap().remove(key);
        }
    }
    #[test]
    fn github_http_parser_classifies_cas_and_never_leaks_response_secrets() {
        let (status, value) = parse_gh_response(
            b"HTTP/2.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"private\":true}",
        )
        .unwrap();
        assert_eq!(status, 200);
        assert_eq!(value["private"], true);
        assert!(!parse_gh_response(b"SECRET")
            .unwrap_err()
            .message
            .contains("SECRET"));
        assert_eq!(
            classify_http(409, true).code,
            BackendErrorCode::InvalidState
        );
        assert_eq!(
            classify_http(503, true).code,
            BackendErrorCode::OutcomeUnknown
        );
    }
    #[test]
    fn repo_validation_rejects_urls_and_path_injection() {
        assert!(validate_repo("my-user/speak-more-sync").is_ok());
        for repo in [
            "https://github.com/me/repo",
            "me/../other",
            "me/repo?x=y",
            "me/repo/extra",
            "-me/repo",
        ] {
            assert!(validate_repo(repo).is_err());
        }
    }
    #[derive(Default)]
    struct FakeTransport(std::cell::RefCell<Option<RemotePreferences>>);
    impl PrivateRepoTransport for FakeTransport {
        fn verify_owned_private_repo(&self, _: &str) -> Result<String, BackendError> {
            Ok("me".into())
        }
        fn read(&self, _: &str) -> Result<Option<RemotePreferences>, BackendError> {
            Ok(self.0.borrow().clone())
        }
        fn write(
            &self,
            _: &str,
            expected: Option<&str>,
            bytes: &[u8],
        ) -> Result<String, BackendError> {
            if self.0.borrow().as_ref().map(|r| r.sha.as_str()) != expected {
                return Err(error(BackendErrorCode::InvalidState, "CAS conflict"));
            }
            let sha = format!("{}-next", expected.unwrap_or("initial"));
            *self.0.borrow_mut() = Some(RemotePreferences {
                sha: sha.clone(),
                envelope_bytes: bytes.to_vec(),
            });
            Ok(sha)
        }
        fn delete(&self, _: &str, expected: &str) -> Result<(), BackendError> {
            assert_eq!(self.0.borrow().as_ref().unwrap().sha, expected);
            *self.0.borrow_mut() = None;
            Ok(())
        }
    }
    #[test]
    fn remote_change_requires_explicit_choice_and_new_changes_reprompt() {
        let transport = FakeTransport::default();
        let mut first = PrivateSyncSession::default();
        first.connect("me/repo".into(), &transport).unwrap();
        first.unlock("Cedar7!Moonlight".into(), &transport).unwrap();
        assert_eq!(
            first.sync(sample(), None, &transport).unwrap().status.state,
            "synced"
        );
        let mut second = PrivateSyncSession::default();
        second.connect("me/repo".into(), &transport).unwrap();
        second
            .unlock("Cedar7!Moonlight".into(), &transport)
            .unwrap();
        let mut local = sample();
        local.prompt = "local edit".into();
        assert_eq!(
            second
                .sync(local.clone(), None, &transport)
                .unwrap()
                .status
                .state,
            "conflict"
        );
        transport.0.borrow_mut().as_mut().unwrap().sha = "changed-remotely".into();
        assert_eq!(
            second
                .sync(local.clone(), Some(SyncChoice::Local), &transport)
                .unwrap()
                .status
                .state,
            "conflict"
        );
        let restore = second
            .sync(local, Some(SyncChoice::Cloud), &transport)
            .unwrap();
        assert_eq!(restore.status.state, "restore_pending");
        assert_eq!(restore.cloud_snapshot, Some(sample()));
        assert_eq!(second.acknowledge_restore().unwrap().state, "synced");
        assert!(!second.lock().unlocked);
        assert_eq!(second.disconnect().state, "disconnected");
    }
    #[test]
    fn authenticated_roundtrip_rejects_wrong_password_tamper_and_other_repo() {
        let password = new_password("Cedar7!Moonlight".into()).unwrap();
        let envelope = encrypt(&sample(), "me/repo", &password).unwrap();
        assert_eq!(decrypt(&envelope, "me/repo", &password).unwrap(), sample());
        assert!(decrypt(&envelope, "other/repo", &password).is_err());
        assert!(decrypt(
            &envelope,
            "me/repo",
            &new_password("Copper8!Starlight".into()).unwrap()
        )
        .is_err());
        let mut tampered = envelope;
        tampered.ciphertext.replace_range(0..1, "!");
        assert!(decrypt(&tampered, "me/repo", &password).is_err());
    }
}

#[cfg(test)]
#[path = "github_private_sync/live_acceptance.rs"]
mod live_acceptance;
