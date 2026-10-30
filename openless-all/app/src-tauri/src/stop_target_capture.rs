//! Stop-specific native capture policy and a host-context reader bound to that snapshot.
use futures_util::future::BoxFuture;
use openless_core::{
    BackendError, CapturedTextTarget, HostContextAdapter, HostContextCapture, StopTargetCapture,
};

pub(crate) fn capture_for_stop(
    accessibility_granted: bool,
    capture: impl FnOnce() -> Result<CapturedTextTarget, String>,
    mut record_rejection: impl FnMut(&'static str),
) -> StopTargetCapture {
    let rejection = |reason: Option<&str>, granted: bool, record: &mut dyn FnMut(&'static str)| {
        super::insertion_preflight::validate_stop(
            super::insertion_preflight::StartChecks {
                target_available: false,
                capture_error: reason,
                sticky_target_error: None,
                accessibility_granted: granted,
                microphone_blocked: false,
            },
            record,
        )
        .expect_err("a missing stop target is unavailable")
    };
    if !accessibility_granted {
        return StopTargetCapture::Unavailable(rejection(None, false, &mut record_rejection));
    }
    match capture() {
        Ok(captured) => StopTargetCapture::Captured(captured),
        Err(reason) => {
            StopTargetCapture::Unavailable(rejection(Some(&reason), true, &mut record_rejection))
        }
    }
}

pub(crate) struct BoundHostContext<R> {
    front_app: Option<String>,
    cached_window: R,
}
impl<R> BoundHostContext<R> {
    pub(crate) fn new(front_app: Option<String>, cached_window: R) -> Self {
        Self {
            front_app,
            cached_window,
        }
    }
}
impl<R> HostContextAdapter for BoundHostContext<R>
where
    R: Fn() -> Option<openless_core::host_document::DocumentWindow> + Send + Sync,
{
    fn capture(
        &self,
        include_cursor: bool,
    ) -> BoxFuture<'static, Result<HostContextCapture, BackendError>> {
        let window = include_cursor.then(|| (self.cached_window)()).flatten();
        let capture = HostContextCapture {
            front_app: self.front_app.clone(),
            cursor_context: window.map(|window| {
                let before: String = window.text.chars().take(window.cursor).collect();
                let after: String = window.text.chars().skip(window.cursor).collect();
                openless_core::prompts::cursor_context_input(&before, &after)
            }),
        };
        Box::pin(async move { Ok(capture) })
    }
}
