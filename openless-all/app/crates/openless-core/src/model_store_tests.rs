use super::*;

#[test]
fn experimental_ranges_are_bounded_without_changing_windows_transfers() {
    for model in crate::experimental_asr::ExperimentalAsrModel::ALL {
        assert_eq!(
            model_download_chunk_bytes(&model.target(), DEFAULT_MODEL_CHUNK_BYTES),
            4 * 1024 * 1024
        );
        assert_eq!(model_download_chunk_bytes(&model.target(), 4), 4);
        assert_eq!(model_download_chunk_bytes(&model.target(), 0), 1);
    }
    let windows =
        LocalAsrTarget::parse(LocalAsrRuntime::SherpaOnnx, "sense-voice-small-zh").unwrap();
    assert_eq!(
        model_download_chunk_bytes(&windows, DEFAULT_MODEL_CHUNK_BYTES),
        DEFAULT_MODEL_CHUNK_BYTES
    );
    let legacy = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "whisper-small").unwrap();
    assert_eq!(
        model_download_chunk_bytes(&legacy, DEFAULT_MODEL_CHUNK_BYTES),
        DEFAULT_MODEL_CHUNK_BYTES
    );
}
use std::sync::atomic::AtomicUsize;

struct FakeTransport {
    calls: Arc<AtomicUsize>,
    body: Vec<u8>,
    ignore_range: bool,
}

struct BlockingTransport {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Semaphore>,
    body: Vec<u8>,
}

struct BlockingMetadataTransport {
    entered: Arc<tokio::sync::Notify>,
}

struct ModelCardTransport {
    calls: Arc<Mutex<Vec<String>>>,
}

impl ModelTransport for ModelCardTransport {
    fn request(
        &self,
        request: ModelTransportRequest,
    ) -> BoxFuture<'static, Result<ModelTransportResponse, BackendError>> {
        self.calls.lock().unwrap().push(request.url.clone());
        let bytes = if request.url.contains("/api/models/") {
            br#"{"downloads":7,"likes":3,"cardData":{}}"#.to_vec()
        } else {
            b"---\nlicense: apache-2.0\n---\n\n# Model\n\n[English](en) | [Chinese](zh)\n\nThe **first** [useful paragraph](https://example.test).\n\n## Details"
                .to_vec()
        };
        Box::pin(async move {
            Ok(ModelTransportResponse {
                status: 200,
                metadata: ModelHttpMetadata {
                    content_length: Some(bytes.len() as u64),
                    ..ModelHttpMetadata::default()
                },
                bytes,
            })
        })
    }
}

impl ModelTransport for BlockingMetadataTransport {
    fn request(
        &self,
        _: ModelTransportRequest,
    ) -> BoxFuture<'static, Result<ModelTransportResponse, BackendError>> {
        let entered = Arc::clone(&self.entered);
        Box::pin(async move {
            entered.notify_one();
            std::future::pending().await
        })
    }
}

impl ModelTransport for BlockingTransport {
    fn request(
        &self,
        request: ModelTransportRequest,
    ) -> BoxFuture<'static, Result<ModelTransportResponse, BackendError>> {
        let entered = Arc::clone(&self.entered);
        let release = Arc::clone(&self.release);
        let body = self.body.clone();
        Box::pin(async move {
            entered.notify_one();
            let permit = release.acquire_owned().await.unwrap();
            permit.forget();
            let (start, end) = request.range.unwrap();
            let bytes = body[start as usize..=end as usize].to_vec();
            Ok(ModelTransportResponse {
                status: 206,
                metadata: ModelHttpMetadata {
                    content_length: Some(bytes.len() as u64),
                    content_range: Some(ModelContentRange {
                        start,
                        end,
                        total: body.len() as u64,
                    }),
                    link: None,
                },
                bytes,
            })
        })
    }
}
impl ModelTransport for FakeTransport {
    fn request(
        &self,
        request: ModelTransportRequest,
    ) -> BoxFuture<'static, Result<ModelTransportResponse, BackendError>> {
        let calls = Arc::clone(&self.calls);
        let body = self.body.clone();
        let ignore_range = self.ignore_range;
        Box::pin(async move {
            calls.fetch_add(1, Ordering::Relaxed);
            let total = body.len() as u64;
            let (status, bytes, content_range) = match request.range {
                Some(_) if ignore_range => (200, body, None),
                Some((start, end)) => {
                    let bytes =
                        body[start as usize..=(end as usize).min(body.len() - 1)].to_vec();
                    (206, bytes, Some(ModelContentRange { start, end, total }))
                }
                None => (200, body, None),
            };
            assert!(bytes.len() as u64 <= request.max_response_bytes);
            Ok(ModelTransportResponse {
                status,
                metadata: ModelHttpMetadata {
                    content_length: Some(bytes.len() as u64),
                    content_range,
                    link: None,
                },
                bytes,
            })
        })
    }
}

