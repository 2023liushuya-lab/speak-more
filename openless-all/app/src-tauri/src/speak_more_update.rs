//! Speak More's macOS release channel. No feed, key, URL or package bytes come from IPC.
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{ipc::Channel, Manager, Webview};
use tauri_plugin_updater::{Error as UpdaterError, Update, UpdaterExt};

const FEED_URL: &str =
    "https://raw.githubusercontent.com/2023liushuya-lab/speak-more-downloads/main/latest.json";

const MAX_PRE_UPDATE_BACKUPS: usize = 5;
const BACKUP_CONFIG_FILES: &[&str] = &[
    "preferences.json",
    "dictionary.json",
    "style-packs.json",
    "history.json",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Offer {
    rid: tauri::ResourceId,
    version: String,
    notes: Option<String>,
}

#[derive(Debug, thiserror::Error)]
enum DownloadFailure {
    #[error("{0}")]
    Network(#[from] reqwest::Error),
    #[error("无法读写更新临时文件，请检查可用磁盘空间和目录权限。")]
    File(#[from] std::io::Error),
    #[error("更新服务器返回 HTTP {0}。")]
    Status(reqwest::StatusCode),
    #[error("更新包下载中断，请检查网络或代理连接后重试。")]
    Interrupted,
    #[error("服务器返回的更新包分段与已下载内容不匹配，请重新检查更新。")]
    InvalidRange,
}

impl DownloadFailure {
    fn retryable(&self) -> bool {
        match self {
            Self::Network(e) => !e.is_builder() && !e.is_redirect(),
            Self::Interrupted => true,
            Self::Status(s) => s.is_server_error() || matches!(s.as_u16(), 408 | 429),
            _ => false,
        }
    }

    fn message(self) -> String {
        match self {
            Self::Network(e) if e.is_timeout() => "下载更新包超时，请检查网络或代理后重试。".into(),
            Self::Network(_) => "下载更新包时连接中断，请检查网络或代理后重试。".into(),
            other => other.to_string(),
        }
    }
}

// Parse the inclusive bounds and complete length before appending a single byte.
fn partial_response_bounds(value: &str, offset: u64) -> Option<(u64, u64)> {
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start: u64 = start.parse().ok()?;
    let end: u64 = end.parse().ok()?;
    let total: u64 = total.parse().ok()?;
    (start == offset && start <= end && end < total).then(|| (end + 1, total))
}

async fn download_attempt(
    client: &reqwest::Client,
    url: &reqwest::Url,
    file: &mut tokio::io::BufWriter<tokio::fs::File>,
    known_total: &mut Option<u64>,
    report: &mut impl FnMut(u64),
) -> Result<u64, DownloadFailure> {
    use reqwest::{header, StatusCode};
    use tokio::io::{AsyncSeekExt, AsyncWriteExt};

    let mut offset = file.stream_position().await?;
    let mut request = client
        .get(url.clone())
        .header(header::ACCEPT_ENCODING, "identity");
    if offset > 0 {
        request = request.header(header::RANGE, format!("bytes={offset}-"));
    }
    let mut response = request.send().await?;
    let end = match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            let (end, total) = response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| partial_response_bounds(s, offset))
                .ok_or(DownloadFailure::InvalidRange)?;
            if known_total.is_some_and(|old| old != total)
                || response
                    .content_length()
                    .is_some_and(|len| len != end - offset)
            {
                return Err(DownloadFailure::InvalidRange);
            }
            *known_total = Some(total);
            Some(end)
        }
        StatusCode::OK => {
            if offset > 0 {
                // Seeking flushes any buffered prefix before truncating the file.
                file.rewind().await?;
                file.get_ref().set_len(0).await?;
                offset = 0;
                report(0);
            }
            *known_total = response.content_length();
            *known_total
        }
        status => return Err(DownloadFailure::Status(status)),
    };
    while let Some(chunk) = response.chunk().await? {
        let next = offset
            .checked_add(chunk.len() as u64)
            .ok_or(DownloadFailure::InvalidRange)?;
        if end.is_some_and(|end| next > end) {
            return Err(DownloadFailure::InvalidRange);
        }
        file.write_all(&chunk).await?;
        offset = next;
        if let Some(total) = known_total.filter(|total| *total > 0) {
            report(offset.saturating_mul(100) / total);
        }
    }
    if end.is_some_and(|end| end != offset) || known_total.is_some_and(|total| total != offset) {
        return Err(DownloadFailure::Interrupted);
    }
    Ok(offset)
}

