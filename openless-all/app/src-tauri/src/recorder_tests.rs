use super::*;
use std::sync::{Arc, Mutex as StdMutex};

#[derive(Default)]
struct RecordingConsumer {
    chunks: StdMutex<Vec<Vec<u8>>>,
    segment_flushes: StdMutex<usize>,
}

impl AudioConsumer for RecordingConsumer {
    fn consume_pcm_chunk(&self, pcm: &[u8]) {
        self.chunks.lock().unwrap().push(pcm.to_vec());
    }

    fn finish_segment(&self) {
        *self.segment_flushes.lock().unwrap() += 1;
    }
}

#[test]
fn audio_processing_budget_is_duration_based_and_released_on_disconnect() {
    for samples in [48, 480, 4800] {
        let (tx, rx) = sync_channel(AUDIO_PROCESSING_QUEUE_CAPACITY);
        let sender = AudioProcessingSender {
            sender: tx,
            backlog: Arc::new(AudioProcessingBacklog::default()),
        };
        let frame = || {
            AudioProcessingMessage::Frame(RawAudioFrame {
                samples: vec![0.25; samples],
                channels: 1,
                input_sample_rate: 48_000,
            })
        };
        let frames = 3 * 48_000 / samples;
        for _ in 0..frames {
            assert!(sender.try_send(frame()).is_ok());
        }
        assert!(matches!(
            sender.try_send(frame()),
            Err(TrySendError::Full(_))
        ));
        assert_eq!(sender.backlog.micros.load(Ordering::Acquire), 3_000_000);
        assert_eq!(sender.backlog.bytes.load(Ordering::Acquire), 3 * 48_000 * 4);
        drop(rx);
        assert_eq!(sender.backlog.micros.load(Ordering::Acquire), 0);
        assert_eq!(sender.backlog.bytes.load(Ordering::Acquire), 0);
        assert!(matches!(
            sender.try_send(frame()),
            Err(TrySendError::Disconnected(_))
        ));
        assert_eq!(sender.backlog.micros.load(Ordering::Acquire), 0);
        assert_eq!(sender.backlog.bytes.load(Ordering::Acquire), 0);
    }
}

#[test]
fn audio_processing_budget_also_bounds_large_multichannel_frames() {
    let (tx, _rx) = sync_channel(AUDIO_PROCESSING_QUEUE_CAPACITY);
    let sender = AudioProcessingSender {
        sender: tx,
        backlog: Arc::new(AudioProcessingBacklog::default()),
    };
    let frame = AudioProcessingMessage::Frame(RawAudioFrame {
        samples: vec![0.0; 48_000 * 64],
        channels: 64,
        input_sample_rate: 48_000,
    });
    assert!(matches!(sender.try_send(frame), Err(TrySendError::Full(_))));
    assert_eq!(sender.backlog.micros.load(Ordering::Acquire), 0);
    assert_eq!(sender.backlog.bytes.load(Ordering::Acquire), 0);
}

