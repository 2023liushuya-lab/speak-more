#[path = "../../src/asr/local/experimental/chunked_capture.rs"]
mod chunked_capture;
use std::sync::{atomic::AtomicBool, Arc, Mutex};
use tokio::sync::Semaphore;
#[tokio::test]
async fn completed_audio_is_decoded_before_stop_and_tail_is_never_lost() {
    let decoded = Arc::new(Semaphore::new(0));
    let received = Arc::new(Mutex::new(Vec::new()));
    let signal = decoded.clone();
    let observed = received.clone();
    let capture = chunked_capture::Capture::new(
        Arc::new(move |pcm| {
            let signal = signal.clone();
            let observed = observed.clone();
            Box::pin(async move {
                observed.lock().unwrap().extend_from_slice(&pcm);
                signal.add_permits(1);
                Ok("fixture".into())
            })
        }),
        Arc::new(AtomicBool::new(false)),
    );
    let first = vec![1; 32_000 * 20];
    capture.push(&first);
    tokio::time::timeout(std::time::Duration::from_secs(2), decoded.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    assert_eq!(
        received.lock().unwrap().len(),
        first.len(),
        "ASR must run during capture, not only after stop"
    );
    let tail = vec![2; 32_000];
    capture.push(&tail);
    let output = capture.finish().await.unwrap();
    assert_eq!(output.duration_ms, 21_000);
    assert_eq!(*received.lock().unwrap(), [first, tail].concat());
    assert!(
        capture.finish().await.is_err(),
        "a session can finalize only once"
    );
}

#[tokio::test]
async fn cancellation_never_releases_a_late_transcript() {
    let entered = Arc::new(Semaphore::new(0));
    let release = Arc::new(Semaphore::new(0));
    let signal = entered.clone();
    let gate = release.clone();
    let capture = chunked_capture::Capture::new(
        Arc::new(move |_| {
            let signal = signal.clone();
            let gate = gate.clone();
            Box::pin(async move {
                signal.add_permits(1);
                gate.acquire().await.unwrap().forget();
                Ok("late fixture".into())
            })
        }),
        Arc::new(AtomicBool::new(false)),
    );
    capture.push(&vec![1; 32_000 * 20]);
    entered.acquire().await.unwrap().forget();
    capture.cancel();
    capture.push(&vec![2; 32_000]);
    release.add_permits(1);
    assert_eq!(
        capture.finish().await.unwrap_err().code,
        openless_core::BackendErrorCode::Cancelled
    );
}
#[tokio::test]
async fn finish_waits_for_the_tail_and_propagates_decode_errors() {
    let gate = Arc::new(Semaphore::new(0));
    let release = gate.clone();
    let capture = chunked_capture::Capture::new(
        Arc::new(move |_| {
            let gate = gate.clone();
            Box::pin(async move {
                gate.acquire().await.unwrap().forget();
                Ok("tail fixture".into())
            })
        }),
        Arc::new(AtomicBool::new(false)),
    );
    capture.push(&vec![1; 32_000]);
    let mut finish = capture.finish();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), finish.as_mut())
            .await
            .is_err()
    );
    release.add_permits(1);
    assert_eq!(finish.await.unwrap().duration_ms, 1000);
    let capture = chunked_capture::Capture::new(
        Arc::new(|_| {
            Box::pin(async {
                Err(openless_core::BackendError::new(
                    openless_core::BackendErrorCode::Provider,
                    "fixture failure",
                ))
            })
        }),
        Arc::new(AtomicBool::new(false)),
    );
    capture.push(&vec![1; 32_000 * 21]);
    assert_eq!(
        capture.finish().await.unwrap_err().code,
        openless_core::BackendErrorCode::Provider
    );
}
