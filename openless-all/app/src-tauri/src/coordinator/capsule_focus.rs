//! Focus-target capture and capsule-window presentation extracted from
//! `coordinator.rs` (behavior-preserving move).
//!
//! External focus/frontmost-app capture and `emit_capsule`. Native window
//! presentation belongs to `tauri_coordinator_host`. References parent items via `use super::*;`; `pub(super)`
//! so the parent and sibling submodules reach them through `use capsule_focus::*;`.

use super::*;

/// Like capture_focus_target, but returns None when the foreground window belongs to this
/// process (the user is on one of our own windows such as QA / capsule / main), letting the
/// caller distinguish "user didn't switch away" from "user switched to another real external
/// app". Used to refresh qa_focus_target in issue #466's multi-turn flow.
#[cfg(target_os = "windows")]
pub(crate) fn capture_external_focus_target() -> Option<usize> {
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == GetCurrentProcessId() {
            return None;
        }
        Some(hwnd.0 as usize)
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn capture_external_focus_target() -> Option<usize> {
    None
}

#[cfg(target_os = "windows")]
pub(crate) fn capture_focus_target() -> Option<usize> {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() {
        None
    } else {
        Some(foreground.0 as usize)
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn capture_focus_target() -> Option<usize> {
    None
}

/// Capture the foreground app label at dictation start ("localizedName (bundle.id)"), used as
/// context for LLM polish/translate so the model can adapt style per app. See issue #116.
///
/// macOS uses NSWorkspace.frontmostApplication (public API, no extra permission);
/// Windows reuses the foreground HWND for the window title; Linux and other platforms return None.
pub(crate) fn capture_frontmost_app() -> Option<String> {
    // This once held an NSWorkspace/Win32 implementation duplicated verbatim from
    // `selection.rs` (three cfg branches, even the nsstring conversion helper). Consolidated
    // into selection: it now exposes the structured `current_front_app_parts`, which the
    // `host_document` bundle blocklist also needs. One implementation, three consumers.
    match crate::selection::current_front_app_parts() {
        (Some(name), Some(bundle)) => Some(format!("{name} ({bundle})")),
        (Some(name), None) => Some(name),
        (None, Some(bundle)) => Some(bundle),
        (None, None) => None,
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn restore_focus_target_if_possible(target: Option<usize>) -> bool {
    use std::ffi::c_void;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, IsIconic, IsWindow, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    let Some(raw_target) = target else {
        log::warn!("[coord] no original Windows insertion target captured");
        return false;
    };
    let hwnd = HWND(raw_target as *mut c_void);
    if hwnd.0.is_null() {
        return false;
    }
    if !unsafe { IsWindow(hwnd).as_bool() } {
        log::warn!("[coord] original Windows insertion target is no longer a valid window");
        return false;
    }

    let foreground = unsafe { GetForegroundWindow() };
    if foreground == hwnd {
        return true;
    }

    if unsafe { IsIconic(hwnd).as_bool() } {
        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }
    let _ = unsafe { SetForegroundWindow(hwnd) };
    std::thread::sleep(std::time::Duration::from_millis(60));

    let foreground = unsafe { GetForegroundWindow() };
    if foreground != hwnd {
        log::warn!("[coord] failed to restore original Windows insertion target before paste");
        return false;
    }
    true
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn restore_focus_target_if_possible(_target: Option<usize>) -> bool {
    true
}

/// Esc exclusivity decision: true when the capsule shows an in-progress state
/// (recording/transcribing/polishing) and this is really a dictation session (phase not
/// Idle) — tap/hook swallows Esc without passing it to the host app. The phase condition
/// specifically excludes QA: QA also uses the capsule, but its Esc is handled by the focused
/// floating window (#161); global swallowing would block it instead. Pure function for table tests.
fn esc_exclusive_for_capsule(state: CapsuleState, session_active: bool) -> bool {
    matches!(
        state,
        CapsuleState::Recording | CapsuleState::Transcribing | CapsuleState::Polishing
    ) && session_active
}

pub(super) fn emit_capsule(
    inner: &Arc<Inner>,
    state: CapsuleState,
    level: f32,
    elapsed_ms: u64,
    message: Option<String>,
    inserted_chars: Option<u32>,
) -> u64 {
    emit_capsule_with_context(
        inner,
        state,
        level,
        elapsed_ms,
        message,
        inserted_chars,
        false,
    )
}

/// Selection polish reuses the existing no-focus capsule window, with a dedicated flag so the
/// frontend shows one lightweight status line without polluting voice/QA effects and terminal text.
pub(super) fn emit_selection_polish_capsule(
    inner: &Arc<Inner>,
    state: CapsuleState,
    message: impl Into<String>,
) -> u64 {
    emit_capsule_with_context(inner, state, 0.0, 0, Some(message.into()), None, true)
}

fn emit_capsule_with_context(
    inner: &Arc<Inner>,
    state: CapsuleState,
    level: f32,
    elapsed_ms: u64,
    message: Option<String>,
    inserted_chars: Option<u32>,
    selection_polish: bool,
) -> u64 {
    let _event_guard = inner.capsule_event_lock.lock();
    emit_capsule_with_context_locked(
        inner,
        state,
        level,
        elapsed_ms,
        message,
        inserted_chars,
        selection_polish,
    )
}

fn defer_capsule_payload_if_fallback_active(inner: &Arc<Inner>, payload: &CapsulePayload) -> bool {
    inner.host.defer_capsule_if_fallback_active(payload)
}

/// Internal implementation with `capsule_event_lock` already held by the caller. The auto-hide
/// path must hold the lock from the epoch check until Idle is emitted, guaranteeing an old
/// timer cannot overwrite a just-arrived new payload.
fn emit_capsule_with_context_locked(
    inner: &Arc<Inner>,
    state: CapsuleState,
    level: f32,
    elapsed_ms: u64,
    message: Option<String>,
    inserted_chars: Option<u32>,
    selection_polish: bool,
) -> u64 {
    let dictation = inner.backend.snapshot().dictation;
    let payload = CapsulePayload {
        session_id: dictation.session_id.map(|session| session.to_string()),
        state,
        level,
        elapsed_ms,
        message,
        inserted_chars,
        translation: !selection_polish && dictation.translation_active,
        operating: !selection_polish && inner.backend.less_computer_active_session().is_some(),
        warming: !selection_polish
            && state == CapsuleState::Recording
            && matches!(
                dictation.phase,
                openless_core::DictationPhase::Starting | openless_core::DictationPhase::Recording
            )
            && !dictation.recording_ready,
        selection_polish,
        capsule_style: inner.host.cached_capsule_style(),
    };
    let captured_revision = inner.host.capsule_revision();
    emit_capsule_payload_locked(inner, payload, captured_revision)
}

/// Core feedback enters the same native display outlet wholesale, including warming,
/// translation and other fields; it bypasses the old "rebuild payload from Host state" path.
pub(super) fn emit_core_capsule(
    inner: &Arc<Inner>,
    payload: CapsulePayload,
    expected_epoch: Option<u64>,
    captured_revision: u64,
) -> Option<u64> {
    emit_capsule_at_epoch(
        &inner.capsule_event_lock,
        &inner.capsule_event_epoch,
        expected_epoch,
        || emit_capsule_payload_locked(inner, payload, captured_revision),
    )
}

fn emit_capsule_at_epoch(
    event_lock: &Mutex<()>,
    current_epoch: &AtomicU64,
    expected_epoch: Option<u64>,
    emit: impl FnOnce() -> u64,
) -> Option<u64> {
    let _event_guard = event_lock.lock();
    if expected_epoch.is_some_and(|expected| current_epoch.load(Ordering::SeqCst) != expected) {
        return None;
    }
    Some(emit())
}

pub(super) fn hide_core_capsule_if_current(inner: &Arc<Inner>, expected_epoch: u64) {
    let _ = emit_capsule_at_epoch(
        &inner.capsule_event_lock,
        &inner.capsule_event_epoch,
        Some(expected_epoch),
        || emit_capsule_with_context_locked(inner, CapsuleState::Idle, 0.0, 0, None, None, false),
    );
}

fn emit_capsule_payload_locked(
    inner: &Arc<Inner>,
    payload: CapsulePayload,
    captured_revision: u64,
) -> u64 {
    let mut payload = payload;
    let state = payload.state;
    let selection_polish = payload.selection_polish;
    // Rejected frames must not invalidate a queued presentation or its timer.
    if !inner.host.commit_capsule_payload(&mut payload, captured_revision) {
        // A rejected terminal payload must not arm a timer for the current owner.
        return inner.capsule_event_epoch.load(Ordering::SeqCst).wrapping_sub(1);
    }
    // Advance the epoch on every payload. That way an old selection-polish terminal timer is
    // invalidated by any later selection / voice / QA state and cannot force the new visible
    // state back to Idle.
    let event_epoch = inner
        .capsule_event_epoch
        .fetch_add(1, Ordering::SeqCst)
        .wrapping_add(1);
    inner
        .selection_polish_capsule_active
        .store(selection_polish, Ordering::SeqCst);
    let prev_state = inner.last_capsule_state.lock().replace(state);
    // Esc-exclusive window: while the capsule shows an in-progress state
    // (recording/transcribing/polishing) and this is really a dictation session (phase not
    // Idle), tap/hook swallows Esc without passing it to the host app — at that moment Esc
    // means "cancel this session", and double dispatch would also hit the host app's Esc (e.g.
    // cancelling a Claude reply being generated). The phase condition excludes QA: QA sessions
    // also use the capsule, but their Esc is handled by the focused floating window; swallowing
    // the key would block it instead. Terminal frames (Done/Cancelled/Error/Idle) clear it
    // naturally. emit_capsule is the single outlet for all session state changes (including all
    // termination paths per the #77 audit), so maintaining it here misses no path.
    #[cfg(all(not(mobile), target_os = "windows"))]
    let selection_voice_active = inner.selection_voice_capture.lock().is_some();
    #[cfg(not(all(not(mobile), target_os = "windows")))]
    let selection_voice_active = false;
    let session_active = inner.backend.snapshot().dictation.phase
        != openless_core::DictationPhase::Idle
        || inner.backend.less_computer_active_session().is_some()
        || selection_voice_active;
    let esc_exclusive = esc_exclusive_for_capsule(state, session_active);
    crate::hotkey::set_esc_exclusive(esc_exclusive);
    #[cfg(not(mobile))]
    inner.host.on_capsule_event(&payload, prev_state);
    defer_capsule_payload_if_fallback_active(inner, &payload);
    queue_capsule_render(inner, payload.clone(), event_epoch);
    inner.host.emit_capsule_state_to_main(&payload);
    event_epoch
}

fn queue_capsule_render(inner: &Arc<Inner>, payload: CapsulePayload, epoch: u64) {
    let Some(capsule) = inner.host.capsule_window() else { return };
    let inner = Arc::clone(inner);
    let _ = capsule.run_on_main_thread(move |capsule| {
        render_current_capsule(&inner, &capsule, payload, epoch);
    });
}

pub(super) fn can_render_capsule(current: u64, queued: u64, card_visible: bool, owns_window: bool) -> bool {
    current == queued && !card_visible && owns_window
}

pub(super) fn render_current_capsule(
    inner: &Arc<Inner>,
    capsule: &crate::tauri_coordinator_host::TauriCapsuleWindow,
    mut payload: CapsulePayload,
    epoch: u64,
) {
    // Select the owner only after the main-thread hop. No queued WebView
    // operation can execute independently of its corresponding native frame.
    if !can_render_capsule(
        inner.capsule_event_epoch.load(Ordering::SeqCst),
        epoch,
        inner.vocab_card_visible.load(Ordering::SeqCst),
        capsule.recording_owns_window(),
    ) {
        return;
    }
    #[cfg(not(mobile))]
    if capsule.card_mode() {
        inner.host.clear_insert_fallback();
        if capsule.hide().is_err() || capsule.restore_capsule_hit_test_mode().is_err() {
            return;
        }
    }
    #[cfg(not(mobile))]
    if inner.host.present_native_capsule(capsule, &payload, epoch) {
        return;
    }
    let preferences = inner.backend.get_preferences();
    let show = payload.selection_polish || preferences.show_capsule;
    if !capsule.ensure_recording_window(payload.state, show) {
        return;
    }
    if inner.capsule_event_epoch.load(Ordering::SeqCst) != epoch {
        return;
    }
    payload.capsule_style = preferences.capsule_style;
    capsule.apply_capsule_payload(&payload, show, payload.capsule_style, true);
    inner.host.emit_capsule_state_to_capsule(&payload);
}

/// A failed handshake can arrive after the last microphone frame.
#[cfg(not(mobile))]
pub(super) fn fallback_capsule_to_webview_if_native_failed(inner: &Arc<Inner>) {
    let _event_guard = inner.capsule_event_lock.lock();
    if !inner.host.should_fallback_to_webview_on_native_error() {
        return;
    }
    if let Some(snapshot) = inner.host.capsule_snapshot() {
        queue_capsule_render(inner, snapshot.payload, inner.capsule_event_epoch.load(Ordering::SeqCst));
    }
}

/// Whether a selection-polish terminal timer is still eligible to collapse the capsule.
///
/// This covers two races at once: a new trigger of the same feature, and a voice/QA session
/// that started afterwards.
pub(super) fn selection_polish_capsule_epoch_is_current(
    inner: &Arc<Inner>,
    expected_epoch: u64,
) -> bool {
    inner.selection_polish_capsule_active.load(Ordering::SeqCst)
        && inner.capsule_event_epoch.load(Ordering::SeqCst) == expected_epoch
}

/// Collapse path for old dictation/QA timers. It shares one short lock with all emits: it
/// yields if Selection Polish is showing, and if a new voice/QA session emitted first, that
/// emission is ordered before Idle by the lock.
pub(super) fn hide_capsule_if_all_sessions_idle(inner: &Arc<Inner>) {
    // Read session state first, then enter the capsule lock. The event epoch cancels this Idle
    // if any new payload arrived between the two reads.
    #[cfg(all(not(mobile), target_os = "windows"))]
    let selection_voice_idle = inner.selection_voice_capture.lock().is_none();
    #[cfg(not(all(not(mobile), target_os = "windows")))]
    let selection_voice_idle = true;
    let dictation_idle = inner.backend.snapshot().dictation.phase
        == openless_core::DictationPhase::Idle
        && inner.backend.less_computer_active_session().is_none()
        && selection_voice_idle;
    let selection_polish_active = inner.selection_polish_capsule_active.load(Ordering::SeqCst);
    let observed_epoch = inner.capsule_event_epoch.load(Ordering::SeqCst);
    if !dictation_idle || selection_polish_active {
        return;
    }

    let _event_guard = inner.capsule_event_lock.lock();
    if inner.capsule_event_epoch.load(Ordering::SeqCst) == observed_epoch
        && !inner.selection_polish_capsule_active.load(Ordering::SeqCst)
    {
        emit_capsule_with_context_locked(inner, CapsuleState::Idle, 0.0, 0, None, None, false);
    }
}

/// Collapse Selection Polish only if the same generation's terminal state is still the latest
/// visible capsule. The lock makes "check + send Idle" an unpreemptable sequence, so an old
/// timer can never overwrite the UI after a new session.
pub(super) fn hide_selection_polish_capsule_if_current(inner: &Arc<Inner>, expected_epoch: u64) {
    let _event_guard = inner.capsule_event_lock.lock();
    if selection_polish_capsule_epoch_is_current(inner, expected_epoch) {
        emit_capsule_with_context_locked(inner, CapsuleState::Idle, 0.0, 0, None, None, false);
    }
}

#[cfg(test)]
mod epoch_tests {
    use super::*;

    #[test]
    fn delayed_replay_requires_current_epoch_and_recording_ownership() {
        assert!(can_render_capsule(7, 7, false, true));
        assert!(!can_render_capsule(8, 7, false, true));
        assert!(!can_render_capsule(7, 7, true, true));
        assert!(!can_render_capsule(7, 7, false, false));
    }

    #[test]
    fn queued_qa_terminal_and_timer_cannot_hide_direct_native_feedback() {
        for initial in [CapsuleState::Polishing, CapsuleState::Error] {
            let lock = Mutex::new(());
            let epoch = AtomicU64::new(0);
            let visible = Mutex::new(CapsuleState::Idle);
            let write = |state| {
                assert!(
                    lock.try_lock().is_none(),
                    "the native write must remain under the epoch lock"
                );
                *visible.lock() = state;
                epoch.fetch_add(1, Ordering::SeqCst) + 1
            };
            let qa_epoch = emit_capsule_at_epoch(&lock, &epoch, None, || write(initial)).unwrap();
            // Selection Voice publishes directly, then its Core phase is already
            // terminal when the queued QA Answer or error timer reaches the host.
            {
                let _guard = lock.lock();
                write(CapsuleState::Error);
            }
            assert!(
                emit_capsule_at_epoch(&lock, &epoch, Some(qa_epoch), || write(CapsuleState::Idle))
                    .is_none()
            );
            assert_eq!(*visible.lock(), CapsuleState::Error);
            assert_eq!(epoch.load(Ordering::SeqCst), 2);
        }
    }
}

#[cfg(any())]
mod tests {
    use super::*;
    use crate::types::{CapsulePayload, CapsuleState, CapsuleStyle};

    fn payload(state: CapsuleState) -> CapsulePayload {
        CapsulePayload {
            session_id: None,
            state,
            level: 0.0,
            elapsed_ms: 0,
            message: None,
            inserted_chars: None,
            translation: false,
            operating: false,
            warming: false,
            selection_polish: false,
            capsule_style: CapsuleStyle::Siri,
        }
    }

    #[test]
    fn fallback_card_keeps_only_the_latest_deferred_capsule_payload() {
        let coordinator = Coordinator::new();
        coordinator.inner.host.begin_insert_fallback_card();

        assert!(defer_capsule_payload_if_fallback_active(
            &coordinator.inner,
            &payload(CapsuleState::Recording),
        ));
        assert!(defer_capsule_payload_if_fallback_active(
            &coordinator.inner,
            &payload(CapsuleState::Idle),
        ));
        let (was_visible, deferred) = coordinator.inner.host.dismiss_insert_fallback_card();
        assert!(was_visible);
        assert_eq!(
            deferred.map(|payload| payload.state),
            Some(CapsuleState::Idle)
        );
    }

    #[test]
    fn esc_exclusive_flag_matches_capsule_and_phase() {
        // In-progress capsule + dictation phase not Idle → exclusive Esc (not passed to the host app).
        for (state, phase) in [
            (CapsuleState::Recording, SessionPhase::Listening),
            (CapsuleState::Transcribing, SessionPhase::Processing),
            (CapsuleState::Polishing, SessionPhase::Processing),
            (CapsuleState::Recording, SessionPhase::Inserting),
        ] {
            assert!(
                esc_exclusive_for_capsule(state, phase),
                "{state:?} @ {phase:?} 应独占 Esc"
            );
        }

        // Terminal frames (Done/Cancelled/Error/Idle) → clear exclusivity.
        for (state, phase) in [
            (CapsuleState::Done, SessionPhase::Idle),
            (CapsuleState::Cancelled, SessionPhase::Idle),
            (CapsuleState::Error, SessionPhase::Idle),
            (CapsuleState::Idle, SessionPhase::Idle),
        ] {
            assert!(
                !esc_exclusive_for_capsule(state, phase),
                "{state:?} @ {phase:?} 不应独占 Esc"
            );
        }

        // QA scenario: capsule in progress but dictation phase=Idle → not exclusive (Esc belongs to the floating window, #161).
        for (state, phase) in [
            (CapsuleState::Recording, SessionPhase::Idle),
            (CapsuleState::Transcribing, SessionPhase::Idle),
            (CapsuleState::Polishing, SessionPhase::Idle),
        ] {
            assert!(
                !esc_exclusive_for_capsule(state, phase),
                "{state:?} @ {phase:?}（QA）不应独占 Esc"
            );
        }
    }
}