#[test]
fn path_validation_rejects_traversal_and_absolute_names() {
    assert!(validate_model_path("weights/model.bin").is_ok());
    assert!(validate_model_path("../model.bin").is_err());
    assert!(validate_model_path("/tmp/model.bin").is_err());
    assert!(validate_model_path("C:\\\\model.bin").is_err());
}

#[test]
fn hf_tree_uses_catalog_selector_and_lfs_checksum() {
    let checksum = "a".repeat(64);
    let entries = vec![
        serde_json::json!({"type":"directory","path":"nested"}),
        serde_json::json!({"type":"file","path":"ggml-base.bin","size":3}),
        serde_json::json!({"type":"file","path":"ggml-small.bin","size":3,"lfs":{"oid":format!("sha256:{checksum}"),"size":4}}),
    ];
    let files = parse_hf_tree_page("ggerganov/whisper.cpp", "whisper-small", &entries).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "ggml-small.bin");
    assert_eq!(files[0].size_bytes, 4);
    assert_eq!(files[0].sha256.as_deref(), Some(checksum.as_str()));
    assert!(parse_hf_tree_page(
        "ggerganov/whisper.cpp",
        "whisper-small",
        &[serde_json::json!({"type":"file","path":"../x"})]
    )
    .is_err());
}

#[test]
fn hf_tree_accepts_bare_lfs_oid_from_live_api() {
    // Shape returned by huggingface.co and hf-mirror.com for Qwen/Qwen3-ASR-0.6B
    // (2026-09-13): `lfs.oid` is the bare hex digest, without a `sha256:` prefix.
    let entries = vec![serde_json::json!({
        "type": "file",
        "oid": "3d4b2a1f0e9c8b7a6d5e4f3a2b1c0d9e8f7a6b5c",
        "size": 1876091704u64,
        "path": "model.safetensors",
        "lfs": {
            "oid": "79d6cbd4c98c7bbffe9db2edac07f56cd6637d0d5944b27f6c2b8353840323ea",
            "size": 1876091704u64,
            "pointerSize": 135
        }
    })];
    let files = parse_hf_tree_page("Qwen/Qwen3-ASR-0.6B", "qwen3-asr-0.6b", &entries).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "model.safetensors");
    assert_eq!(files[0].size_bytes, 1_876_091_704);
    assert_eq!(
        files[0].sha256.as_deref(),
        Some("79d6cbd4c98c7bbffe9db2edac07f56cd6637d0d5944b27f6c2b8353840323ea")
    );
}

#[test]
fn modelscope_uses_explicit_catalog_repository_and_checksum() {
    let catalog = ModelCatalog::standard();
    let qwen = catalog
        .find(LocalAsrRuntime::Generic, "qwen3-asr-0.6b")
        .unwrap();
    let checksum = "a".repeat(64);
    let files = parse_modelscope_files(
        qwen,
        "Qwen/Qwen3-ASR-0.6B",
        &[
            serde_json::json!({"Type":"blob","Path":"config.json","Size":6193,"Sha256":checksum}),
            serde_json::json!({"Type":"blob","Path":"README.md","Size":10,"Sha256":"b".repeat(64)}),
        ],
    )
    .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "config.json");
    assert_eq!(files[0].sha256.as_deref(), Some(checksum.as_str()));
    let url = url::Url::parse(&files[0].url).unwrap();
    assert_eq!(url.host_str(), Some("modelscope.cn"));
    assert!(url
        .query_pairs()
        .any(|(key, value)| key == "FilePath" && value == "config.json"));

    assert!(catalog
        .find(LocalAsrRuntime::Generic, "whisper-small")
        .unwrap()
        .modelscope_repository
        .is_none());
}

#[test]
fn hf_link_pagination_accepts_same_origin_and_rejects_redirected_origin() {
    let current = "https://huggingface.co/api/models/org/model/tree/main?limit=1000";
    assert_eq!(
        next_hf_link(
            "<https://huggingface.co/api/models/org/model/tree/main?cursor=next>; rel=\"next\"",
            current,
            "https://huggingface.co",
        )
        .unwrap()
        .as_deref(),
        Some("https://huggingface.co/api/models/org/model/tree/main?cursor=next")
    );
    assert!(next_hf_link(
        "<https://evil.example/tree?cursor=next>; rel=\"next\"",
        current,
        "https://huggingface.co",
    )
    .is_err());
}