async fn download_with_client(
    client: &reqwest::Client,
    url: &reqwest::Url,
    mut progress: impl FnMut(u64),
) -> Result<Vec<u8>, String> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt, BufWriter};

    // Anonymous files have no persistent path even if the app is killed mid-download.
    let temp = tempfile::tempfile().map_err(|e| DownloadFailure::File(e).message())?;
    let mut file = BufWriter::with_capacity(256 * 1024, tokio::fs::File::from_std(temp));
    let mut known_total = None;
    let mut last_percent = None;
    let mut report = |percent| {
        if last_percent != Some(percent) {
            last_percent = Some(percent);
            progress(percent);
        }
    };
    let mut retries = 0;
    let length = loop {
        match download_attempt(client, url, &mut file, &mut known_total, &mut report).await {
            Ok(length) => break length,
            Err(err) if retries < 4 && err.retryable() => {
                tokio::time::sleep(Duration::from_millis(400 << retries)).await;
                retries += 1;
            }
            Err(err) => return Err(err.message()),
        }
    };
    file.rewind()
        .await
        .map_err(|e| DownloadFailure::File(e).message())?;
    let length = usize::try_from(length).map_err(|_| "更新包过大，无法载入内存。")?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| "可用内存不足，无法载入更新包。")?;
    bytes.resize(length, 0);
    file.into_inner()
        .read_exact(&mut bytes)
        .await
        .map_err(|e| DownloadFailure::File(e).message())?;
    report(100);
    Ok(bytes)
}

async fn download_package(
    url: &reqwest::Url,
    progress: impl FnMut(u64),
) -> Result<Vec<u8>, String> {
    static CLIENT: once_cell::sync::OnceCell<reqwest::Client> = once_cell::sync::OnceCell::new();
    let client = CLIENT
        .get_or_try_init(|| {
            reqwest::Client::builder()
                .https_only(true)
                .connect_timeout(Duration::from_secs(20))
                .read_timeout(Duration::from_secs(30))
                .build()
        })
        .map_err(|e| DownloadFailure::Network(e).message())?;
    download_with_client(client, url, progress).await
}

#[cfg(test)]
mod download_tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    async fn accept_request(listener: &TcpListener) -> (TcpStream, String) {
        let (stream, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
        }
        (reader.into_inner(), headers.to_ascii_lowercase())
    }

    async fn interrupted_download(resume: bool) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/package", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let (prefix_written, received) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut first, headers) = accept_request(&listener).await;
            assert!(!headers.contains("\r\nrange:"));
            first
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nabcd")
                .await
                .unwrap();
            received.await.unwrap();
            drop(first);
            let (mut second, headers) = accept_request(&listener).await;
            assert!(headers.contains("\r\nrange: bytes=4-\r\n"));
            let response: &[u8] = if resume {
                b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-7/8\r\nContent-Length: 4\r\n\r\nefgh"
            } else {
                b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nnew"
            };
            second.write_all(response).await.unwrap();
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut signal = Some(prefix_written);
        let mut updates = Vec::new();
        let bytes = tokio::time::timeout(
            Duration::from_secs(10),
            download_with_client(&client, &url, |p| {
                if p == 50 {
                    signal.take().unwrap().send(()).unwrap();
                }
                updates.push(p);
            }),
        )
        .await
        .unwrap()
        .unwrap();
        server.await.unwrap();
        assert_eq!(
            bytes.as_slice(),
            if resume {
                b"abcdefgh".as_slice()
            } else {
                b"new".as_slice()
            }
        );
        assert_eq!(updates.last(), Some(&100));
        assert!(updates.windows(2).all(|pair| pair[0] != pair[1]));
    }

    #[tokio::test]
    async fn resumes_interrupted_response_with_range() {
        interrupted_download(true).await;
    }

    #[test]
    fn rejects_inconsistent_partial_content_bounds() {
        for value in ["bytes 0-7/8", "bytes 4-3/8", "bytes 4-8/8", "bytes 4-7/*"] {
            assert_eq!(partial_response_bounds(value, 4), None);
        }
    }

    #[tokio::test]
    async fn replaces_partial_file_when_server_ignores_range() {
        interrupted_download(false).await;
    }

    #[tokio::test]
    async fn classifies_read_timeout_and_truncated_response_in_chinese() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        // The socket listens but sends no response.
        let timeout = client
            .get(&url)
            .timeout(Duration::from_millis(100))
            .send()
            .await
            .unwrap_err();
        assert!(transient_feed_error(&timeout));
        assert!(DownloadFailure::Network(timeout).message().contains("超时"));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = accept_request(&listener).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\nabcd")
                .await
                .unwrap();
        });
        let interrupted = client
            .get(&url)
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap_err();
        server.await.unwrap();
        assert!(transient_feed_error(&interrupted));
        assert!(DownloadFailure::Network(interrupted)
            .message()
            .contains("网络或代理"));
    }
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
    let staging = tempfile::tempdir_in(&backups_root).map_err(|e| e.to_string())?;
    for file_name in BACKUP_CONFIG_FILES {
        let src = data_dir.join(file_name);
        match std::fs::copy(&src, staging.path().join(file_name)) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{file_name}：{e}")),
        }
    }
    std::fs::rename(staging.path(), &snapshot_dir).map_err(|e| e.to_string())?;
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

