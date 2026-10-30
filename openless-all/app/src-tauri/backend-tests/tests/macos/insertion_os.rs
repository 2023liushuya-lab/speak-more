use super::*;
use std::{
    ffi::c_void,
    sync::{atomic::AtomicBool, Arc},
    time::Duration,
};
type AxUiElementRef = *mut c_void;
type AxObserverRef = *mut c_void;
type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
const AX_ERROR_SUCCESS: i32 = 0;
const AX_MESSAGING_TIMEOUT_SECS: f32 = 0.2;
const kCFRunLoopDefaultMode: usize = 0;
#[derive(Clone, Copy)]
struct CFRange {
    location: isize,
    length: isize,
}
#[derive(Clone)]
struct SendableElement(usize);
impl SendableElement {
    unsafe fn retained(p: AxUiElementRef) -> Self {
        Self(p as usize)
    }
    fn as_ref(&self) -> AxUiElementRef {
        self.0 as AxUiElementRef
    }
}
#[derive(Clone)]
pub struct StrictDictationTarget {
    guard: Arc<dictation_guard::CommitGuard>,
    original: VoiceEditTarget,
}
#[derive(Clone)]
struct VoiceEditTarget {
    element: SendableElement,
    text: String,
    selection_utf16: CFRange,
}
struct DictationTargetWatch {
    stop: Arc<AtomicBool>,
}
impl Drop for DictationTargetWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
enum GatedElement {
    Ready(AxUiElementRef),
    Blocked(BlockReason),
    Unavailable(&'static str),
}
fn voice_edit_gate() -> GateInputs {
    let s = OS.lock().unwrap();
    GateInputs {
        bundle_id: Some(s.bundle.into()),
        secure_input: s.secure,
        role: Some(s.role.into()),
        ..Default::default()
    }
}
unsafe fn focused_insertion_element(g: GateInputs) -> GatedElement {
    match evaluate_insertion_gate(&g) {
        Some(r) => GatedElement::Blocked(r),
        None => GatedElement::Ready(OS.lock().unwrap().element as AxUiElementRef),
    }
}
unsafe fn copy_string_attr(_: AxUiElementRef, _: &[u8]) -> Option<String> {
    Some(OS.lock().unwrap().role.into())
}
unsafe fn AXUIElementGetPid(_: AxUiElementRef, p: &mut i32) -> i32 {
    *p = OS.lock().unwrap().pid;
    0
}
unsafe fn AXUIElementCreateApplication(_: i32) -> AxUiElementRef {
    100usize as AxUiElementRef
}
unsafe fn AXUIElementSetMessagingTimeout(_: AxUiElementRef, _: f32) {}
unsafe fn copy_element_attr(_: AxUiElementRef, _: &[u8]) -> Option<AxUiElementRef> {
    Some(OS.lock().unwrap().window as AxUiElementRef)
}
unsafe fn copy_selected_range(_: AxUiElementRef) -> Option<CFRange> {
    OS.lock()
        .unwrap()
        .range
        .map(|(location, length)| CFRange { location, length })
}
unsafe fn CFRelease(_: CFTypeRef) {}
unsafe fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8 {
    u8::from(a == b)
}
// Simulate an app with zero AX notification support. Polling must suffice.
unsafe fn AXObserverCreate(
    _: i32,
    _: unsafe extern "C" fn(AxObserverRef, AxUiElementRef, CFStringRef, *mut c_void),
    _: &mut AxObserverRef,
) -> i32 {
    -25204
}
unsafe fn AXObserverAddNotification(
    _: AxObserverRef,
    _: AxUiElementRef,
    _: CFStringRef,
    _: *mut c_void,
) -> i32 {
    -25204
}
unsafe fn AXObserverRemoveNotification(_: AxObserverRef, _: AxUiElementRef, _: CFStringRef) {}
unsafe fn AXObserverGetRunLoopSource(_: AxObserverRef) -> usize {
    0
}
unsafe fn cfstring_from_static(_: &[u8]) -> Option<CFStringRef> {
    None
}
struct CFRunLoopSource;
impl CFRunLoopSource {
    fn wrap_under_get_rule(_: usize) -> Self {
        Self
    }
}
enum CFRunLoopRunResult {
    Finished,
}
struct CFRunLoop;
impl CFRunLoop {
    fn get_current() -> Self {
        Self
    }
    fn add_source(&self, _: &CFRunLoopSource, _: usize) {}
    fn remove_source(&self, _: &CFRunLoopSource, _: usize) {}
    fn run_in_mode(_: usize, d: Duration, _: bool) -> CFRunLoopRunResult {
        std::thread::sleep(d);
        CFRunLoopRunResult::Finished
    }
}
fn capture_strict_dictation_target(
    _: selection::SelectionInsertionTarget,
) -> Result<StrictDictationTarget, String> {
    STRICT_READS.fetch_add(1, Ordering::SeqCst);
    Err("voiceEditDocumentLengthUnknown".into())
}
unsafe fn canonical_focused_element(original: &SendableElement) -> Result<SendableElement, String> {
    let GatedElement::Ready(current) = focused_insertion_element(voice_edit_gate()) else {
        return Err("dictationTargetUnavailable".into());
    };
    if current != original.as_ref() {
        return Err("dictationTargetElementChanged".into());
    }
    Ok(original.clone())
}
unsafe fn checked_voice_edit_text(_: AxUiElementRef) -> Result<String, &'static str> {
    STRICT_READS.fetch_add(1, Ordering::SeqCst);
    // This harness models an incomplete AX control. A strict read can also
    // expose a focus transition, exactly as a real synchronous AX call can.
    let next = FOCUS_CHANGE_ON_BODY_READ.swap(0, Ordering::SeqCst);
    if next != 0 {
        OS.lock().unwrap().element = next;
    }
    Err("voiceEditDocumentLengthUnknown")
}
fn capture_strict_dictation_target_from_original(
    _: selection::SelectionInsertionTarget,
    _: VoiceEditTarget,
) -> Result<StrictDictationTarget, String> {
    unreachable!("the fixture's unsupported document read cannot produce a strict baseline")
}
fn apply_strict_dictation_target(
    _: &StrictDictationTarget,
    _: &str,
    _: impl FnOnce(&dyn Fn() -> bool) -> types::InsertStatus,
) -> Result<types::InsertStatus, String> {
    unreachable!()
}
#[path = "../../../src/host_document/macos/insertion_target.rs"]
pub mod insertion_target;