#[test]
fn audio_processing_backlog_sheds_enhancement_without_losing_pcm() {
    let consumer = Arc::new(RecordingConsumer::default());
    let (entered_tx, entered_rx) = channel();
    let (resume_tx, resume_rx) = channel();
    let resume_rx = Mutex::new(resume_rx);
    let block_next_level = Arc::new(AtomicBool::new(false));
    let block_for_level = Arc::clone(&block_next_level);
    let level_handler = Arc::new(move |_| {
        if block_for_level.swap(false, Ordering::AcqRel) {
            entered_tx.send(()).unwrap();
            resume_rx
                .lock()
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        }
    });
    let (worker, sender) = AudioProcessingWorker::start(
        openless_core::AudioProcessingConfig {
            enhancement_enabled: true,
            ..Default::default()
        },
        Arc::clone(&consumer) as Arc<dyn AudioConsumer>,
        level_handler,
        None,
        Arc::new(StreamState::new()),
    )
    .unwrap();
    for _ in 0..2 {
        block_next_level.store(true, Ordering::Release);
        sender
            .send(AudioProcessingMessage::Frame(RawAudioFrame {
                samples: vec![0.25; 997],
                channels: 1,
                input_sample_rate: TARGET_SAMPLE_RATE,
            }))
            .unwrap();
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        // One second of short callbacks exceeds the old 64-message limit.
        for _ in 0..100 {
            assert!(sender
                .try_send(AudioProcessingMessage::Frame(RawAudioFrame {
                    samples: vec![0.5; 160],
                    channels: 1,
                    input_sample_rate: TARGET_SAMPLE_RATE,
                }))
                .is_ok());
        }
        resume_tx.send(()).unwrap();
        let (done_tx, done_rx) = channel();
        sender.send(AudioProcessingMessage::Flush(done_tx)).unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }
    worker.finish();
    let delivered: Vec<u8> = consumer
        .chunks
        .lock()
        .unwrap()
        .iter()
        .flatten()
        .copied()
        .collect();
    let segment_samples = 997 + 160 * 100;
    assert_eq!(delivered.len(), segment_samples * 2 * 2);
    let decoded = decode_i16_le(&delivered);
    assert_eq!(&decoded[..segment_samples], &decoded[segment_samples..]);
    assert!(decoded[..997].iter().any(|sample| *sample != 8191));
    assert!(decoded[997..segment_samples]
        .iter()
        .all(|sample| *sample == 16383));
    assert_eq!(sender.backlog.micros.load(Ordering::Acquire), 0);
    assert_eq!(sender.backlog.bytes.load(Ordering::Acquire), 0);
}

#[test]
fn audio_processing_worker_drains_accepted_frames_before_join() {
    let consumer = Arc::new(RecordingConsumer::default());
    let state = Arc::new(StreamState::new());
    let (worker, sender) = AudioProcessingWorker::start(
        openless_core::AudioProcessingConfig {
            enhancement_enabled: true,
            ..Default::default()
        },
        Arc::clone(&consumer) as Arc<dyn AudioConsumer>,
        Arc::new(|_| {}),
        None,
        state,
    )
    .unwrap();
    sender
        .send(AudioProcessingMessage::Frame(RawAudioFrame {
            samples: vec![0.25, -0.25],
            channels: 1,
            input_sample_rate: TARGET_SAMPLE_RATE,
        }))
        .unwrap();
    drop(sender);
    worker.finish();

    let chunks = consumer.chunks.lock().unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(decode_i16_le(&chunks[0]).len(), 2);
}

