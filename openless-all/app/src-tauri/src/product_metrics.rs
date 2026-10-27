//! Debug acceptance timing only. Contains IDs/times/stages, never audio or text.
//! The audio callback only try_sends to a bounded channel; disk I/O is off-thread.
use std::sync::OnceLock;
#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all="snake_case")]
pub enum Stage { HotkeyStart, HotkeyStop, IgnoredPress, FirstRawPcm, FirstOutputPcm, Starting, Recording, Transcribing, Polishing, Inserting, InsertConfirmed, InsertUnknown, Cancelled, Failed,
    TargetCaptured, TargetLengthUnknown, TargetTooLarge, TargetValueUnavailable,
    TargetValueLengthMismatch, TargetRangeUnavailable, TargetNotEditable,
    TargetValueObserverUnavailable, TargetSelectionObserverUnavailable,
    TargetFocusObserverUnavailable, TargetWindowObserverUnavailable,
    TargetObserverUnavailable, TargetObserverTimeout, TargetChanged,
    TargetValueChanged, TargetSelectionChanged, TargetFocusChanged, TargetWindowChanged,
    TargetUnknownFailure,
    TargetElementChanged, TargetProcessChanged, TargetTextChanged, TargetRangeChanged,
    TargetUnsafe, TargetInvalidated, TargetAppChanged, TargetObserverStopped,
    TargetReadChanged,
    LocalAsrDecodeStarted, LocalAsrDecoded, LocalAsrPacingStarted, LocalAsrPacingFinished,
}
#[derive(serde::Serialize)]
struct Stamp { t_us:u64, stage:Stage, session:Option<openless_core::SessionId>, correlation:Option<u64>, elapsed_us:Option<u64> }
struct Recorder { epoch:std::time::Instant, tx:std::sync::mpsc::SyncSender<Stamp> }
static RECORDER:OnceLock<Recorder> = OnceLock::new();
pub fn init() {
    #[cfg(debug_assertions)]
    {
        let Some(directory) = std::env::var_os("SPEAK_MORE_ACCEPTANCE_METRICS_DIR") else { return; };
        let directory = std::path::PathBuf::from(directory);
        if !directory.is_absolute() || std::fs::create_dir_all(&directory).is_err() { return; }
        let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(directory.join("timings.jsonl")) else { return; };
        let (tx, rx) = std::sync::mpsc::sync_channel::<Stamp>(256);
        if RECORDER.set(Recorder{epoch:std::time::Instant::now(),tx}).is_err() { return; }
        let _ = std::thread::Builder::new().name("speak-more-timing".into()).spawn(move || {
            use std::io::Write;
            let mut file = std::io::BufWriter::new(file);
            for event in rx {
                if let Ok(line) = serde_json::to_vec(&event) { let _ = file.write_all(&line); let _ = file.write_all(b"\n"); let _ = file.flush(); }
            }
        });
    }
}
pub fn record(stage:Stage, session:Option<openless_core::SessionId>, correlation:Option<u64>, elapsed_us:Option<u64>) {
    if let Some(recorder) = RECORDER.get() {
        let _ = recorder.tx.try_send(Stamp {t_us:recorder.epoch.elapsed().as_micros() as u64,stage,session,correlation,elapsed_us});
    }
}

/// Exact allowlist only: native errors must never become log messages or fields.
pub fn record_target_failure(reason: &str, session: Option<openless_core::SessionId>) {
    let stage = match reason {
        "voiceEditDocumentLengthUnknown" => Stage::TargetLengthUnknown,
        "voiceEditDocumentTooLarge" => Stage::TargetTooLarge,
        "voiceEditValueUnavailable" => Stage::TargetValueUnavailable,
        "voiceEditValueLengthMismatch" => Stage::TargetValueLengthMismatch,
        "voiceEditRangeUnavailable" => Stage::TargetRangeUnavailable,
        "dictationTargetNotEditable" => Stage::TargetNotEditable,
        "dictationTargetObserverValue" => Stage::TargetValueObserverUnavailable,
        "dictationTargetObserverSelection" => Stage::TargetSelectionObserverUnavailable,
        "dictationTargetObserverFocus" => Stage::TargetFocusObserverUnavailable,
        "dictationTargetObserverWindow" => Stage::TargetWindowObserverUnavailable,
        "dictationTargetUnobservable" => Stage::TargetObserverUnavailable,
        "dictationTargetObserverTimeout" => Stage::TargetObserverTimeout,
        "dictationTargetChanged" | "voiceEditTargetChanged" => Stage::TargetChanged,
        "dictationTargetElementChanged" => Stage::TargetElementChanged,
        "dictationTargetProcessChanged" => Stage::TargetProcessChanged,
        "dictationTargetTextChanged" => Stage::TargetTextChanged,
        "dictationTargetRangeChanged" => Stage::TargetRangeChanged,
        "dictationTargetUnsafe" => Stage::TargetUnsafe,
        "dictationTargetInvalidated" => Stage::TargetInvalidated,
        "dictationTargetReadChanged" => Stage::TargetReadChanged,
        _ => Stage::TargetUnknownFailure,
    };
    record(stage, session, None, None);
}
