//! Independent experimental engines. They never reuse/release the legacy ASR
//! caches, and all model I/O and inference runs off the audio/UI threads.
use futures_util::future::BoxFuture;
use openless_core::experimental_asr::{
    ExperimentalAsrModel as Model, ExperimentalAsrRuntime, ExperimentalAsrService,
};
use openless_core::{
    AudioConsumer, BackendError, BackendErrorCode, DictationContext, SessionId, TextStreamSink,
    TranscriptOutput, TranscriptionEngine, TranscriptionSession,
};
#[path = "experimental/chunked_capture.rs"]
mod chunked_capture;
#[path = "experimental/compute_policy.rs"]
mod compute_policy;

use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "experimental/textstream.rs"]
mod textstream;

#[cfg(all(debug_assertions, target_os = "macos", target_arch = "aarch64"))]
#[path = "experimental/acceptance.rs"]
pub(crate) mod acceptance;

fn failure(e: impl std::fmt::Display) -> BackendError {
    BackendError::new(BackendErrorCode::Provider, e.to_string())
}
struct Loaded {
    directory: PathBuf,
    cpu_threads: i32,
    engine: Engine,
}
enum Engine {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Unavailable,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    Sense(sherpa_onnx::OfflineRecognizer),
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    Gemma(gemma::Handle),
}
pub struct ExperimentalNativeRuntime {
    work: Arc<Mutex<()>>,
    loaded: [Arc<Mutex<Option<Loaded>>>; Model::ALL.len()],
    generation: [Arc<AtomicU64>; Model::ALL.len()],
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    textstream: textstream::Runtime,
}
fn sensevoice_threads() -> i32 {
    std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4)) as i32
}