#[test]
fn audio_processing_flush_delivers_tail_to_asr_and_archive_before_reset() {
    let consumer = Arc::new(RecordingConsumer::default());
    let path = std::env::temp_dir().join(format!(
        "openless-dsp-tail-{}-{}.wav",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let archive = Arc::new(WavArchiveWriter::create(&path).unwrap());
    let (worker, sender) = AudioProcessingWorker::start(
        openless_core::AudioProcessingConfig {
            enhancement_enabled: true,
            ..Default::default()
        },
        Arc::clone(&consumer) as Arc<dyn AudioConsumer>,
        Arc::new(|_| {}),
        Some(archive.clone()),
        Arc::new(StreamState::new()),
    )
    .unwrap();
    sender
        .send(AudioProcessingMessage::Frame(RawAudioFrame {
            samples: vec![0.15; 317],
            channels: 1,
            input_sample_rate: TARGET_SAMPLE_RATE,
        }))
        .unwrap();
    let (done_tx, done_rx) = channel();
    sender.send(AudioProcessingMessage::Flush(done_tx)).unwrap();
    done_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        consumer
            .chunks
            .lock()
            .unwrap()
            .iter()
            .map(Vec::len)
            .sum::<usize>(),
        317 * 2
    );
    sender
        .send(AudioProcessingMessage::Frame(RawAudioFrame {
            samples: vec![-0.15; 211],
            channels: 1,
            input_sample_rate: TARGET_SAMPLE_RATE,
        }))
        .unwrap();
    worker.finish();
    archive.finish();
    let delivered: Vec<u8> = consumer
        .chunks
        .lock()
        .unwrap()
        .iter()
        .flatten()
        .copied()
        .collect();
    assert_eq!(delivered.len(), (317 + 211) * 2);
    let wav = std::fs::read(&path).unwrap();
    assert_eq!(&wav[44..], delivered);
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn audio_processing_shutdown_drains_frames_with_a_retained_native_sender() {
    let consumer = Arc::new(RecordingConsumer::default());
    let (worker, sender) = AudioProcessingWorker::start(
        openless_core::AudioProcessingConfig {
            enhancement_enabled: false,
            ..Default::default()
        },
        Arc::clone(&consumer) as Arc<dyn AudioConsumer>,
        Arc::new(|_| {}),
        None,
        Arc::new(StreamState::new()),
    )
    .unwrap();
    for _ in 0..8 {
        sender
            .send(AudioProcessingMessage::Frame(RawAudioFrame {
                samples: vec![0.25, -0.25],
                channels: 1,
                input_sample_rate: TARGET_SAMPLE_RATE,
            }))
            .unwrap();
    }
    // Model CPAL's retained callback: it must not prevent stop from returning.
    let retained_native_sender = sender.clone();
    drop(sender);
    let (done_tx, done_rx) = channel();
    let stopped = thread::spawn(move || {
        worker.finish();
        let _ = done_tx.send(());
    });
    let result = done_rx.recv_timeout(std::time::Duration::from_secs(2));
    // Drop even on failure so an EOF-based implementation cannot hang the suite.
    drop(retained_native_sender);
    assert!(
        result.is_ok(),
        "stopping must not depend on callback destruction"
    );
    stopped.join().unwrap();
    assert_eq!(consumer.chunks.lock().unwrap().len(), 8);
}

fn decode_i16_le(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
        .collect()
}

#[test]
fn warm_promotion_replays_staged_prefix_to_finish_consumer() {
    let sink = WarmCaptureSink::new(STAGED_CAPTURE_MAX_BYTES);
    let formal = Arc::new(RecordingConsumer::default());
    let finish = Arc::new(RecordingConsumer::default());
    sink.arm_with_limit(7, false, VOICE_STAGED_CAPTURE_MAX_BYTES)
        .unwrap();
    sink.set_activation_consumer_during_capture(Some(
        Arc::clone(&finish) as Arc<dyn AudioConsumer>
    ));
    let speech = [0x00, 0x40].repeat(16_000);
    sink.consume_pcm_chunk(&speech);

    sink.promote(
        7,
        Arc::clone(&formal) as Arc<dyn AudioConsumer>,
        Arc::new(|_| {}),
        None,
    )
    .unwrap();

    assert_eq!(formal.chunks.lock().unwrap().as_slice(), &[speech.to_vec()]);
    assert_eq!(finish.chunks.lock().unwrap().as_slice(), &[speech.to_vec()]);
}

#[test]
fn warm_promotion_replays_bounded_preroll_to_formal_consumer() {
    let sink = WarmCaptureSink::new(STAGED_CAPTURE_MAX_BYTES);
    let formal = Arc::new(RecordingConsumer::default());
    let prefix = vec![1, 2, 3, 4];
    let speech = vec![0x00, 0x40, 0x00, 0x40];
    sink.consume_pcm_chunk(&prefix);
    sink.arm_with_limit(8, true, STAGED_CAPTURE_MAX_BYTES)
        .unwrap();
    sink.consume_pcm_chunk(&speech);

    sink.promote(
        8,
        Arc::clone(&formal) as Arc<dyn AudioConsumer>,
        Arc::new(|_| {}),
        None,
    )
    .unwrap();

    assert_eq!(
        formal.chunks.lock().unwrap().as_slice(),
        &[vec![1, 2, 3, 4, 0x00, 0x40, 0x00, 0x40]]
    );
}
#[test]
fn low_memory_disables_only_optional_warm_capture() {
    for low_latency in [false, true] {
        for low_memory in [false, true] {
            assert!(warm_capture_enabled(low_latency, low_memory, true));
        }
    }
    assert!(warm_capture_enabled(true, false, false));
    assert!(!warm_capture_enabled(true, true, false));
    assert!(!warm_capture_enabled(false, false, false));
    assert!(!warm_capture_enabled(false, true, false));
}

#[test]
fn activation_vad_skips_silence_and_preserves_speech_onset() {
    let sink = WarmCaptureSink::new(STAGED_CAPTURE_MAX_BYTES);
    let activation = Arc::new(RecordingConsumer::default());
    sink.set_activation_consumer(Some(Arc::clone(&activation) as Arc<dyn AudioConsumer>));
    let silence = vec![0; 320];
    sink.consume_pcm_chunk(&silence);
    assert!(activation.chunks.lock().unwrap().is_empty());

    let speech = vec![0x00, 0x40, 0x00, 0x40];
    sink.consume_pcm_chunk(&speech);
    let chunks = activation.chunks.lock().unwrap();
    assert_eq!(chunks.len(), 1);
    assert!(chunks[0].ends_with(&speech));
}

#[test]
fn activation_vad_preserves_large_blocks_and_does_not_replay_forwarded_audio() {
    let mut vad = ActivationVad::default();
    let silence = vec![0; ACTIVATION_VAD_PRE_ROLL_BYTES + 320];
    assert!(vad.gate(&silence).pcm.is_none());
    let speech = [0x00, 0x40].repeat(16_000);
    let first = vad.gate(&speech).pcm.unwrap();
    assert_eq!(first.len(), ACTIVATION_VAD_PRE_ROLL_BYTES + speech.len());
    assert_eq!(
        &first[..ACTIVATION_VAD_PRE_ROLL_BYTES],
        &silence[..ACTIVATION_VAD_PRE_ROLL_BYTES]
    );
    assert_eq!(&first[ACTIVATION_VAD_PRE_ROLL_BYTES..], &speech);
    assert_eq!(vad.gate(&speech[..320]).pcm.unwrap(), speech[..320]);
    for _ in 0..ACTIVATION_VAD_HANGOVER_CHUNKS {
        assert_eq!(vad.gate(&[0; 320]).pcm.unwrap(), [0; 320]);
    }
    assert!(vad.gate(&[0; 320]).end_of_speech);
    let next = vad.gate(&speech[..320]).pcm.unwrap();
    assert_eq!(next.len(), 640);
    assert_eq!(&next[320..], &speech[..320]);
}

#[test]
fn activation_vad_hangover_is_bounded() {
    let mut vad = ActivationVad::default();
    let speech = vec![0x00, 0x40, 0x00, 0x40];
    assert!(vad.gate(&speech).pcm.is_some());
    for _ in 0..ACTIVATION_VAD_HANGOVER_CHUNKS {
        let output = vad.gate(&[0, 0, 0, 0]);
        assert!(output.pcm.is_some());
        assert!(!output.end_of_speech);
    }
    let output = vad.gate(&[0, 0, 0, 0]);
    assert!(output.pcm.is_none());
    assert!(output.end_of_speech);
    let output = vad.gate(&[0, 0, 0, 0]);
    assert!(output.pcm.is_none());
    assert!(!output.end_of_speech);
}

#[test]
fn activation_vad_flushes_after_hangover_without_flushing_sustained_silence() {
    let sink = WarmCaptureSink::new(STAGED_CAPTURE_MAX_BYTES);
    let activation = Arc::new(RecordingConsumer::default());
    sink.set_activation_consumer(Some(Arc::clone(&activation) as Arc<dyn AudioConsumer>));
    let speech = vec![0x00, 0x40, 0x00, 0x40];
    sink.consume_pcm_chunk(&speech);
    for _ in 0..=ACTIVATION_VAD_HANGOVER_CHUNKS {
        sink.consume_pcm_chunk(&[0, 0, 0, 0]);
    }
    sink.consume_pcm_chunk(&[0, 0, 0, 0]);

    assert_eq!(*activation.segment_flushes.lock().unwrap(), 1);
    assert!(activation.chunks.lock().unwrap().len() >= 1);
}
#[test]
fn activation_fault_handler_uses_voice_generation_not_stream_generation() {
    let hub = WarmCaptureHub::new();
    let called = Arc::new(AtomicBool::new(false));
    let called_for_handler = Arc::clone(&called);
    hub.set_activation_generation(41);
    hub.set_activation_fault_handler(
        41,
        Some(Arc::new(move |_| {
            called_for_handler.store(true, Ordering::Release);
        })),
    );

    // The warm stream generation starts at zero; it is intentionally not the
    // voice-activation generation owned by Core.
    hub.stop_after_runtime_error(0, RecorderError::EngineFailed("stream failed".into()));

    assert!(called.load(Ordering::Acquire));
}

#[test]
fn native_alternatives_preserve_channels_format_and_advertised_rates() {
    let range = cpal::SupportedStreamConfigRange::new(
        2,
        cpal::SampleRate(44_100),
        cpal::SampleRate(48_000),
        cpal::SupportedBufferSize::Unknown,
        SampleFormat::F32,
    );
    let native = range.with_sample_rate(cpal::SampleRate(48_000));
    let alternatives = native_input_alternatives(Some(&native), [range, range]);
    assert_eq!(alternatives.len(), 1);
    assert_eq!(alternatives[0].channels(), 2);
    assert_eq!(alternatives[0].sample_format(), SampleFormat::F32);
    assert_eq!(alternatives[0].sample_rate().0, 44_100);
}

#[test]
fn unstarted_candidate_cannot_feed_asr_or_mark_audio_valid() {
    let state = StreamState::new();
    state.accepting_audio.store(false, Ordering::Release);
    let consumer = RecordingConsumer::default();
    process_callback(
        &[0.5; 320],
        1,
        TARGET_SAMPLE_RATE,
        &consumer,
        &|_| {},
        None,
        &state,
    );
    assert!(consumer.chunks.lock().unwrap().is_empty());
    assert!(state.last_callback_time.lock().is_none());
}

#[test]
fn startup_uses_candidates_in_order_and_stops_after_success() {
    let mut attempted = Vec::new();
    let result = try_input_candidates(
        ["native", "alternative", "other device"],
        RecorderError::NoInputDevice,
        |candidate| {
            attempted.push(candidate);
            if candidate == "alternative" {
                Ok(candidate)
            } else {
                Err(RecorderError::EngineFailed(candidate.into()))
            }
        },
    )
    .unwrap();
    assert_eq!(result, "alternative");
    assert_eq!(attempted, ["native", "alternative"]);
}

#[test]
fn permission_failure_never_probes_more_devices() {
    let mut attempts = 0;
    let result: Result<(), _> =
        try_input_candidates([1, 2], RecorderError::NoInputDevice, |_| {
            attempts += 1;
            Err(RecorderError::PermissionDenied)
        });
    assert!(matches!(result, Err(RecorderError::PermissionDenied)));
    assert_eq!(attempts, 1);
}

#[test]
fn downmix_to_mono_averages_complete_interleaved_frames() {
    let mono = downmix_to_mono(&[1.0, -1.0, 0.5, 0.25, 0.0], 2);

    assert_eq!(mono, vec![0.0, 0.375]);
}

#[test]
fn quantize_to_i16_le_clamps_and_reports_rms() {
    let (bytes, rms) = quantize_to_i16_le(&[-2.0, 0.0, 0.5, 2.0]);
    let samples = bytes
        .chunks_exact(2)
        .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
        .collect::<Vec<_>>();

    assert_eq!(samples, vec![-32767, 0, 16383, 32767]);
    assert!((rms - 0.75).abs() < 0.0001);
}

#[test]
fn resample_passthrough_updates_tail_sample_without_phase_drift() {
    let state = StreamState::new();
    *state.resample_phase.lock() = 0.5;

    let out = resample_to_target(
        &[0.1, -0.2, 0.3],
        TARGET_SAMPLE_RATE,
        TARGET_SAMPLE_RATE,
        &state,
    );

    assert_eq!(out, vec![0.1, -0.2, 0.3]);
    assert_eq!(*state.last_sample.lock(), 0.3);
    assert_eq!(*state.resample_phase.lock(), 0.5);
}

#[test]
fn resample_upsamples_with_linear_interpolation_and_tail_state() {
    let state = StreamState::new();

    let out = resample_to_target(&[0.0, 1.0], 8_000, TARGET_SAMPLE_RATE, &state);

    assert_eq!(out, vec![0.0, 0.5, 1.0]);
    assert_eq!(*state.last_sample.lock(), 1.0);
    assert_eq!(*state.resample_phase.lock(), 0.0);
}

#[test]
fn process_callback_resamples_non_target_input_before_emitting_pcm() {
    let consumer = RecordingConsumer::default();
    let levels = Arc::new(StdMutex::new(Vec::new()));
    let levels_for_handler = Arc::clone(&levels);
    let state = StreamState::new();

    process_callback(
        &[0.0, 1.0],
        1,
        8_000,
        &consumer,
        &move |level| levels_for_handler.lock().unwrap().push(level),
        None,
        &state,
    );

    let chunks = consumer.chunks.lock().unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(decode_i16_le(&chunks[0]), vec![0, 16383, 32767]);
    assert_eq!(*levels.lock().unwrap(), vec![1.0]);
    assert_eq!(state.callback_count.load(Ordering::Relaxed), 1);
}

#[test]
fn process_callback_reports_scaled_rms_level_and_peaks() {
    let consumer = RecordingConsumer::default();
    let levels = Arc::new(StdMutex::new(Vec::new()));
    let levels_for_handler = Arc::clone(&levels);
    let state = StreamState::new();

    process_callback(
        &[0.125, -0.125],
        1,
        TARGET_SAMPLE_RATE,
        &consumer,
        &move |level| levels_for_handler.lock().unwrap().push(level),
        None,
        &state,
    );

    let levels = levels.lock().unwrap();
    assert_eq!(levels.len(), 1);
    assert!((levels[0] - 0.5).abs() < 0.0001);
    assert_eq!(state.peak_input_rms_milli.load(Ordering::Relaxed), 125);
    assert_eq!(state.peak_output_rms_milli.load(Ordering::Relaxed), 125);
}

#[test]
fn process_callback_emits_pcm_level_and_liveness_marker() {
    let consumer = RecordingConsumer::default();
    let levels = Arc::new(StdMutex::new(Vec::new()));
    let levels_for_handler = Arc::clone(&levels);
    let state = StreamState::new();

    process_callback(
        &[0.25, -0.25],
        1,
        TARGET_SAMPLE_RATE,
        &consumer,
        &move |level| levels_for_handler.lock().unwrap().push(level),
        None,
        &state,
    );

    let chunks = consumer.chunks.lock().unwrap();
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].len(), 4);
    assert_eq!(*levels.lock().unwrap(), vec![1.0]);
    assert!(state.last_callback_time.lock().is_some());
    assert_eq!(state.callback_count.load(Ordering::Relaxed), 1);
}