fn feed_endpoint(now: SystemTime) -> url::Url {
    let mut endpoint = url::Url::parse(FEED_URL).expect("built-in Speak More feed URL");
    let seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    endpoint
        .query_pairs_mut()
        .append_pair("t", &seconds.to_string());
    endpoint
}

fn valid_package_url(version: &str, url: &url::Url) -> bool {
    url.as_str() == format!(
        "https://github.com/2023liushuya-lab/speak-more-downloads/releases/download/v{version}/SpeakMore-macOS-arm64.app.tar.gz"
    )
}

fn update_error(error: UpdaterError) -> String {
    match error {
        UpdaterError::Io(ref io)
            if io.kind() == std::io::ErrorKind::PermissionDenied
                || io
                    .to_string()
                    .to_ascii_lowercase()
                    .contains("failed to move") =>
        {
            "无法替换 /Applications 中的 Speak More.app，请确认有写入权限，或手动下载安装。".into()
        }
        UpdaterError::Minisign(_)
        | UpdaterError::Base64(_)
        | UpdaterError::SignatureUtf8(_)
        | UpdaterError::MissingSignedVersion
        | UpdaterError::SignedVersionMismatch { .. } => {
            "更新包签名校验失败，请重新检查更新并下载。".into()
        }
        _ => format!("更新未完成：{error}"),
    }
}

fn transient_feed_error(error: &reqwest::Error) -> bool {
    error.is_timeout()
        || error.is_connect()
        || error.is_body()
        || error.is_decode() // reqwest reports truncated response bodies as decode errors
        || (error.is_request() && !error.is_builder())
        || error
            .status()
            .is_some_and(|s| s.is_server_error() || matches!(s.as_u16(), 408 | 429))
}

async fn request_manifest(
    client: &reqwest::Client,
) -> reqwest::Result<(reqwest::StatusCode, bytes::Bytes)> {
    let response = client
        .get(feed_endpoint(SystemTime::now()))
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .send()
        .await?
        .error_for_status()?;
    let status = response.status();
    let body = if status == reqwest::StatusCode::OK {
        response.bytes().await?
    } else {
        bytes::Bytes::new()
    };
    Ok((status, body))
}

async fn fetch_manifest(client: &reqwest::Client) -> Result<Option<serde_json::Value>, String> {
    let mut delays = [400, 800].into_iter();
    let (status, body) = loop {
        match request_manifest(client).await {
            Ok(response) => break response,
            Err(error) => {
                if let Some(ms) = delays.next().filter(|_| transient_feed_error(&error)) {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    continue;
                }
                return Err(if error.is_timeout() {
                    "检查更新超时，请检查网络或代理后重试。".into()
                } else {
                    format!("无法获取更新清单，请检查网络或代理后重试。详情：{error}")
                });
            }
        }
    };
    match status {
        reqwest::StatusCode::NO_CONTENT => Ok(None),
        reqwest::StatusCode::OK => serde_json::from_slice(&body)
            .map(Some)
            .map_err(|e| format!("更新清单格式无效：{e}")),
        _ => Err(format!("更新源返回异常状态（{status}），请稍后重试。")),
    }
}

