use openless_core::{
    LocalAsrRuntime, LocalAsrTarget, ModelFile, ModelManifest, ModelStore, ModelStoreConfig,
};
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct HttpFixture {
    url: String,
    hits: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}
impl HttpFixture {
    async fn responses(responses: Vec<String>) -> Self {
        Self::responses_delayed(responses, std::time::Duration::ZERO).await
    }
    async fn responses_delayed(responses: Vec<String>, delay: std::time::Duration) -> Self {
        openless_core::net::set_use_system_proxy(false);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/model?credential=must-not-appear",
            listener.local_addr().unwrap()
        );
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let task = tokio::spawn(async move {
            for response in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    if socket.read(&mut byte).await.unwrap() == 0 {
                        break;
                    }
                    header.push(byte[0]);
                    assert!(header.len() <= 8192);
                }
                count.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(delay).await;
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        Self { url, hits, task }
    }
}
impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
struct DownloadFixture {
    root: std::path::PathBuf,
    store: Arc<ModelStore>,
    manifest: ModelManifest,
}
impl DownloadFixture {
    fn new(url: String) -> Self {
        let root =
            std::env::temp_dir().join(format!("speak-more-download-{}", uuid::Uuid::new_v4()));
        let store =
            Arc::new(ModelStore::new(ModelStoreConfig::new(root.clone()).unwrap()).unwrap());
        let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "qwen3-asr-0.6b").unwrap();
        let manifest = ModelManifest::new(
            target,
            "test/local",
            vec![ModelFile {
                path: "weights.bin".into(),
                url,
                size_bytes: 4,
                sha256: Some(hex::encode(Sha256::digest(b"test"))),
            }],
        )
        .unwrap();
        Self {
            root,
            store,
            manifest,
        }
    }
}
impl Drop for DownloadFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

struct SourceRecorder {
    calls: std::sync::Mutex<Vec<String>>,
    status: u16,
}
impl Default for SourceRecorder {
    fn default() -> Self {
        Self {
            calls: Default::default(),
            status: 404,
        }
    }
}
impl openless_core::ModelTransport for SourceRecorder {
    fn request(
        &self,
        request: openless_core::ModelTransportRequest,
    ) -> futures_util::future::BoxFuture<
        'static,
        Result<openless_core::ModelTransportResponse, openless_core::BackendError>,
    > {
        self.calls.lock().unwrap().push(request.url);
        let status = self.status;
        Box::pin(async move {
            Ok(openless_core::ModelTransportResponse {
                status,
                bytes: vec![],
                metadata: Default::default(),
            })
        })
    }
}