#[test]
fn staged_sink_is_bounded_and_keeps_complete_samples() {
    let sink = CaptureSink::new(6);
    sink.consume_pcm_chunk(&[1, 2, 3, 4, 5, 6, 7, 8]);
    sink.consume_pcm_chunk(&[9]);

    let state = sink.state.lock();
    let CaptureSinkState::Staging { pcm } = &*state else {
        panic!("sink was promoted unexpectedly");
    };
    assert_eq!(pcm.len(), 6);
    assert_eq!(
        pcm.iter().copied().collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6]
    );
}

#[test]
fn staged_sink_promotes_prefix_before_live_pcm_and_levels() {
    let sink = CaptureSink::new(32);
    let consumer = Arc::new(RecordingConsumer::default());
    let levels = Arc::new(StdMutex::new(Vec::new()));
    let levels_for_handler = Arc::clone(&levels);
    sink.consume_pcm_chunk(&[1, 2]);
    sink.consume_pcm_chunk(&[3, 4]);
    sink.promote(
        Arc::clone(&consumer) as Arc<dyn AudioConsumer>,
        Arc::new(move |level| levels_for_handler.lock().unwrap().push(level)),
        None,
    )
    .unwrap();
    sink.consume_pcm_chunk(&[5, 6]);
    sink.publish_level(0.5);

    assert_eq!(
        consumer.chunks.lock().unwrap().as_slice(),
        &[vec![1, 2, 3, 4], vec![5, 6]]
    );
    let levels = levels.lock().unwrap();
    assert_eq!(levels.len(), 2);
    assert!(levels[0] > 0.0);
    assert_eq!(levels[1], 0.5);
}