fn index(model: Model) -> usize {
    match model {
        Model::SenseVoice => 0,
        Model::EmbeddingGemma => 1,
        Model::TextStream => 2,
    }
}
impl ExperimentalNativeRuntime {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            work: Arc::new(Mutex::new(())),
            loaded: std::array::from_fn(|_| Arc::new(Mutex::new(None))),
            generation: std::array::from_fn(|_| Arc::new(AtomicU64::new(0))),
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            textstream: textstream::Runtime::default(),
        })
    }
    pub fn unavailable(model: Model) -> Option<String> {
        match model {
            Model::TextStream if cfg!(all(target_os = "macos", target_arch = "aarch64")) => None,
            Model::TextStream => Some("appleSiliconMac14Required".into()),
            Model::SenseVoice if cfg!(target_os = "macos") => None,
            Model::SenseVoice => Some("desktopRuntimeRequired".into()),
            Model::EmbeddingGemma => {
                #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                {
                    // The shipped model, not merely the App bundle, requires macOS 15.
                    static MAJOR: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
                    let major = MAJOR.get_or_init(|| {
                        std::process::Command::new("/usr/bin/sw_vers")
                            .arg("-productVersion")
                            .output()
                            .ok()
                            .filter(|o| o.status.success())
                            .and_then(|o| String::from_utf8(o.stdout).ok())
                            .and_then(|s| s.trim().split('.').next()?.parse().ok())
                            .unwrap_or(0)
                    });
                    if *major >= 15 {
                        return None;
                    }
                }
                Some("appleSiliconMac15Required".into())
            }
        }
    }
    fn transcribe(
        &self,
        model: Model,
        directory: PathBuf,
        pcm: Vec<u8>,
        cancelled: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<String, BackendError>> {
        let loaded = Arc::clone(&self.loaded[index(model)]);
        let generation = Arc::clone(&self.generation[index(model)]);
        let expected = generation.load(Ordering::Acquire);
        let work = Arc::clone(&self.work);
        Box::pin(async move {
            let timeout_cancelled = Arc::clone(&cancelled);
            // SenseVoice prefetch runs during capture. Its complete remaining
            // ASR budget is enforced once by chunked_capture::Capture::finish,
            // rather than multiplying or shortening it at chunk boundaries.
            let timeout = if model == Model::SenseVoice {
                std::time::Duration::from_secs(180)
            } else {
                openless_core::provider_rules::experimental_transcribe_timeout(
                    pcm.len() as u64 / 32,
                )
            };
            let task = tokio::task::spawn_blocking(move || {
                let paced = compute_policy::needs_pacing(model == Model::SenseVoice, pcm.len() / 2);
                let _background = paced.then(compute_policy::BackgroundScope::enter);
                // A preceding recording may still be draining a native chunk.
                // Serialize off the UI/audio threads instead of dropping the
                // next recording with a transient Busy error.
                let _work = work.lock().map_err(failure)?;
                let budget = paced.then(compute_policy::Budget::capture);
                let pacer = budget.map(compute_policy::Pacer::new);
                let mut guard = loaded.lock().map_err(failure)?;
                let ready = guard
                    .as_mut()
                    .filter(|m| m.directory == directory)
                    .ok_or_else(|| failure("Experimental model was unloaded; enable it again"))?;
                let check = || {
                    if cancelled.load(Ordering::Acquire)
                        || generation.load(Ordering::Acquire) != expected
                    {
                        Err(BackendError::new(
                            BackendErrorCode::Cancelled,
                            "Experimental transcription cancelled",
                        ))
                    } else {
                        Ok(())
                    }
                };
                check()?;
                if pcm.len() % 2 != 0 {
                    return Err(failure("Invalid PCM length"));
                }
                let samples = pcm
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                    .collect::<Vec<_>>();
                let text = match &mut ready.engine {
                    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                    Engine::Unavailable => return Err(failure("Unsupported experimental runtime")),
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    Engine::Sense(recognizer) => {
                        let mut parts = Vec::new();
                        // Bound offline attention memory; the experiment does not claim native streaming.
                        for chunk in samples.chunks(16_000 * 20) {
                            check()?;
                            let stream = recognizer.create_stream();
                            stream.accept_waveform(16_000, chunk);
                            let decode_started = std::time::Instant::now();
                            crate::product_metrics::record(
                                crate::product_metrics::Stage::LocalAsrDecodeStarted,
                                None,
                                None,
                                None,
                            );
                            recognizer.decode(&stream);
                            crate::product_metrics::record(
                                crate::product_metrics::Stage::LocalAsrDecoded,
                                None,
                                None,
                                None,
                            );
                            log::info!("[experimental-asr] model=sensevoice stage=decode audio_ms={} elapsed_ms={}", chunk.len() / 16, decode_started.elapsed().as_millis());
                            let text = stream
                                .get_result()
                                .ok_or_else(|| failure("SenseVoice returned no result"))?
                                .text;
                            parts.push(text);
                            if let Some(pacer) = &pacer {
                                crate::product_metrics::record(
                                    crate::product_metrics::Stage::LocalAsrPacingStarted,
                                    None,
                                    None,
                                    None,
                                );
                                if !pacer.checkpoint(|| check().is_err()) {
                                    check()?;
                                }
                                crate::product_metrics::record(
                                    crate::product_metrics::Stage::LocalAsrPacingFinished,
                                    None,
                                    None,
                                    None,
                                );
                            }
                        }
                        openless_core::asr::whisper::join_transcript_chunks(&parts)
                    }
                    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                    Engine::Gemma(handle) => {
                        let result = handle.transcribe(
                            &samples,
                            budget.expect("Gemma uses a compute budget"),
                            &|| check().is_err(),
                        );
                        check()?;
                        result?
                    }
                };
                check()?;
                Ok(text)
            });
            // The worker owns the lock/model even after timeout. Release waits
            // for native work before deleting its mapped files.
            tokio::time::timeout(timeout, task)
                .await
                .map_err(|_| {
                    timeout_cancelled.store(true, Ordering::Release);
                    failure("Experimental native task timed out")
                })?
                .map_err(failure)?
        })
    }
}
impl ExperimentalAsrRuntime for ExperimentalNativeRuntime {
    fn unavailable_reason(&self, model: Model) -> Option<String> {
        Self::unavailable(model)
    }
    fn install(
        &self,
        model: Model,
        directory: PathBuf,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if model == Model::TextStream {
            return Box::pin(textstream::install(directory));
        }
        let _ = (model, directory);
        Box::pin(async { Ok(()) })
    }
    fn installed(&self, model: Model, directory: &std::path::Path) -> bool {
        if model == Model::TextStream {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            return textstream::installed(directory);
            #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
            return false;
        }
        let _ = directory;
        true
    }
    fn check_initialization(
        &self,
        model: Model,
        directory: PathBuf,
    ) -> BoxFuture<'static, Result<bool, BackendError>> {
        if model == Model::SenseVoice {
            let prepare = self.prepare(model, directory);
            return Box::pin(async move { prepare.await.map(|()| true) });
        }
        // TextStream's existing worker is recording-bound. File/runtime checks
        // must not masquerade as a completed recognition or GPU-load test.
        Box::pin(async { Ok(false) })
    }
    fn prepare(
        &self,
        model: Model,
        directory: PathBuf,
    ) -> BoxFuture<'static, Result<(), BackendError>> {
        let loaded = Arc::clone(&self.loaded[index(model)]);
        let generation = Arc::clone(&self.generation[index(model)]);
        let expected = generation.load(Ordering::Acquire);
        let work = Arc::clone(&self.work);
        Box::pin(async move {
            if let Some(reason) = Self::unavailable(model) {
                return Err(failure(reason));
            }
            tokio::task::spawn_blocking(move || {
                let _background =
                    (model != Model::SenseVoice).then(compute_policy::BackgroundScope::enter);
                // A preceding recording may still be draining a native chunk.
                // Serialize off the UI/audio threads instead of dropping the
                // next recording with a transient Busy error.
                let _work = work.lock().map_err(failure)?;
                let budget = (model != Model::SenseVoice).then(compute_policy::Budget::capture);
                let cpu_threads = if model == Model::SenseVoice {
                    sensevoice_threads()
                } else {
                    budget.expect("non-SenseVoice compute budget").threads
                };
                let mut slot = loaded.lock().map_err(failure)?;
                if generation.load(Ordering::Acquire) != expected {
                    return Err(failure("Experimental model was disabled while loading"));
                }
                if slot.as_ref().is_some_and(|v| {
                    v.directory == directory
                        && (model != Model::SenseVoice || v.cpu_threads == cpu_threads)
                }) {
                    return Ok(());
                }
                openless_core::experimental_asr::verify_package(model, &directory)?;
                // A changed thread budget must not construct a second native model
                // while the previous model/allocator is still resident.
                *slot = None;
                let loading = std::time::Instant::now();
                let engine = match model {
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    Model::SenseVoice => {
                        let mut config = sherpa_onnx::OfflineRecognizerConfig::default();
                        // Fixed interactive pool: independent of fluctuating idle telemetry.
                        config.model_config.num_threads = cpu_threads;
                        config.model_config.provider = Some("cpu".into());
                        config.model_config.tokens =
                            Some(directory.join("tokens.txt").to_string_lossy().into());
                        config.model_config.sense_voice =
                            sherpa_onnx::OfflineSenseVoiceModelConfig {
                                model: Some(
                                    directory.join("model.int8.onnx").to_string_lossy().into(),
                                ),
                                language: Some("auto".into()),
                                use_itn: true,
                            };
                        Engine::Sense(
                            sherpa_onnx::OfflineRecognizer::create(&config)
                                .ok_or_else(|| failure("Unable to load SenseVoice"))?,
                        )
                    }
                    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                    Model::EmbeddingGemma => Engine::Gemma(gemma::Handle::load(
                        &directory,
                        budget.expect("Gemma uses a compute budget"),
                        &|| generation.load(Ordering::Acquire) != expected,
                    )?),
                    #[allow(unreachable_patterns)]
                    _ => return Err(failure("Unsupported experimental runtime")),
                };
                if generation.load(Ordering::Acquire) != expected {
                    return Err(failure("Experimental model was disabled while loading"));
                }
                log::info!(
                    "[experimental-asr] model={model:?} stage=load elapsed_ms={}",
                    loading.elapsed().as_millis()
                );
                *slot = Some(Loaded {
                    directory,
                    cpu_threads,
                    engine,
                });
                Ok(())
            })
            .await
            .map_err(failure)?
        })
    }
    fn release(&self, model: Model) -> BoxFuture<'static, Result<(), BackendError>> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if model == Model::TextStream {
            return self.textstream.stop();
        }
        self.generation[index(model)].fetch_add(1, Ordering::AcqRel);
        let loaded = Arc::clone(&self.loaded[index(model)]);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                loaded.lock().map_err(failure)?.take();
                Ok(())
            })
            .await
            .map_err(failure)?
        })
    }
}