#[tauri::command]
pub(crate) async fn speak_more_check_update(webview: Webview) -> Result<Option<Offer>, String> {
    main_window(&webview)?;
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    if !executable.ends_with("Contents/MacOS/openless") {
        return Err("请从安装好的 Speak More.app 检查更新。".into());
    }
    // Updater::check follows redirects. Fetch the fixed feed without redirects,
    // then use the plugin's normal target selection and signed-version checks.
    static FEED_CLIENT: once_cell::sync::OnceCell<reqwest::Client> =
        once_cell::sync::OnceCell::new();
    let client = FEED_CLIENT
        .get_or_try_init(|| {
            reqwest::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(20))
                .build()
        })
        .map_err(|e| e.to_string())?;
    let Some(manifest) = fetch_manifest(client).await? else {
        return Ok(None);
    };
    let updater = webview.updater_builder().build().map_err(update_error)?;
    let Some(update) = updater.restore_update(manifest).map_err(update_error)? else {
        return Ok(None);
    };
    if !valid_package_url(&update.version, &update.download_url) {
        return Err("更新包地址与 Speak More 发布版本不匹配。".into());
    }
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
    let bytes = download_package(&update.download_url, |percent| {
        let _ = progress.send(percent);
    })
    .await?;
    let (update, bytes) = tauri::async_runtime::spawn_blocking(move || {
        update.verify(&bytes)?;
        Ok::<_, UpdaterError>((update, bytes))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(update_error)?;
    let lease = core
        .claim_service_configuration()
        .map_err(|_| "正在录音或处理任务，请结束后再更新。")?
        .ok_or("无法锁定语音会话，请稍后重试。")?;
    let lease = tauri::async_runtime::spawn_blocking(move || {
        let dir =
            crate::persistence::data_dir().map_err(|e| format!("无法定位配置备份目录：{e}"))?;
        backup_user_data_before_update(&dir, &update.version)
            .map_err(|e| format!("更新前备份配置失败：{e}"))?;
        update.install(bytes).map_err(update_error)?;
        Ok::<_, String>(lease)
    })
    .await
    .map_err(|e| e.to_string())??;
    crate::restart_app_on_main_thread(
        webview.app_handle(),
        crate::restart_preparation::RestartIntent::Ordinary,
        Some(lease),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn cache_buster_only_adds_the_timestamp_to_the_fixed_feed() {
        assert_eq!(feed_endpoint(UNIX_EPOCH + Duration::from_secs(42)).as_str(),
            "https://raw.githubusercontent.com/2023liushuya-lab/speak-more-downloads/main/latest.json?t=42");
    }

    #[test]
    fn package_url_must_match_the_entire_versioned_release_url() {
        let expected = "https://github.com/2023liushuya-lab/speak-more-downloads/releases/download/v1.2.3/SpeakMore-macOS-arm64.app.tar.gz";
        let url = url::Url::parse(expected).unwrap();
        assert!(valid_package_url("1.2.3", &url));
        assert!(!valid_package_url("1.2.4", &url));
        for url in [
            format!("{expected}?x"),
            format!("{expected}#anchor"),
            expected.replace("github.com", "name@github.com"),
            expected.replace("github.com", "github.com:444"),
        ] {
            assert!(!valid_package_url("1.2.3", &url::Url::parse(&url).unwrap()));
        }
    }

    #[test]
    fn signature_and_install_errors_explain_the_recovery_action() {
        assert!(update_error(UpdaterError::MissingSignedVersion).contains("签名校验失败"));
        for error in [
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
            std::io::Error::other("Failed to move the new app into place"),
        ] {
            assert!(update_error(error.into()).contains("/Applications"));
        }
    }

    #[test]
    fn pre_update_backup_copies_present_user_configs_and_prunes_oldest_snapshots() {
        let root: PathBuf =
            std::env::temp_dir().join(format!("speak-more-update-backup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let expected = [
            "preferences.json",
            "dictionary.json",
            "style-packs.json",
            "history.json",
        ];
        for name in expected {
            fs::write(root.join(name), name).unwrap();
        }
        fs::write(root.join("ignored_secret.txt"), b"do-not-copy").unwrap();

        let snap = backup_user_data_before_update(&root, "0.1.0-beta.5").unwrap();
        assert_eq!(BACKUP_CONFIG_FILES, expected);
        for name in expected {
            assert_eq!(fs::read_to_string(snap.join(name)).unwrap(), name);
        }
        assert!(!snap.join("ignored_secret.txt").exists());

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