#[test]
fn discarded_staged_sink_never_forwards_pcm() {
    let sink = CaptureSink::new(32);
    let consumer = Arc::new(RecordingConsumer::default());
    sink.consume_pcm_chunk(&[1, 2]);
    sink.discard();
    assert!(sink
        .promote(consumer as Arc<dyn AudioConsumer>, Arc::new(|_| {}), None)
        .is_err());
    sink.consume_pcm_chunk(&[3, 4]);
    let is_discarded = matches!(&*sink.state.lock(), CaptureSinkState::Discarded);
    assert!(is_discarded);
}

#[test]
fn warm_sink_captures_bounded_preroll_and_post_press_audio_in_order() {
    let sink = WarmCaptureSink::new(8);
    sink.consume_pcm_chunk(&[1, 2, 3, 4, 5, 6, 7, 8]);
    sink.arm(17, true).unwrap();
    sink.consume_pcm_chunk(&[9, 10]);
    sink.publish_level(0.75);

    let levels = Arc::new(StdMutex::new(Vec::new()));
    let levels_for_handler = Arc::clone(&levels);
    let consumer = Arc::new(RecordingConsumer::default());
    sink.promote(
        17,
        consumer.clone(),
        Arc::new(move |level| levels_for_handler.lock().unwrap().push(level)),
        None,
    )
    .unwrap();
    sink.consume_pcm_chunk(&[11, 12]);
    sink.publish_level(0.5);

    assert_eq!(
        consumer.chunks.lock().unwrap().as_slice(),
        &[vec![3, 4, 5, 6, 7, 8, 9, 10], vec![11, 12]]
    );
    assert_eq!(levels.lock().unwrap().as_slice(), &[0.75, 0.5]);
}

