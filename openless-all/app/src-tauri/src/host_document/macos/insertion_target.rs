//! Dictation can paste without reading the host document. Strict editors keep
//! exact edit guards; terminals and incomplete AX implementations use an
//! identity-only anchor, never a scrollback or document-text read.
use super::*;

#[derive(Clone)]
pub(crate) enum DictationTarget {
    Strict(StrictDictationTarget),
    Focus(FocusTarget),
}

impl DictationTarget {
    pub(crate) fn is_terminal(&self) -> bool {
        match self {
            Self::Strict(_) => false,
            Self::Focus(target) => target.anchor.terminal,
        }
    }

    /// The stopped control's already captured baseline only. Never query current focus here.
    pub(crate) fn captured_cursor_window(
        &self,
        budget_chars: usize,
    ) -> Option<super::super::DocumentWindow> {
        match self {
            Self::Strict(target) => Some(window_around_cursor(
                &target.original.text,
                utf16_offset_to_char_offset(
                    &target.original.text,
                    target.original.selection_utf16.location as usize,
                ),
                budget_chars,
            )),
            Self::Focus(_) => None,
        }
    }
    /// Existing observer state only: no focus query, document read or commit.
    pub(crate) fn rejection_cause(&self) -> Option<&'static str> {
        match self {
            Self::Strict(target) => target.guard.rejection_cause(),
            Self::Focus(target) => target.guard.rejection_cause(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct FocusTarget {
    anchor: FocusAnchor,
    guard: Arc<super::super::dictation_guard::CommitGuard>,
    watch: Arc<DictationTargetWatch>,
}
#[derive(Clone)]
struct FocusAnchor {
    element: SendableElement,
    window: SendableElement,
    pid: i32,
    range: Option<CFRange>,
    terminal: bool,
}
impl FocusAnchor {
    fn fingerprint(&self) -> super::super::dictation_guard::Fingerprint {
        super::super::dictation_guard::Fingerprint {
            pid: self.pid,
            // Deliberately contains no host text.
            text: String::new(),
            selection: self
                .range
                .map(|r| (r.location, r.length))
                .unwrap_or((-1, 0)),
        }
    }
    unsafe fn current(&self) -> Result<(super::super::dictation_guard::Fingerprint, bool), String> {
        let current = capture_focus_anchor(self.terminal)?;
        let same = CFEqual(
            current.element.as_ref() as CFTypeRef,
            self.element.as_ref() as CFTypeRef,
        ) != 0
            && CFEqual(
                current.window.as_ref() as CFTypeRef,
                self.window.as_ref() as CFTypeRef,
            ) != 0;
        // If this control supplied a range originally, losing that capability
        // cannot be silently treated as an unchanged caret.
        let range = if self.range.is_some() {
            current.range
        } else {
            None
        };
        Ok((
            super::super::dictation_guard::Fingerprint {
                pid: current.pid,
                text: String::new(),
                selection: range.map(|r| (r.location, r.length)).unwrap_or((-1, 0)),
            },
            same,
        ))
    }
}

unsafe fn capture_focus_anchor(terminal: bool) -> Result<FocusAnchor, String> {
    let element = match focused_insertion_element(voice_edit_gate()) {
        GatedElement::Ready(element) => element,
        GatedElement::Blocked(super::super::BlockReason::SecureInput) => {
            return Err("secureInputActive".into())
        }
        GatedElement::Blocked(super::super::BlockReason::SecureTextField) => {
            return Err("secureTextField".into())
        }
        GatedElement::Blocked(_) => return Err("blockedApp".into()),
        GatedElement::Unavailable(why) => {
            return Err(match why {
                "could not confirm which app owns the focused element" => {
                    "dictationCaptureOwnerUnavailable"
                }
                "front application changed during AX read" => "dictationTargetAppChanged",
                "focused UI element acquisition timed out" => "dictationCaptureFocusTimeout",
                "front application unavailable" | "application AX element unavailable" => {
                    "dictationCaptureApplicationUnavailable"
                }
                "focused UI element query failed" => "dictationCaptureFocusQueryFailed",
                "focused UI element not editable" => "dictationTargetNotEditable",
                "accessibility authorization unavailable" => "accessibilityDenied",
                _ => "dictationCaptureFocusUnavailable",
            }
            .into())
        }
    };
    let retained = SendableElement::retained(element);
    CFRelease(element as CFTypeRef);
    let role = copy_string_attr(retained.as_ref(), b"AXRole\0");
    if !matches!(
        role.as_deref(),
        Some("AXTextArea" | "AXTextField" | "AXComboBox")
    ) {
        return Err("dictationTargetNotEditable".into());
    }
    let mut pid = 0;
    if AXUIElementGetPid(retained.as_ref(), &mut pid) != AX_ERROR_SUCCESS {
        return Err("dictationCaptureOwnerUnavailable".into());
    }
    let app = AXUIElementCreateApplication(pid);
    if app.is_null() {
        return Err("dictationTargetUnavailable".into());
    }
    AXUIElementSetMessagingTimeout(app, AX_MESSAGING_TIMEOUT_SECS);
    let window = copy_element_attr(app, b"AXFocusedWindow\0");
    CFRelease(app as CFTypeRef);
    let window = window.ok_or("dictationCaptureWindowUnavailable")?;
    let retained_window = SendableElement::retained(window);
    CFRelease(window as CFTypeRef);
    // A terminal's range describes scrollback, not the editable shell prompt.
    // Never use output-driven changes as a command-line caret fingerprint.
    let range = if terminal {
        None
    } else {
        copy_selected_range(retained.as_ref()).filter(|r| r.location >= 0 && r.length >= 0)
    };
    if crate::selection::current_front_app_pid() != Some(pid) {
        return Err("dictationTargetChanged".into());
    }
    Ok(FocusAnchor {
        element: retained,
        window: retained_window,
        pid,
        range,
        terminal,
    })
}

pub(crate) fn capture_dictation_target(
    selection: crate::selection::SelectionInsertionTarget,
) -> Result<DictationTarget, String> {
    let bundle = crate::selection::bundle_id_for_target(&selection);
    let terminal = bundle
        .as_deref()
        .is_some_and(super::super::is_terminal_bundle_id);
    // Terminals never enter the full-document reader. Other editors retain
    // stronger validation when their AX implementation supports it.
    if !terminal {
        if let Ok(target) = capture_strict_dictation_target(selection.clone()) {
            return Ok(DictationTarget::Strict(target));
        }
    }
    let anchor = unsafe { capture_focus_anchor(terminal)? };
    capture_focus_target(anchor, selection).map(DictationTarget::Focus)
}

/// Stop freezes a concrete control before trying richer capabilities. A failed
/// strict upgrade can never recapture a sibling editor or another window.
pub(crate) fn capture_dictation_target_at_stop(
    selection: crate::selection::SelectionInsertionTarget,
) -> Result<DictationTarget, String> {
    let terminal = crate::selection::bundle_id_for_target(&selection)
        .as_deref()
        .is_some_and(super::super::is_terminal_bundle_id);
    let anchor = unsafe { capture_focus_anchor(terminal)? };
    let captured = super::super::stop_target::capture_on_anchor(
        anchor,
        |anchor| {
            if terminal {
                return Err("voiceEditDocumentLengthUnknown".into());
            }
            let original = unsafe {
                // Read only the frozen element, fenced by its identity and privacy gate.
                canonical_focused_element(&anchor.element)?;
                let text =
                    checked_voice_edit_text(anchor.element.as_ref()).map_err(str::to_owned)?;
                let range = anchor.range
                    .filter(|range| range.location >= 0 && range.length >= 0)
                    .or_else(|| text.is_empty().then_some(CFRange { location: 0, length: 0 }))
                    .ok_or("voiceEditRangeUnavailable")?;
                if range.location < 0
                    || range.length < 0
                    || (range.location as usize)
                        .checked_add(range.length as usize)
                        .is_none_or(|end| end > text.encode_utf16().count())
                {
                    return Err("voiceEditRangeUnavailable".into());
                }
                VoiceEditTarget {
                    element: anchor.element.clone(),
                    text,
                    selection_utf16: range,
                }
            };
            capture_strict_dictation_target_from_original(selection.clone(), original)
        },
        |anchor| capture_focus_target(anchor, selection.clone()),
        |anchor| {
            if !crate::selection::selection_insertion_target_is_current(&selection) {
                return Err("dictationTargetAppChanged".into());
            }
            let (current, same) = unsafe { anchor.current()? };
            if !same {
                return Err("dictationTargetElementChanged".into());
            }
            if current != anchor.fingerprint() {
                return Err("dictationTargetRangeChanged".into());
            }
            Ok(())
        },
    )?;
    Ok(match captured {
        super::super::stop_target::BoundTarget::Strict(target) => DictationTarget::Strict(target),
        super::super::stop_target::BoundTarget::Focus(target) => DictationTarget::Focus(target),
    })
}

fn capture_focus_target(
    anchor: FocusAnchor,
    selection: crate::selection::SelectionInsertionTarget,
) -> Result<FocusTarget, String> {
    if !crate::selection::selection_insertion_target_is_current(&selection) {
        return Err("dictationTargetChanged".into());
    }
    let guard = Arc::new(super::super::dictation_guard::CommitGuard::new(
        anchor.fingerprint(),
    ));
    let stop = Arc::new(AtomicBool::new(false));
    let watch = Arc::new(DictationTargetWatch { stop: stop.clone() });
    let thread_guard = guard.clone();
    let thread_anchor = anchor.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("speak-more-focus-guard".into())
        .spawn(move || unsafe {
            // Notifications catch brief focus transitions; polling covers apps that
            // don't implement some AX notifications. Neither requires body reads.
            let context = Box::new(FocusObserver {
                anchor: thread_anchor,
                guard: thread_guard,
            });
            let app = AXUIElementCreateApplication(context.anchor.pid);
            let mut observer: AxObserverRef = std::ptr::null_mut();
            let mut names = Vec::new();
            let mut source = None;
            let runloop = CFRunLoop::get_current();
            let mode = kCFRunLoopDefaultMode;
            if !app.is_null()
                && AXObserverCreate(context.anchor.pid, focus_changed, &mut observer)
                    == AX_ERROR_SUCCESS
                && !observer.is_null()
            {
                for (element, name) in [
                    (app, &b"AXFocusedUIElementChanged\0"[..]),
                    (app, &b"AXFocusedWindowChanged\0"[..]),
                    (
                        context.anchor.element.as_ref(),
                        &b"AXSelectedTextChanged\0"[..],
                    ),
                ] {
                    if let Some(name) = cfstring_from_static(name) {
                        if AXObserverAddNotification(
                            observer,
                            element,
                            name,
                            context.as_ref() as *const FocusObserver as *mut c_void,
                        ) == AX_ERROR_SUCCESS
                        {
                            names.push((element, name));
                        } else {
                            CFRelease(name);
                        }
                    }
                }
                if !names.is_empty() {
                    let value =
                        CFRunLoopSource::wrap_under_get_rule(AXObserverGetRunLoopSource(observer));
                    runloop.add_source(&value, mode);
                    source = Some(value);
                }
            }
            let _ = ready_tx.send(());
            while !stop.load(Ordering::Acquire) {
                context.observe();
                if source.is_some() {
                    if matches!(
                        CFRunLoop::run_in_mode(mode, Duration::from_millis(30), true),
                        CFRunLoopRunResult::Finished
                    ) {
                        std::thread::sleep(Duration::from_millis(30));
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(30));
                }
            }
            if let Some(source) = source {
                runloop.remove_source(&source, mode);
            }
            for (element, name) in names {
                AXObserverRemoveNotification(observer, element, name);
                CFRelease(name);
            }
            if !app.is_null() {
                CFRelease(app as CFTypeRef);
            }
            if !observer.is_null() {
                CFRelease(observer as CFTypeRef);
            }
        })
        .map_err(|_| "dictationTargetUnobservable".to_string())?;
    // Thread/IPC startup can legitimately take longer than the old 20ms limit.
    ready_rx
        .recv_timeout(Duration::from_secs(1))
        .map_err(|_| "dictationTargetObserverTimeout".to_string())?;
    let (current, same) = unsafe { anchor.current()? };
    guard.validate(&current, same, true)?;
    Ok(FocusTarget {
        anchor,
        guard,
        watch,
    })
}

pub(crate) fn apply_dictation_target(
    target: &DictationTarget,
    text: &str,
    insert: impl FnOnce(&dyn Fn() -> bool) -> crate::types::InsertStatus,
) -> Result<crate::types::InsertStatus, String> {
    match target {
        DictationTarget::Strict(target) => apply_strict_dictation_target(target, text, insert),
        DictationTarget::Focus(target) => {
            let (current, same) = unsafe { target.anchor.current()? };
            target.guard.claim(&current, same, true)?;
            let still_current = || unsafe {
                target.anchor.current().ok().is_some_and(|(current, same)| {
                    target.guard.validate(&current, same, true).is_ok()
                })
            };
            let result = insert(&still_current);
            target.watch.stop.store(true, Ordering::Release);
            // No document readback is permitted here. PasteSent is accurate;
            // claiming Inserted would invent delivery confirmation.
            Ok(result)
        }
    }
}

struct FocusObserver {
    anchor: FocusAnchor,
    guard: Arc<super::super::dictation_guard::CommitGuard>,
}
impl FocusObserver {
    unsafe fn observe(&self) {
        match self.anchor.current() {
            Ok((current, same)) => self.guard.observe(&current, same, true),
            Err(_) => self.guard.invalidate(),
        }
    }
}
unsafe extern "C" fn focus_changed(
    _: AxObserverRef,
    _: AxUiElementRef,
    _: CFStringRef,
    context: *mut c_void,
) {
    if let Some(context) = (context as *const FocusObserver).as_ref() {
        context.observe();
    }
}
