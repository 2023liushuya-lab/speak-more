//! Bounded, memory-only offline ASR prefetch. The audio callback only queues
//! complete chunks; decoding runs sequentially off the capture/UI threads.
use openless_core::{BackendError, BackendErrorCode, TranscriptOutput};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::{mpsc, oneshot};
type Decode = Arc<
    dyn Fn(Vec<u8>) -> Pin<Box<dyn Future<Output = Result<String, BackendError>> + Send>>
        + Send
        + Sync,
>;
const CHUNK_BYTES: usize = 32_000 * 20;
const MAX_BYTES: usize = 32_000 * 600;
struct State {
    pending: Vec<u8>,
    sender: Option<mpsc::UnboundedSender<Vec<u8>>>,
    total: usize,
    overflowed: bool,
}
pub(super) struct Capture {
    state: Mutex<State>,
    result: Mutex<Option<oneshot::Receiver<Result<TranscriptOutput, BackendError>>>>,
    cancelled: Arc<AtomicBool>,
}
fn cancelled_error() -> BackendError {
    BackendError::new(BackendErrorCode::Cancelled, "Transcription cancelled")
}
impl Capture {
    pub(super) fn new(decode: Decode, cancelled: Arc<AtomicBool>) -> Self {
        let (sender, mut receiver) = mpsc::unbounded_channel::<Vec<u8>>();
        let (result_tx, result_rx) = oneshot::channel();
        let cancel = cancelled.clone();
        tokio::spawn(async move {
            let result = async {
                let mut parts = Vec::new();
                let mut bytes = 0u64;
                while let Some(pcm) = receiver.recv().await {
                    if cancel.load(Ordering::Acquire) {
                        return Err(cancelled_error());
                    }
                    bytes += pcm.len() as u64;
                    let text = decode(pcm).await?;
                    if cancel.load(Ordering::Acquire) {
                        return Err(cancelled_error());
                    }
                    parts.push(text);
                }
                if cancel.load(Ordering::Acquire) {
                    return Err(cancelled_error());
                }
                Ok(TranscriptOutput {
                    text: openless_core::asr::whisper::join_transcript_chunks(&parts),
                    duration_ms: bytes / 32,
                })
            }
            .await;
            let _ = result_tx.send(result);
        });
        Self {
            state: Mutex::new(State {
                pending: Vec::new(),
                sender: Some(sender),
                total: 0,
                overflowed: false,
            }),
            result: Mutex::new(Some(result_rx)),
            cancelled,
        }
    }
    pub(super) fn push(&self, pcm: &[u8]) {
        if self.cancelled.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.sender.is_none() || state.overflowed {
            return;
        }
        if state.total.saturating_add(pcm.len()) > MAX_BYTES {
            state.overflowed = true;
            return;
        }
        state.total += pcm.len();
        let mut remaining = pcm;
        while !remaining.is_empty() {
            let take = (CHUNK_BYTES - state.pending.len()).min(remaining.len());
            state.pending.extend_from_slice(&remaining[..take]);
            remaining = &remaining[take..];
            if state.pending.len() == CHUNK_BYTES {
                let chunk = std::mem::take(&mut state.pending);
                if state
                    .sender
                    .as_ref()
                    .is_some_and(|tx| tx.send(chunk).is_err())
                {
                    state.sender = None;
                    break;
                }
            }
        }
    }
    pub(super) fn finish(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<TranscriptOutput, BackendError>> + Send>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let result = self.result.lock().unwrap_or_else(|e| e.into_inner()).take();
        let overflowed = state.overflowed;
        let budget =
            openless_core::provider_rules::experimental_transcribe_timeout(state.total as u64 / 32);
        let cancelled = self.cancelled.clone();
        if let Some(sender) = state.sender.take() {
            if !state.pending.is_empty() && !overflowed {
                let _ = sender.send(std::mem::take(&mut state.pending));
            }
        }
        if overflowed {
            self.cancelled.store(true, Ordering::Release);
            state.pending.clear();
        }
        Box::pin(async move {
            if overflowed {
                return Err(BackendError::new(
                    BackendErrorCode::InvalidArgument,
                    "Recording exceeds the ten-minute limit",
                ));
            }
            let receiver = result.ok_or_else(|| {
                BackendError::new(
                    BackendErrorCode::InvalidState,
                    "Recording already finalized",
                )
            })?;
            tokio::time::timeout(budget, receiver)
                .await
                .map_err(|_| {
                    cancelled.store(true, Ordering::Release);
                    BackendError::new(
                        BackendErrorCode::Provider,
                        "Experimental transcription timed out",
                    )
                })?
                .map_err(|_| {
                    BackendError::new(BackendErrorCode::Internal, "Local chunk worker stopped")
                })?
        })
    }
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.sender = None;
        state.pending.clear();
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.cancel();
    }
}