#[test]
fn warm_sink_activation_consumer_receives_standby_pcm_without_claiming_archive() {
    let sink = WarmCaptureSink::new(16);
    let consumer = Arc::new(RecordingConsumer::default());
    sink.set_activation_consumer(Some(consumer.clone() as Arc<dyn AudioConsumer>));
    sink.consume_pcm_chunk(&[1, 2, 3, 4]);
    sink.set_activation_consumer(None);
    sink.consume_pcm_chunk(&[5, 6]);

    assert_eq!(consumer.chunks.lock().unwrap().as_slice(), &[vec![1, 2, 3, 4]]);
    assert!(matches!(&*sink.state.lock(), WarmCaptureSinkState::Ring { .. }));
}

#[test]
fn warm_sink_activation_arm_excludes_wake_preroll() {
    let sink = WarmCaptureSink::new(16);
    sink.consume_pcm_chunk(&[1, 2, 3, 4]);
    sink.arm(19, false).unwrap();
    sink.consume_pcm_chunk(&[5, 6]);
    let consumer = Arc::new(RecordingConsumer::default());
    sink.promote(19, consumer.clone(), Arc::new(|_| {}), None)
        .unwrap();
    assert_eq!(consumer.chunks.lock().unwrap().as_slice(), &[vec![5, 6]]);
}
#[test]
fn warm_sink_staging_is_bounded_to_the_capture_capacity() {
    let sink = WarmCaptureSink::new(8);
    sink.consume_pcm_chunk(&[1, 2, 3, 4, 5, 6, 7, 8]);
    sink.arm(17, true).unwrap();
    sink.consume_pcm_chunk(&[9, 10, 11, 12, 13, 14, 15, 16]);
    sink.consume_pcm_chunk(&[17, 18, 19, 20, 21, 22]);

    let consumer = Arc::new(RecordingConsumer::default());
    sink.promote(17, consumer.clone(), Arc::new(|_| {}), None)
        .unwrap();

    assert_eq!(
        consumer.chunks.lock().unwrap().as_slice(),
        &[vec![9, 10, 11, 12, 13, 14, 15, 16]]
    );
}