#[tokio::test]
async fn verified_builtin_modelscope_source_falls_back_to_its_original_pinned_hf_source() {
    let root =
        std::env::temp_dir().join(format!("speak-more-model-sources-{}", uuid::Uuid::new_v4()));
    let transport = Arc::new(SourceRecorder::default());
    let store = ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        transport.clone(),
    );
    let target = openless_core::experimental_asr::ExperimentalAsrModel::SenseVoice.target();
    let error = store
        .download_target(target.clone(), openless_core::LocalAsrMirror::Modelscope)
        .await
        .unwrap_err();
    assert!(error.message.contains("HTTP 404"));
    assert_eq!(*transport.calls.lock().unwrap(), vec![
        "https://modelscope.cn/models/fengge2024/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/9bd9398d89294cbf1964af126ff13e6890394cbc/model.int8.onnx",
        "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/2365baeacb507f821a0c8120fcee3d484dba7a07/model.int8.onnx",
    ], "only the two verified fixed-revision sources may be tried, once each for permanent failures");
    assert!(!store.is_installed(&target).unwrap());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn fallback_keeps_a_single_retry_budget_and_never_rewrites_unverified_pins_or_explicit_hf() {
    let root =
        std::env::temp_dir().join(format!("speak-more-source-policy-{}", uuid::Uuid::new_v4()));
    let target = openless_core::experimental_asr::ExperimentalAsrModel::SenseVoice.target();
    let transient = Arc::new(SourceRecorder {
        status: 503,
        ..Default::default()
    });
    let store = ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        transient.clone(),
    );
    let error = store
        .download_target(target.clone(), openless_core::LocalAsrMirror::Modelscope)
        .await
        .unwrap_err();
    assert!(error.retryable);
    let calls = transient.calls.lock().unwrap();
    assert_eq!(
        calls.len(),
        5,
        "fallback shares the original five-attempt cap"
    );
    assert!(calls[0].starts_with("https://modelscope.cn/"));
    assert!(calls[1].starts_with("https://huggingface.co/"));
    assert_eq!(calls[2], calls[0]);
    drop(calls);

    let explicit = Arc::new(SourceRecorder::default());
    let store = ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        explicit.clone(),
    );
    store
        .download_target(target.clone(), openless_core::LocalAsrMirror::Huggingface)
        .await
        .unwrap_err();
    assert_eq!(explicit.calls.lock().unwrap().len(), 1);
    assert!(explicit.calls.lock().unwrap()[0].starts_with("https://huggingface.co/"));

    let source = "https://modelscope.cn/models/fengge2024/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/9bd9398d89294cbf1964af126ff13e6890394cbc/model.int8.onnx";
    let unverified = Arc::new(SourceRecorder::default());
    let store = ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        unverified.clone(),
    );
    let manifest = ModelManifest::new(
        target,
        "unverified",
        vec![ModelFile {
            path: "model.int8.onnx".into(),
            url: source.into(),
            size_bytes: 4,
            sha256: Some("0".repeat(64)),
        }],
    )
    .unwrap();
    store.download(manifest).await.unwrap_err();
    assert_eq!(
        *unverified.calls.lock().unwrap(),
        [source],
        "a matching model ID or URL alone never authorizes an alternative source"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn permanent_http_error_keeps_status_without_reading_an_oversized_error_page() {
    let http = HttpFixture::responses(vec![
        response("404 Not Found", "private-error-page-contents");
        5
    ])
    .await;
    let fixture = DownloadFixture::new(http.url.clone());
    let error = fixture
        .store
        .download(fixture.manifest.clone())
        .await
        .unwrap_err();
    assert!(
        error.message.contains("HTTP 404"),
        "preserve the HTTP failure rather than replacing it with the chunk size limit: {error}"
    );
    assert!(!error.retryable);
    assert_eq!(
        http.hits.load(Ordering::SeqCst),
        1,
        "a permanent error must not repeat five requests"
    );
    assert!(!error.message.contains("private-error-page"));
    assert!(!error.message.contains("credential"));
    assert!(!fixture
        .root
        .join("qwen3-asr-0.6b/.openless-model-ready")
        .exists());
}

#[tokio::test]
async fn cancel_interrupts_transient_http_retry_backoff_without_another_request() {
    let http = HttpFixture::responses(vec![response("503 Service Unavailable", "busy"); 5]).await;
    let fixture = DownloadFixture::new(http.url.clone());
    let target = fixture.manifest.target.clone();
    let cancelled = async {
        while http.hits.load(Ordering::SeqCst) < 4 {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        assert!(fixture.store.cancel_download(&target).unwrap());
        std::time::Instant::now()
    };
    let download = async {
        let error = fixture
            .store
            .download(fixture.manifest.clone())
            .await
            .unwrap_err();
        assert_eq!(error.code, openless_core::BackendErrorCode::Cancelled);
        std::time::Instant::now()
    };
    let (cancelled_at, finished_at) =
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(cancelled, download)
        })
        .await
        .expect("local fixture must settle");
    assert!(
        finished_at.duration_since(cancelled_at) < std::time::Duration::from_millis(100),
        "cancel must wake the pending backoff, rather than waiting its 400ms sleep"
    );
    assert_eq!(http.hits.load(Ordering::SeqCst), 4);
    assert!(!fixture
        .root
        .join("qwen3-asr-0.6b/.openless-model-ready")
        .exists());
}

#[tokio::test]
async fn cancellation_after_the_last_range_never_commits_a_ready_package() {
    // Progress is intentionally throttled to 150ms. Wait for a real published
    // final-range progress event rather than assuming an immediate tiny body emits it.
    let http = HttpFixture::responses_delayed(
        vec![response("200 OK", "test")],
        std::time::Duration::from_millis(200),
    )
    .await;
    let fixture = DownloadFixture::new(http.url.clone());
    let store = Arc::downgrade(&fixture.store);
    let target = fixture.manifest.target.clone();
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = cancelled.clone();
    fixture.store.set_progress_sink(Arc::new(
        move |event: openless_core::ModelDownloadProgress| {
            if event.phase == openless_core::ModelDownloadPhase::Progress
                && event.bytes_downloaded == 4
            {
                assert!(store.upgrade().unwrap().cancel_download(&target).unwrap());
                observed.store(true, Ordering::SeqCst);
            }
        },
    ));
    let result = fixture.store.download(fixture.manifest.clone()).await;
    assert!(
        cancelled.load(Ordering::SeqCst),
        "the fixture must actually observe and cancel the final range"
    );
    let error = result.unwrap_err();
    assert_eq!(error.code, openless_core::BackendErrorCode::Cancelled);
    assert!(!fixture
        .root
        .join("qwen3-asr-0.6b/.openless-model-ready")
        .exists());
}