pub struct ExperimentalTranscriptionEngine {
    pub models: Arc<ExperimentalAsrService>,
    pub runtime: Arc<ExperimentalNativeRuntime>,
}
impl TranscriptionEngine for ExperimentalTranscriptionEngine {
    fn start(
        &self,
        _id: SessionId,
        context: Arc<DictationContext>,
        _partials: Arc<dyn TextStreamSink>,
    ) -> BoxFuture<'static, Result<Arc<dyn TranscriptionSession>, BackendError>> {
        let models = Arc::clone(&self.models);
        let runtime = Arc::clone(&self.runtime);
        Box::pin(async move {
            let model = Model::from_provider(context.asr.provider_type.as_str())
                .ok_or_else(|| failure("Unknown experimental provider"))?;
            let (directory, generation) = models.lease(model)?;
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if model == Model::TextStream {
                return runtime
                    .textstream
                    .start(directory, models, generation, _partials)
                    .await;
            }
            runtime.prepare(model, directory.clone()).await?;
            models.check_lease(model, generation)?;
            let cancelled = Arc::new(AtomicBool::new(false));
            let chunked = if model == Model::SenseVoice {
                let decode_runtime = runtime.clone();
                let decode_models = models.clone();
                let decode_directory = directory.clone();
                let decode_cancelled = cancelled.clone();
                Some(chunked_capture::Capture::new(
                    Arc::new(move |pcm| {
                        let runtime = decode_runtime.clone();
                        let models = decode_models.clone();
                        let directory = decode_directory.clone();
                        let cancelled = decode_cancelled.clone();
                        Box::pin(async move {
                            models.check_lease(model, generation)?;
                            let text = runtime.transcribe(model, directory, pcm, cancelled).await?;
                            models.check_lease(model, generation)?;
                            Ok(text)
                        })
                    }),
                    cancelled.clone(),
                ))
            } else {
                None
            };
            Ok(Arc::new(ExperimentalSession {
                chunked,
                model,
                generation,
                directory,
                models,
                runtime,
                pcm: Mutex::new(Vec::new()),
                cancelled,
                overflowed: AtomicBool::new(false),
                finished: AtomicBool::new(false),
            }) as Arc<dyn TranscriptionSession>)
        })
    }
}
struct ExperimentalSession {
    chunked: Option<chunked_capture::Capture>,
    model: Model,
    generation: u64,
    directory: PathBuf,
    models: Arc<ExperimentalAsrService>,
    runtime: Arc<ExperimentalNativeRuntime>,
    pcm: Mutex<Vec<u8>>,
    cancelled: Arc<AtomicBool>,
    overflowed: AtomicBool,
    finished: AtomicBool,
}
impl AudioConsumer for ExperimentalSession {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        if self.cancelled.load(Ordering::Acquire) || self.finished.load(Ordering::Acquire) {
            return;
        }
        if let Some(capture) = &self.chunked {
            capture.push(pcm);
            return;
        }
        let mut buffer = self.pcm.lock().unwrap();
        if buffer.len().saturating_add(pcm.len()) > 32_000 * 600 {
            self.overflowed.store(true, Ordering::Release);
            return;
        }
        buffer.extend_from_slice(pcm);
    }
}
impl TranscriptionSession for ExperimentalSession {
    fn asr_call_label(&self) -> Option<openless_core::AsrCallLabel> {
        Some(openless_core::AsrCallLabel::new(
            self.model.provider_type(),
            Some(self.model.model_id().into()),
        ))
    }
    fn finish(&self) -> BoxFuture<'static, Result<TranscriptOutput, BackendError>> {
        let invalid =
            self.finished.swap(true, Ordering::AcqRel) || self.overflowed.load(Ordering::Acquire);
        let chunked = self.chunked.as_ref().map(|capture| capture.finish());
        let pcm = std::mem::take(&mut *self.pcm.lock().unwrap());
        let cancelled = Arc::clone(&self.cancelled);
        let models = Arc::clone(&self.models);
        let runtime = Arc::clone(&self.runtime);
        let model = self.model;
        let generation = self.generation;
        let directory = self.directory.clone();
        Box::pin(async move {
            if invalid {
                return Err(failure(
                    "Recording already finalized or exceeds the experimental ten-minute limit",
                ));
            }
            if cancelled.load(Ordering::Acquire) {
                return Err(failure("Transcription cancelled"));
            }
            models.check_lease(model, generation)?;
            if let Some(finish) = chunked {
                let output = finish.await?;
                models.check_lease(model, generation)?;
                if cancelled.load(Ordering::Acquire) {
                    return Err(BackendError::new(
                        BackendErrorCode::Cancelled,
                        "Transcription cancelled",
                    ));
                }
                return Ok(output);
            }
            let duration_ms = pcm.len() as u64 / 32;
            if pcm.is_empty() {
                return Ok(TranscriptOutput {
                    text: String::new(),
                    duration_ms,
                });
            }
            let text = runtime
                .transcribe(model, directory, pcm, Arc::clone(&cancelled))
                .await?;
            if cancelled.load(Ordering::Acquire) {
                return Err(BackendError::new(
                    BackendErrorCode::Cancelled,
                    "Transcription cancelled",
                ));
            }
            models.check_lease(model, generation)?; // Disable/re-enable cannot leak stale text.
            Ok(TranscriptOutput { text, duration_ms })
        })
    }
    fn cancel(&self) -> BoxFuture<'static, Result<(), BackendError>> {
        self.cancelled.store(true, Ordering::Release);
        if let Some(capture) = &self.chunked {
            capture.cancel();
        }
        self.pcm.lock().unwrap().clear();
        Box::pin(async { Ok(()) })
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
mod tests {
    use super::*;
    /// Only reads explicitly supplied, synthetic benchmark fixtures, never app history.
    #[tokio::test]
    #[ignore = "requires explicit fixture/model/output directories; no user data or downloads"]
    async fn controlled_mixed_benchmark() {
        let directory = PathBuf::from(
            std::env::var_os("OPENLESS_SENSEVOICE_MODEL_DIR").expect("model directory"),
        );
        let fixtures =
            PathBuf::from(std::env::var_os("OPENLESS_MIXED_FIXTURES").expect("fixture directory"));
        let output = PathBuf::from(std::env::var_os("OPENLESS_MIXED_OUTPUT").expect("output file"));
        let runtime = ExperimentalNativeRuntime::new();
        runtime
            .prepare(Model::SenseVoice, directory.clone())
            .await
            .unwrap();
        let words = [
            "GitHub",
            "Typeless",
            "Tauri",
            "Codex",
            "Claude Code",
            "DeepSeek",
            "WebSocket",
            "useEffect",
            "worktree",
            "macOS",
        ]
        .map(str::to_owned);
        let cpu_threads = runtime.loaded[index(Model::SenseVoice)]
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .cpu_threads;
        let mut rows = Vec::new();
        for id in ["S04", "S08", "M01", "M02", "M03", "M04", "M05"] {
            let path = fixtures.join(format!("{id}.wav"));
            if !path.exists() {
                rows.push(serde_json::json!({"id": id, "status": "missing_fixture"}));
                continue;
            }
            let wav = std::fs::read(path).unwrap();
            let samples = super::super::test_run::decode_wav_16k_mono(&wav).unwrap();
            let pcm: Vec<u8> = samples
                .iter()
                .flat_map(|s| ((s * 32768.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes())
                .collect();
            let mut times = Vec::new();
            let mut text = String::new();
            let mut warm_prepare_ms = Vec::new();
            for _ in 0..4 {
                let start = std::time::Instant::now();
                runtime
                    .prepare(Model::SenseVoice, directory.clone())
                    .await
                    .unwrap();
                warm_prepare_ms.push(start.elapsed().as_secs_f64() * 1000.0);
                let start = std::time::Instant::now();
                text = runtime
                    .transcribe(
                        Model::SenseVoice,
                        directory.clone(),
                        pcm.clone(),
                        Arc::new(AtomicBool::new(false)),
                    )
                    .await
                    .unwrap();
                times.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            let (system, user) = openless_core::compose_polish_prompts(
                &text,
                openless_core::PolishMode::Structured,
                &words,
                include_str!("../../../../crates/openless-core/src/prompts/voice_default.md"),
                &[],
                openless_core::shared_types::ChineseScriptPreference::Auto,
                openless_core::shared_types::OutputLanguagePreference::Auto,
                None,
                None,
                false,
            );
            let recalled: Vec<_> = words
                .iter()
                .filter(|word| system.lines().any(|line| line == format!("- {word}")))
                .cloned()
                .collect();
            rows.push(serde_json::json!({"id": id, "cpu_threads": cpu_threads, "recalled_hotwords": recalled, "status": "measured", "audio_ms": samples.len() / 16, "asr_text": text, "transcribe_ms": times, "warm_prepare_ms": warm_prepare_ms, "system": system, "user": user}));
        }
        std::fs::write(output, serde_json::to_vec_pretty(&rows).unwrap()).unwrap();
        runtime.release(Model::SenseVoice).await.unwrap();
    }
    async fn smoke(model: Model, variable: &str) {
        let directory = PathBuf::from(
            std::env::var_os(variable)
                .expect("set the model-directory environment variable for this ignored smoke test"),
        );
        let runtime = ExperimentalNativeRuntime::new();
        let started = std::time::Instant::now();
        runtime.prepare(model, directory.clone()).await.unwrap();
        let load = started.elapsed();
        let warm_started = std::time::Instant::now();
        runtime.prepare(model, directory.clone()).await.unwrap();
        let warm_prepare = warm_started.elapsed();
        let wav = std::fs::read(
            std::env::var_os("OPENLESS_ASR_ENGLISH_TEST_WAV")
                .expect("provide the English 16kHz PCM smoke-test WAV"),
        )
        .unwrap();
        let samples = super::super::test_run::decode_wav_16k_mono(&wav).unwrap();
        let pcm = samples
            .iter()
            .flat_map(|s| ((s * 32768.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes())
            .collect();
        let inference = std::time::Instant::now();
        let text = runtime
            .transcribe(model, directory, pcm, Arc::new(AtomicBool::new(false)))
            .await
            .unwrap();
        println!(
            "{model:?}: load={load:?} warm_prepare={warm_prepare:?} inference={:?} audio={:.3}s text={text}",
            inference.elapsed(),
            samples.len() as f64 / 16000.0
        );
        let normalized = text.to_lowercase();
        assert!(
            normalized.contains("hello")
                && normalized.contains("test")
                && normalized.contains("system"),
            "unexpected fixture transcription: {text}"
        );
        runtime.release(model).await.unwrap();
    }
    #[tokio::test]
    #[ignore = "requires pinned SenseVoice package; no download in the test"]
    async fn sensevoice_recognizes_public_fixture() {
        smoke(Model::SenseVoice, "OPENLESS_SENSEVOICE_MODEL_DIR").await;
    }
    #[tokio::test]
    #[ignore = "requires the pinned SenseVoice package and a 16 kHz Mandarin fixture"]
    async fn sensevoice_recognizes_mandarin() {
        let directory = PathBuf::from(
            std::env::var_os("OPENLESS_SENSEVOICE_MODEL_DIR").expect("model directory"),
        );
        let wav = std::fs::read(
            std::env::var_os("OPENLESS_SENSEVOICE_CHINESE_WAV").expect("Mandarin WAV path"),
        )
        .unwrap();
        let samples = super::super::test_run::decode_wav_16k_mono(&wav).unwrap();
        let pcm = samples
            .iter()
            .flat_map(|s| ((s * 32768.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes())
            .collect();
        let runtime = ExperimentalNativeRuntime::new();
        runtime
            .prepare(Model::SenseVoice, directory.clone())
            .await
            .unwrap();
        let text = runtime
            .transcribe(
                Model::SenseVoice,
                directory,
                pcm,
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .unwrap();
        println!("SenseVoice Mandarin: {text}");
        assert!(
            text.chars()
                .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c))
                .count()
                >= 4
        );
        runtime.release(Model::SenseVoice).await.unwrap();
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[tokio::test]
    #[ignore = "requires pinned English Core ML package and macOS 15+"]
    async fn gemma_recognizes_public_fixture() {
        smoke(Model::EmbeddingGemma, "OPENLESS_GEMMA_MODEL_DIR").await;
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "experimental/gemma.rs"]
mod gemma;