#[test]
fn warm_sink_without_preroll_keeps_latest_post_wake_audio() {
    let sink = WarmCaptureSink::new(8);
    sink.arm(17, false).unwrap();
    sink.consume_pcm_chunk(&[1, 2, 3, 4, 5, 6, 7, 8]);
    sink.consume_pcm_chunk(&[9, 10, 11, 12, 13, 14, 15, 16]);
    sink.consume_pcm_chunk(&[17, 18, 19, 20, 21, 22]);

    let consumer = Arc::new(RecordingConsumer::default());
    sink.promote(17, consumer.clone(), Arc::new(|_| {}), None)
        .unwrap();

    assert_eq!(
        consumer.chunks.lock().unwrap().as_slice(),
        &[vec![15, 16, 17, 18, 19, 20, 21, 22]]
    );
}

#[test]
fn warm_sink_discard_removes_only_matching_generation() {
    let sink = WarmCaptureSink::new(16);
    sink.consume_pcm_chunk(&[1, 2]);
    sink.arm(17, true).unwrap();
    sink.arm(18, true).unwrap();
    sink.discard(17);
    sink.consume_pcm_chunk(&[3, 4]);

    let first = Arc::new(RecordingConsumer::default());
    let second = Arc::new(RecordingConsumer::default());
    sink.promote(18, second.clone(), Arc::new(|_| {}), None)
        .unwrap();
    sink.consume_pcm_chunk(&[5, 6]);

    assert!(first.chunks.lock().unwrap().is_empty());
    assert_eq!(
        second.chunks.lock().unwrap().as_slice(),
        &[vec![1, 2, 3, 4], vec![5, 6]]
    );
    assert!(sink.promote(17, first, Arc::new(|_| {}), None).is_err());
}