#[tokio::test]
async fn transient_http_errors_retry_with_a_finite_budget_and_can_recover() {
    for recover in [false, true] {
        let mut replies =
            vec![response("503 Service Unavailable", "temporary"); if recover { 2 } else { 5 }];
        if recover {
            replies.push(response("200 OK", "test"));
        }
        let http = HttpFixture::responses(replies).await;
        let fixture = DownloadFixture::new(http.url.clone());
        let result = fixture.store.download(fixture.manifest.clone()).await;
        if recover {
            assert!(result.unwrap().ready);
            assert_eq!(http.hits.load(Ordering::SeqCst), 3);
        } else {
            let error = result.unwrap_err();
            assert!(error.message.contains("HTTP 503"));
            assert!(error.retryable);
            assert_eq!(http.hits.load(Ordering::SeqCst), 5);
        }
    }
}

#[tokio::test]
async fn real_http_resume_preserves_verified_prefix_and_rejects_corrupt_final_bytes() {
    let http = HttpFixture::responses(vec![
        "HTTP/1.1 206 Partial Content\r\nContent-Length: 6\r\nContent-Range: bytes 4-9/10\r\nConnection: close\r\n\r\n456789".into()
    ]).await;
    let mut fixture = DownloadFixture::new(http.url.clone());
    fixture.manifest.files[0].size_bytes = 10;
    fixture.manifest.files[0].sha256 = Some(hex::encode(Sha256::digest(b"0123456789")));
    fixture.manifest.total_bytes = 10;
    let staging = fixture.root.join(".qwen3-asr-0.6b.staging");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("weights.bin"), b"0123").unwrap();
    std::fs::write(
        staging.join(".partial.idx"),
        br#"{"version":1,"files":{"weights.bin":4}}"#,
    )
    .unwrap();
    assert!(
        fixture
            .store
            .download(fixture.manifest.clone())
            .await
            .unwrap()
            .ready
    );
    assert_eq!(
        std::fs::read(fixture.root.join("qwen3-asr-0.6b/weights.bin")).unwrap(),
        b"0123456789"
    );
    assert_eq!(http.hits.load(Ordering::SeqCst), 1);

    let http = HttpFixture::responses(vec![response("200 OK", "oops")]).await;
    let fixture = DownloadFixture::new(http.url.clone());
    let error = fixture
        .store
        .download(fixture.manifest.clone())
        .await
        .unwrap_err();
    assert!(error.message.contains("checksum mismatch"));
    assert!(!fixture
        .root
        .join("qwen3-asr-0.6b/.openless-model-ready")
        .exists());
}

#[tokio::test]
#[ignore = "manual: one complete 239.5 MB SenseVoice download into an isolated disposable cache"]
async fn manual_real_sensevoice_download_verifies_the_complete_pinned_package() {
    struct OwnedCache(std::path::PathBuf);
    impl Drop for OwnedCache {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!(
        "speak-more-manual-sensevoice-{}",
        uuid::Uuid::new_v4()
    ));
    let owned = OwnedCache(root.clone());
    let model = openless_core::experimental_asr::ExperimentalAsrModel::SenseVoice;
    let target = model.target();
    let started = std::time::Instant::now();
    let store = ModelStore::new(ModelStoreConfig::new(root.clone()).unwrap()).unwrap();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(600),
        store.download_target(target.clone(), openless_core::LocalAsrMirror::Modelscope),
    )
    .await;
    let status = match result {
        Ok(Ok(status)) => status,
        _ => panic!(
            "model_id={} bytes=0 elapsed_ms={} integrity=failed",
            model.model_id(),
            started.elapsed().as_millis()
        ),
    };
    let expected: u64 = model.files().iter().map(|file| file.size_bytes).sum();
    let directory = store.model_dir(&target).unwrap();
    let sizes_match = model.files().iter().all(|file| {
        std::fs::metadata(directory.join(&file.path))
            .is_ok_and(|metadata| metadata.len() == file.size_bytes)
    });
    let verified = status.ready
        && sizes_match
        && status.downloaded_bytes == expected
        && directory
            .join(openless_core::model_store::MODEL_READY_SENTINEL)
            .is_file()
        && store.verify_pinned_target(&target).is_ok();
    assert!(
        verified,
        "model_id={} bytes={} elapsed_ms={} integrity=failed",
        model.model_id(),
        status.downloaded_bytes,
        started.elapsed().as_millis()
    );
    eprintln!(
        "model_id={} bytes={} elapsed_ms={} integrity=verified",
        model.model_id(),
        status.downloaded_bytes,
        started.elapsed().as_millis()
    );
    drop(owned);
    assert!(
        !root.exists(),
        "owned disposable model cache must be removed"
    );
}