#[test]
fn range_contract_accepts_complete_or_exact_partial_responses() {
    let complete = ModelTransportResponse {
        status: 200,
        bytes: vec![0; 4],
        metadata: ModelHttpMetadata {
            content_length: Some(4),
            ..ModelHttpMetadata::default()
        },
    };
    assert!(validate_range_response(&complete, 0, 3, 4).is_ok());
    let partial = ModelTransportResponse {
        status: 206,
        bytes: vec![0; 2],
        metadata: ModelHttpMetadata {
            content_length: Some(2),
            content_range: Some(ModelContentRange {
                start: 2,
                end: 3,
                total: 4,
            }),
            link: None,
        },
    };
    assert!(validate_range_response(&partial, 2, 3, 4).is_ok());
    assert!(validate_range_response(&partial, 0, 1, 4).is_err());
    let modelscope_partial = ModelTransportResponse {
        status: 200,
        ..partial
    };
    assert!(validate_range_response(&modelscope_partial, 2, 3, 4).is_ok());
}

#[tokio::test]
async fn download_rejects_insufficient_disk_before_network_or_staging() {
    // Full model plus an equally sized staging allowance and 64MiB headroom.
    let required = 2 * 4 + 64 * 1024 * 1024;
    for free in [0, required - 1, required] {
        let root =
            std::env::temp_dir().join(format!("openless-model-space-{}", uuid::Uuid::new_v4()));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut store = ModelStore::with_transport(
            ModelStoreConfig::new(root.clone()).unwrap(),
            Arc::new(FakeTransport {
                calls: calls.clone(),
                body: b"test".to_vec(),
                ignore_range: false,
            }),
        );
        store.available_space = Arc::new(move |_| Ok(free));
        let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "qwen3-asr-0.6b").unwrap();
        let manifest = ModelManifest::new(
            target.clone(),
            "org/demo",
            vec![ModelFile {
                path: "weights.bin".into(),
                url: "https://example.test/weights.bin".into(),
                size_bytes: 4,
                sha256: Some(hex::encode(Sha256::digest(b"test"))),
            }],
        )
        .unwrap();
        let result = store.download(manifest).await;
        if free < required {
            let error = result.unwrap_err();
            assert!(error.message.contains("磁盘空间不足"));
            assert_eq!(calls.load(Ordering::Relaxed), 0);
            assert!(!root.join(staging_dir_name(&target)).exists());
            assert!(!store.is_installed(&target).unwrap());
        } else {
            assert!(result.unwrap().ready);
            assert_eq!(calls.load(Ordering::Relaxed), 1);
        }
        let _ = std::fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn download_resumes_ranges_and_writes_ready_sentinel() {
    let root =
        std::env::temp_dir().join(format!("openless-model-store-{}", uuid::Uuid::new_v4()));
    let body = b"0123456789".to_vec();
    let calls = Arc::new(AtomicUsize::new(0));
    let transport = Arc::new(FakeTransport {
        calls: Arc::clone(&calls),
        body: body.clone(),
        ignore_range: false,
    });
    let mut config = ModelStoreConfig::new(root.clone()).unwrap();
    config.chunk_size_bytes = 4;
    let store = ModelStore::with_transport(config, transport);
    let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "qwen3-asr-0.6b").unwrap();
    let manifest = ModelManifest::new(
        target.clone(),
        "org/demo",
        vec![ModelFile {
            path: "weights.bin".into(),
            url: "https://example.test/weights.bin".into(),
            size_bytes: body.len() as u64,
            sha256: Some(hex::encode(Sha256::digest(&body))),
        }],
    )
    .unwrap();
    let staging = root.join(staging_dir_name(&target));
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("weights.bin"), &body[..4]).unwrap();
    std::fs::write(
        staging.join(MODEL_PARTIAL_INDEX),
        br#"{"version":1,"files":{"weights.bin":4}}"#,
    )
    .unwrap();
    let status = store.download(manifest.clone()).await.unwrap();
    assert!(status.ready);
    assert_eq!(
        std::fs::read(root.join("qwen3-asr-0.6b/weights.bin")).unwrap(),
        body
    );
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn sherpa_download_creates_runtime_parent_before_commit() {
    let root = std::env::temp_dir().join(format!(
        "openless-sherpa-model-store-{}",
        uuid::Uuid::new_v4()
    ));
    let body = b"0123456789".to_vec();
    let transport = Arc::new(FakeTransport {
        calls: Arc::new(AtomicUsize::new(0)),
        body: body.clone(),
        ignore_range: false,
    });
    let mut config = ModelStoreConfig::new(root.clone()).unwrap();
    config.chunk_size_bytes = 4;
    let store = ModelStore::with_transport(config, transport);
    let target =
        LocalAsrTarget::parse(LocalAsrRuntime::SherpaOnnx, "sense-voice-small-zh").unwrap();
    let manifest = ModelManifest::new(
        target,
        "org/demo",
        vec![ModelFile {
            path: "weights.bin".into(),
            url: "https://example.test/weights.bin".into(),
            size_bytes: body.len() as u64,
            sha256: Some(hex::encode(Sha256::digest(&body))),
        }],
    )
    .unwrap();

    let result = store.download(manifest).await;

    assert!(result.is_ok(), "Sherpa model download failed: {result:?}");
    assert!(root
        .join("sherpa-onnx/sense-voice-small-zh/weights.bin")
        .is_file());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn model_list_restores_trusted_partial_bytes_and_cleans_bad_indexes() {
    let root = std::env::temp_dir().join(format!(
        "openless-model-list-partial-{}",
        uuid::Uuid::new_v4()
    ));
    let store = ModelStore::new(ModelStoreConfig::new(root.clone()).unwrap()).unwrap();
    let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "qwen3-asr-0.6b").unwrap();
    let staging = root.join(staging_dir_name(&target));
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("weights.bin"), b"1234").unwrap();
    std::fs::write(
        staging.join(MODEL_PARTIAL_INDEX),
        br#"{"version":1,"files":{"weights.bin":4}}"#,
    )
    .unwrap();

    let models = store.list_models(LocalAsrRuntime::Generic).unwrap();
    assert_eq!(
        models
            .iter()
            .find(|model| model.target == target)
            .unwrap()
            .downloaded_bytes,
        4
    );
    let manifest = ModelManifest::new(
        target.clone(),
        "org/demo",
        vec![ModelFile {
            path: "weights.bin".into(),
            url: "https://example.test/weights.bin".into(),
            size_bytes: 8,
            sha256: None,
        }],
    )
    .unwrap();
    assert_eq!(store.status(&manifest).unwrap().downloaded_bytes, 4);

    std::fs::write(
        staging.join(MODEL_PARTIAL_INDEX),
        br#"{"version":1,"files":{"../escape":4}}"#,
    )
    .unwrap();
    let models = store.list_models(LocalAsrRuntime::Generic).unwrap();
    assert_eq!(
        models
            .iter()
            .find(|model| model.target == target)
            .unwrap()
            .downloaded_bytes,
        0
    );
    assert!(!staging.exists());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn model_card_falls_back_to_the_first_useful_readme_paragraph() {
    let root = std::env::temp_dir().join(format!(
        "openless-model-card-readme-{}",
        uuid::Uuid::new_v4()
    ));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let store = ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        Arc::new(ModelCardTransport {
            calls: Arc::clone(&calls),
        }),
    );

    let card = store
        .fetch_hf_model_card(
            "qwen3-asr-0.6b",
            "Qwen/Qwen3-ASR-0.6B",
            "https://huggingface.co",
        )
        .await
        .unwrap();

    assert_eq!(card.downloads, 7);
    assert_eq!(card.likes, 3);
    assert_eq!(card.description, "The first useful paragraph.");
    assert_eq!(calls.lock().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn cancellation_during_the_final_range_never_commits_ready() {
    let root =
        std::env::temp_dir().join(format!("openless-model-cancel-{}", uuid::Uuid::new_v4()));
    let body = b"0123".to_vec();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let store = Arc::new(ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        Arc::new(BlockingTransport {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            body: body.clone(),
        }),
    ));
    let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "qwen3-asr-1.7b").unwrap();
    let manifest = ModelManifest::new(
        target.clone(),
        "org/cancelled",
        vec![ModelFile {
            path: "weights.bin".into(),
            url: "https://example.test/weights.bin".into(),
            size_bytes: body.len() as u64,
            sha256: Some(hex::encode(Sha256::digest(&body))),
        }],
    )
    .unwrap();
    let task = tokio::spawn({
        let store = Arc::clone(&store);
        async move { store.download(manifest).await }
    });
    entered.notified().await;
    assert!(store.cancel_download(&target).unwrap());
    release.add_permits(1);
    assert_eq!(
        task.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    assert!(!root
        .join("qwen3-asr-1.7b")
        .join(MODEL_READY_SENTINEL)
        .exists());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn cancel_all_waits_until_active_downloads_reach_terminal_state() {
    let root = std::env::temp_dir().join(format!(
        "openless-model-cancel-all-{}",
        uuid::Uuid::new_v4()
    ));
    let body = b"0123".to_vec();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let store = Arc::new(ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        Arc::new(BlockingTransport {
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
            body: body.clone(),
        }),
    ));
    let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "qwen3-asr-0.6b").unwrap();
    let manifest = ModelManifest::new(
        target,
        "fixture",
        vec![ModelFile {
            path: "weights.bin".into(),
            url: "https://example.test/weights.bin".into(),
            size_bytes: body.len() as u64,
            sha256: None,
        }],
    )
    .unwrap();
    let download = tokio::spawn({
        let store = Arc::clone(&store);
        async move { store.download(manifest).await }
    });
    entered.notified().await;
    let cancel = tokio::spawn({
        let store = Arc::clone(&store);
        async move { store.cancel_all_downloads_and_wait().await }
    });
    cancel.await.unwrap().unwrap();
    assert_eq!(
        download.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn cancellation_covers_the_manifest_request_before_file_downloads_start() {
    let root = std::env::temp_dir().join(format!(
        "openless-model-manifest-cancel-{}",
        uuid::Uuid::new_v4()
    ));
    let entered = Arc::new(tokio::sync::Notify::new());
    let store = Arc::new(ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        Arc::new(BlockingMetadataTransport {
            entered: Arc::clone(&entered),
        }),
    ));
    let progress = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&progress);
    store.set_progress_sink(Arc::new(move |event| {
        captured.lock().unwrap().push(event);
    }));
    let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "whisper-small").unwrap();
    let download = tokio::spawn({
        let store = Arc::clone(&store);
        let target = target.clone();
        async move {
            store
                .download_target(target, crate::LocalAsrMirror::Huggingface)
                .await
        }
    });
    entered.notified().await;

    assert!(store.cancel_download(&target).unwrap());
    assert_eq!(
        download.await.unwrap().unwrap_err().code,
        BackendErrorCode::Cancelled
    );
    let terminal = progress.lock().unwrap().last().cloned().unwrap();
    assert_eq!(terminal.phase, ModelDownloadPhase::Cancelled);
    assert_eq!(terminal.runtime, LocalAsrRuntime::Generic);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn corrupt_partial_index_cleans_untrusted_staging_state() {
    let root = std::env::temp_dir().join(format!(
        "openless-model-corrupt-partial-{}",
        uuid::Uuid::new_v4()
    ));
    let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "qwen3-asr-0.6b").unwrap();
    let staging = root.join(staging_dir_name(&target));
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("weights.bin"), b"12").unwrap();
    std::fs::write(
        staging.join(MODEL_PARTIAL_INDEX),
        br#"{"version":1,"files":{"weights.bin":3}}"#,
    )
    .unwrap();
    let manifest = ModelManifest::new(
        target,
        "org/demo",
        vec![ModelFile {
            path: "weights.bin".into(),
            url: "https://example.test/weights.bin".into(),
            size_bytes: 4,
            sha256: None,
        }],
    )
    .unwrap();

    let partial = restore_partial_index(&staging, &manifest).unwrap();
    assert!(partial.files.is_empty());
    assert!(!staging.join("weights.bin").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn checksum_failure_never_commits_the_model() {
    let root =
        std::env::temp_dir().join(format!("openless-model-checksum-{}", uuid::Uuid::new_v4()));
    let body = b"wrong".to_vec();
    let store = ModelStore::with_transport(
        ModelStoreConfig::new(root.clone()).unwrap(),
        Arc::new(FakeTransport {
            calls: Arc::new(AtomicUsize::new(0)),
            body: body.clone(),
            ignore_range: false,
        }),
    );
    let progress = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&progress);
    store.set_progress_sink(Arc::new(move |event| {
        captured.lock().unwrap().push(event);
    }));
    let target = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "whisper-base").unwrap();
    let manifest = ModelManifest::new(
        target,
        "org/checksum",
        vec![ModelFile {
            path: "weights.bin".into(),
            url: "https://example.test/weights.bin".into(),
            size_bytes: body.len() as u64,
            sha256: Some("0".repeat(64)),
        }],
    )
    .unwrap();

    assert!(store
        .download(manifest)
        .await
        .unwrap_err()
        .message
        .contains("checksum"));
    assert!(!root.join("whisper-base").exists());
    let terminal = progress.lock().unwrap().last().cloned().unwrap();
    assert_eq!(terminal.phase, ModelDownloadPhase::Failed);
    assert!(terminal.error.unwrap().contains("checksum"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_migration_merges_missing_files_and_preserves_destination() {
    let root =
        std::env::temp_dir().join(format!("openless-model-migrate-{}", uuid::Uuid::new_v4()));
    let current = root.join("current");
    let legacy = root.join("legacy");
    std::fs::create_dir_all(current.join("whisper-base")).unwrap();
    std::fs::create_dir_all(legacy.join("whisper-base")).unwrap();
    std::fs::write(current.join("whisper-base/conflict.bin"), b"current").unwrap();
    std::fs::write(legacy.join("whisper-base/conflict.bin"), b"legacy").unwrap();
    std::fs::write(legacy.join("whisper-base/ggml-base.bin"), b"missing").unwrap();
    std::fs::write(legacy.join("whisper-base/.openless-asr-ready"), b"ready").unwrap();
    let store = ModelStore::new(ModelStoreConfig::new(current.clone()).unwrap()).unwrap();

    store.migrate_legacy_root(&legacy).unwrap();

    assert_eq!(
        std::fs::read(current.join("whisper-base/conflict.bin")).unwrap(),
        b"current"
    );
    assert_eq!(
        std::fs::read(current.join("whisper-base/ggml-base.bin")).unwrap(),
        b"missing"
    );
    assert!(current
        .join("whisper-base")
        .join(MODEL_READY_SENTINEL)
        .is_file());
    assert!(legacy.join("whisper-base/conflict.bin").is_file());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn archive_extraction_rejects_parent_paths() {
    let root =
        std::env::temp_dir().join(format!("openless-model-archive-{}", uuid::Uuid::new_v4()));
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    archive
        .start_file("../escape", zip::write::SimpleFileOptions::default())
        .unwrap();
    archive.write_all(b"escape").unwrap();
    let bytes = archive.finish().unwrap().into_inner();
    assert!(extract_archive_safely(&bytes, &root, 1024).is_err());
    assert!(!root.with_file_name("escape").exists());
}

#[test]
fn tar_archive_requires_declared_root_and_manifest_paths() {
    let staging =
        std::env::temp_dir().join(format!("openless-model-tar-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&staging).unwrap();
    let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    let mut archive = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_size(5);
    header.set_mode(0o600);
    header.set_cksum();
    archive
        .append_data(&mut header, "fixture/model.onnx", &b"model"[..])
        .unwrap();
    let encoder = archive.into_inner().unwrap();
    let bytes = encoder.finish().unwrap();
    std::fs::write(staging.join("model.tar.bz2"), bytes).unwrap();
    let spec = ModelArchiveSpec {
        file_path: "model.tar.bz2".into(),
        root_dir: "fixture".into(),
        required_paths: vec!["model.onnx".into()],
    };

    expand_tar_bz2_archive(&staging, &spec, 1024, 2048).unwrap();

    assert_eq!(std::fs::read(staging.join("model.onnx")).unwrap(), b"model");
    assert!(!staging.join("model.tar.bz2").exists());
    let _ = std::fs::remove_dir_all(staging);
}

#[test]
fn tar_archive_accepts_legacy_qwen_tokenizer_files() {
    let staging = std::env::temp_dir().join(format!(
        "openless-model-tar-tokenizer-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&staging).unwrap();
    let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    let mut archive = tar::Builder::new(encoder);
    for (path, bytes) in [
        ("fixture/tokenizer/vocab.json", &b"vocab"[..]),
        ("fixture/tokenizer/merges.txt", &b"merges"[..]),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        archive.append_data(&mut header, path, bytes).unwrap();
    }
    let encoder = archive.into_inner().unwrap();
    std::fs::write(staging.join("model.tar.bz2"), encoder.finish().unwrap()).unwrap();
    let spec = ModelArchiveSpec {
        file_path: "model.tar.bz2".into(),
        root_dir: "fixture".into(),
        required_paths: vec!["tokenizer/tokenizer.json".into()],
    };

    expand_tar_bz2_archive(&staging, &spec, 1024, 2048).unwrap();

    assert!(staging.join("tokenizer/vocab.json").is_file());
    assert!(staging.join("tokenizer/merges.txt").is_file());
    let _ = std::fs::remove_dir_all(staging);
}

#[test]
fn model_directories_are_scoped_by_runtime() {
    let root = std::env::temp_dir().join(format!(
        "openless-model-runtime-scope-{}",
        uuid::Uuid::new_v4()
    ));
    let store = ModelStore::new(ModelStoreConfig::new(root.clone()).unwrap()).unwrap();
    let generic = LocalAsrTarget::parse(LocalAsrRuntime::Generic, "whisper-small").unwrap();
    let foundry = LocalAsrTarget::parse(LocalAsrRuntime::Foundry, "whisper-small").unwrap();

    assert_eq!(
        store.model_dir(&generic).unwrap(),
        root.join("whisper-small")
    );
    assert_eq!(
        store.model_dir(&foundry).unwrap(),
        root.join("foundry-local")
    );
    assert_ne!(
        store.model_dir(&generic).unwrap(),
        store.model_dir(&foundry).unwrap()
    );
    assert!(store.delete_model(&foundry).is_err());
}

#[test]
fn whisper_turbo_falls_back_to_q5_without_sharing_delete_state() {
    let root = std::env::temp_dir().join(format!(
        "openless-whisper-q5-fallback-{}",
        uuid::Uuid::new_v4()
    ));
    let store = ModelStore::new(ModelStoreConfig::new(root.clone()).unwrap()).unwrap();
    let turbo =
        LocalAsrTarget::parse(LocalAsrRuntime::Generic, "whisper-large-v3-turbo").unwrap();
    let q5 =
        LocalAsrTarget::parse(LocalAsrRuntime::Generic, "whisper-large-v3-turbo-q5").unwrap();
    let q5_dir = store.model_dir(&q5).unwrap();
    std::fs::create_dir_all(&q5_dir).unwrap();
    std::fs::write(q5_dir.join("ggml-large-v3-turbo-q5_0.bin"), b"q5").unwrap();
    std::fs::write(q5_dir.join(MODEL_READY_SENTINEL), b"ready").unwrap();

    assert!(store.is_installed(&turbo).unwrap());
    assert_eq!(store.runtime_model_dir(&turbo).unwrap(), q5_dir);
    store.delete_model(&turbo).unwrap();
    assert!(store.is_installed(&q5).unwrap());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_layout_migration_maps_qwen_sherpa_and_whisper_q5() {
    let root = std::env::temp_dir().join(format!(
        "openless-model-layout-migrate-{}",
        uuid::Uuid::new_v4()
    ));
    let legacy = root.join("legacy");
    let current = root.join("current");
    std::fs::create_dir_all(legacy.join("qwen3-asr/qwen3-asr-0.6b")).unwrap();
    std::fs::write(
        legacy.join("qwen3-asr/qwen3-asr-0.6b/.openless-asr-ready"),
        b"ready",
    )
    .unwrap();
    std::fs::write(legacy.join("qwen3-asr/qwen3-asr-0.6b/config.json"), b"{}").unwrap();
    std::fs::create_dir_all(legacy.join("sherpa-onnx/sense-voice-small-zh")).unwrap();
    std::fs::write(
        legacy.join("sherpa-onnx/sense-voice-small-zh/model.int8.onnx"),
        b"model",
    )
    .unwrap();
    std::fs::write(
        legacy.join("sherpa-onnx/sense-voice-small-zh/tokens.txt"),
        b"tokens",
    )
    .unwrap();
    let qwen_sherpa_dir = legacy.join("sherpa-onnx/qwen3-asr-0.6b-int8");
    std::fs::create_dir_all(qwen_sherpa_dir.join("tokenizer")).unwrap();
    for path in [
        "conv_frontend.onnx",
        "encoder.int8.onnx",
        "decoder.int8.onnx",
        "tokenizer/vocab.json",
        "tokenizer/merges.txt",
    ] {
        std::fs::write(qwen_sherpa_dir.join(path), b"model").unwrap();
    }
    std::fs::create_dir_all(legacy.join("whisper-large-v3-turbo")).unwrap();
    std::fs::write(
        legacy.join("whisper-large-v3-turbo/ggml-large-v3-turbo-q5_0.bin"),
        b"q5",
    )
    .unwrap();
    let store = ModelStore::new(ModelStoreConfig::new(current.clone()).unwrap()).unwrap();
    let qwen_sherpa =
        LocalAsrTarget::parse(LocalAsrRuntime::SherpaOnnx, "qwen3-asr-0.6b-int8").unwrap();

    store.migrate_legacy_root(&legacy).unwrap();

    assert!(current
        .join("qwen3-asr-0.6b/.openless-model-ready")
        .is_file());
    assert!(current
        .join("sherpa-onnx/sense-voice-small-zh/model.int8.onnx")
        .is_file());
    assert!(current
        .join("sherpa-onnx/sense-voice-small-zh/.openless-model-ready")
        .is_file());
    assert!(store.is_installed(&qwen_sherpa).unwrap());
    assert_eq!(
        std::fs::read(current.join("whisper-large-v3-turbo-q5/ggml-large-v3-turbo-q5_0.bin"))
            .unwrap(),
        b"q5"
    );
    assert!(!legacy.join("qwen3-asr/qwen3-asr-0.6b").exists());
    assert!(!legacy.join("sherpa-onnx/sense-voice-small-zh").exists());
    assert!(!qwen_sherpa_dir.exists());
    assert!(!legacy
        .join("whisper-large-v3-turbo/ggml-large-v3-turbo-q5_0.bin")
        .exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_layout_migration_runs_in_place_for_the_default_root() {
    let root = std::env::temp_dir().join(format!(
        "openless-model-layout-in-place-{}",
        uuid::Uuid::new_v4()
    ));
    let source = root.join("qwen3-asr/qwen3-asr-0.6b");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("config.json"), b"{}").unwrap();
    std::fs::write(source.join(".ready"), b"ready").unwrap();
    std::fs::create_dir_all(root.join("whisper-small")).unwrap();
    std::fs::write(root.join("whisper-small/.openless-model-ready"), b"ready").unwrap();
    let store = ModelStore::new(ModelStoreConfig::new(root.clone()).unwrap()).unwrap();

    store.migrate_legacy_root(&root).unwrap();

    assert!(root.join("qwen3-asr-0.6b/config.json").is_file());
    assert!(root.join("qwen3-asr-0.6b/.openless-model-ready").is_file());
    assert!(!source.exists());
    assert!(!root.join("whisper-small").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn tar_archive_required_file_cannot_be_a_directory() {
    let staging = std::env::temp_dir().join(format!(
        "openless-model-tar-directory-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&staging).unwrap();
    let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    let mut archive = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Directory);
    header.set_size(0);
    header.set_mode(0o755);
    header.set_cksum();
    archive
        .append_data(&mut header, "fixture/model.onnx/", std::io::empty())
        .unwrap();
    let encoder = archive.into_inner().unwrap();
    let bytes = encoder.finish().unwrap();
    std::fs::write(staging.join("model.tar.bz2"), bytes).unwrap();
    let spec = ModelArchiveSpec {
        file_path: "model.tar.bz2".into(),
        root_dir: "fixture".into(),
        required_paths: vec!["model.onnx".into()],
    };

    assert!(expand_tar_bz2_archive(&staging, &spec, 1024, 2048).is_err());
    let _ = std::fs::remove_dir_all(staging);
}

#[test]
fn relocation_is_verified_and_old_root_is_removed_only_on_finish() {
    let base = std::env::temp_dir().join(format!(
        "openless-model-relocation-{}",
        uuid::Uuid::new_v4()
    ));
    let current = base.join("old/OpenLess/models");
    let next = base.join("new/OpenLess/models");
    std::fs::create_dir_all(current.join("whisper-base")).unwrap();
    std::fs::write(current.join("whisper-base/ggml-base.bin"), b"model").unwrap();
    let store = ModelStore::new(ModelStoreConfig::new(current.clone()).unwrap()).unwrap();

    store.relocate_root(next.clone()).unwrap();

    assert!(current.is_dir());
    assert_eq!(
        std::fs::read(next.join("whisper-base/ggml-base.bin")).unwrap(),
        b"model"
    );
    assert!(next.join(MODEL_RELOCATION_JOURNAL).is_file());
    drop(store);
    let _resumed = ModelStore::new(ModelStoreConfig::new(next.clone()).unwrap()).unwrap();
    assert!(!current.exists());
    assert!(!next.join(MODEL_RELOCATION_JOURNAL).exists());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn relocation_rejects_conflicting_destination_files() {
    let base = std::env::temp_dir().join(format!(
        "openless-model-relocation-conflict-{}",
        uuid::Uuid::new_v4()
    ));
    let current = base.join("old/OpenLess/models");
    let next = base.join("new/OpenLess/models");
    std::fs::create_dir_all(current.join("whisper-base")).unwrap();
    std::fs::create_dir_all(next.join("whisper-base")).unwrap();
    std::fs::write(current.join("whisper-base/ggml-base.bin"), b"source").unwrap();
    std::fs::write(next.join("whisper-base/ggml-base.bin"), b"target").unwrap();
    let store = ModelStore::new(ModelStoreConfig::new(current.clone()).unwrap()).unwrap();

    assert!(store.relocate_root(next.clone()).is_err());
    assert_eq!(store.models_root_dir(), current);
    assert!(!next.join(MODEL_RELOCATION_JOURNAL).exists());
    let _ = std::fs::remove_dir_all(base);
}