fn complete_hub_operation(operation: impl FnOnce() + Send + 'static) {
    let (finished, completion) = std::sync::mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        operation();
        finished.send(()).unwrap();
    });
    completion
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("capture lifecycle operation did not finish");
    worker.join().unwrap();
}

#[test]
fn cold_capture_applies_deferred_configuration_without_deadlock() {
    let hub = WarmCaptureHub::new();
    hub.begin_cold_capture().unwrap();
    hub.configure(
        false,
        Some("next microphone".into()),
        openless_core::AudioProcessingConfig::default(),
    );
    assert!(hub.pending_configuration.lock().is_some());
    assert!(hub.device_name.lock().is_none());

    let worker_hub = Arc::clone(&hub);
    complete_hub_operation(move || worker_hub.end_cold_capture());
    assert!(hub.pending_configuration.lock().is_none());
    assert!(!hub.enabled.load(Ordering::Acquire));
    assert_eq!(hub.device_name.lock().as_deref(), Some("next microphone"));
    // Applying the deferred change must leave the next capture admissible.
    hub.begin_cold_capture().unwrap();
    hub.end_cold_capture();
    assert!(hub.pending_configuration.lock().is_none());
}

#[test]
fn warm_config_change_keeps_staged_claim_on_cold_fallback() {
    let hub = WarmCaptureHub::new();
    hub.enabled.store(true, Ordering::Release);
    hub.sink.arm(42, true).unwrap();

    hub.configure(
        false,
        Some("next microphone".into()),
        openless_core::AudioProcessingConfig::default(),
    );

    assert!(hub.runtime_fallback_claims.lock().contains(&42));
    assert!(hub.pending_configuration.lock().is_some());
    assert!(!hub.sink.has_claims());
    hub.release_claim(42);
}

#[test]
fn last_warm_capture_applies_deferred_configuration_without_deadlock() {
    for claim_count in [1, 2] {
        let hub = WarmCaptureHub::new();
        hub.enabled.store(true, Ordering::Release);
        for press_id in 1..=claim_count {
            hub.sink.arm(press_id, true).unwrap();
            hub.sink
                .promote(
                    press_id,
                    Arc::new(RecordingConsumer::default()),
                    Arc::new(|_| {}),
                    None,
                )
                .unwrap();
        }
        hub.configure(
            false,
            Some("next microphone".into()),
            openless_core::AudioProcessingConfig::default(),
        );
        if claim_count == 2 {
            hub.release_claim(1);
            assert!(hub.enabled.load(Ordering::Acquire));
            assert!(hub.pending_configuration.lock().is_some());
            assert!(hub.device_name.lock().is_none());
        }

        let worker_hub = Arc::clone(&hub);
        complete_hub_operation(move || worker_hub.release_claim(claim_count));
        assert!(hub.pending_configuration.lock().is_none());
        assert!(!hub.enabled.load(Ordering::Acquire));
        assert_eq!(hub.device_name.lock().as_deref(), Some("next microphone"));
        assert!(!hub.sink.has_claims());
        hub.release_claim(claim_count);
        hub.begin_cold_capture().unwrap();
        hub.end_cold_capture();
        assert!(hub.pending_configuration.lock().is_none());
    }
}
