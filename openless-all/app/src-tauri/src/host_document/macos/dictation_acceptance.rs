//! Opt-in native acceptance against one explicitly named disposable TextEdit file.
//! Never opens/activates apps, reads other windows, or accesses service credentials.
use super::*;

fn owned_document() {
    assert_eq!(
        crate::selection::current_front_app_parts().1.as_deref(),
        Some("com.apple.TextEdit"),
        "TextEdit must already be foreground"
    );
    let path =
        std::env::var("SPEAK_MORE_TEST_DOCUMENT").expect("explicit disposable document required");
    let path = std::path::Path::new(&path);
    assert!(path.is_absolute() && path.file_name().is_some_and(|name| name == "对照验收.txt"));
    unsafe {
        assert!(
            matches!(
                crate::permissions::check_accessibility(),
                crate::permissions::PermissionStatus::Granted
            ),
            "native acceptance executable has no accessibility permission"
        );
        use objc2::{
            msg_send,
            runtime::{AnyClass, AnyObject},
        };
        let class = AnyClass::get("NSWorkspace").unwrap();
        let workspace: *mut AnyObject = msg_send![class, sharedWorkspace];
        let front: *mut AnyObject = msg_send![workspace, frontmostApplication];
        assert!(!front.is_null());
        let pid: i32 = msg_send![front, processIdentifier];
        let app = AXUIElementCreateApplication(pid);
        AXUIElementSetMessagingTimeout(app, AX_MESSAGING_TIMEOUT_SECS);
        let window =
            copy_element_attr(app, b"AXFocusedWindow\0").expect("focused window unavailable");
        CFRelease(app as CFTypeRef);
        let title = copy_string_attr(window, b"AXTitle\0");
        let document = copy_string_attr(window, b"AXDocument\0");
        CFRelease(window as CFTypeRef);
        assert_eq!(
            title.as_deref(),
            Some("对照验收.txt"),
            "refusing non-test window"
        );
        let document = url::Url::parse(document.as_deref().expect("document URL unavailable"))
            .expect("invalid document URL");
        assert_eq!(
            document.to_file_path().unwrap().canonicalize().unwrap(),
            path.canonicalize().unwrap(),
            "refusing different document path"
        );
        // Metadata guard only. The production capture below must independently
        // resolve and validate the focused editor; do not substitute a fixture.
    }
}

pub(crate) fn run_long_dictation_target_and_real_paste() {
    owned_document();
    let seconds: u64 = std::env::var("SPEAK_MORE_TEST_WAIT_SECONDS")
        .unwrap_or_else(|_| "125".into())
        .parse()
        .unwrap();
    assert!((1..=180).contains(&seconds));
    let target = capture_strict_dictation_target(crate::selection::capture_selection_insertion_target())
        .expect("native target capture failed");
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(seconds) {
        let (current, same) = current_dictation_fingerprint(&target.original)
            .expect("target unavailable; acceptance stopped");
        assert_eq!(
            target.guard.validation_failure(&current, same, true),
            None,
            "target changed; acceptance stopped"
        );
        // This entry also runs on the debug application's main thread, so
        // service AppKit workspace notifications rather than caching focus.
        CFRunLoop::run_in_mode(
            unsafe { kCFRunLoopDefaultMode },
            Duration::from_millis(100),
            false,
        );
    }
    owned_document();
    let fixture = std::env::var("SPEAK_MORE_TEST_RESULT_FILE")
        .expect("explicit generated text fixture required");
    let text = std::fs::read_to_string(fixture).unwrap();
    assert!(!text.trim().is_empty() && text.len() < 20_000);
    let status = apply_strict_dictation_target(&target, &text, |current| {
        crate::insertion::TextInserter::new().insert_guarded(
            &text,
            true,
            crate::types::PasteShortcut::CtrlV,
            current,
        )
    })
    .expect("native apply failed");
    assert!(matches!(
        status,
        crate::types::InsertStatus::Inserted | crate::types::InsertStatus::PasteSent
    ));
    let expected = super::super::dictation_guard::expected_text(
        &target.original.text,
        (
            target.original.selection_utf16.location,
            target.original.selection_utf16.length,
        ),
        &text,
    )
    .unwrap();
    let until = Instant::now();
    loop {
        owned_document();
        let (current, same) = current_dictation_fingerprint(&target.original)
            .expect("target unavailable during readback");
        if same && current.text == expected {
            break;
        }
        assert!(
            until.elapsed() < Duration::from_secs(3),
            "paste not confirmed in owned document"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        apply_strict_dictation_target(&target, &text, |_| panic!("duplicate paste attempted")).is_err()
    );
    println!("PASS native target survived {seconds}s; actual paste readback and duplicate protection confirmed");
}

#[test]
#[ignore = "requires the explicitly named disposable TextEdit document foreground"]
fn native_edit_then_revert_still_blocks_paste() {
    owned_document();
    let target = capture_strict_dictation_target(crate::selection::capture_selection_insertion_target())
        .expect("native target capture failed");
    let changed = format!("{}验收中的手动编辑", target.original.text);
    unsafe {
        let value = std::ffi::CString::new(changed).unwrap();
        let text =
            CFStringCreateWithCString(std::ptr::null(), value.as_ptr(), K_CF_STRING_ENCODING_UTF8);
        let attribute = cfstring_from_static(b"AXValue\0").unwrap();
        let result =
            AXUIElementSetAttributeValue(target.original.element.as_ref(), attribute, text);
        CFRelease(attribute);
        CFRelease(text);
        assert_eq!(result, AX_ERROR_SUCCESS);
    }
    let started = Instant::now();
    while target
        .guard
        .validation_failure(
            &dictation_fingerprint(&target.original).unwrap(),
            true,
            true,
        )
        .is_none()
    {
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "real edit was not observed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    owned_document();
    unsafe {
        let value = std::ffi::CString::new(target.original.text.clone()).unwrap();
        let text =
            CFStringCreateWithCString(std::ptr::null(), value.as_ptr(), K_CF_STRING_ENCODING_UTF8);
        let attribute = cfstring_from_static(b"AXValue\0").unwrap();
        let result =
            AXUIElementSetAttributeValue(target.original.element.as_ref(), attribute, text);
        CFRelease(attribute);
        CFRelease(text);
        assert_eq!(result, AX_ERROR_SUCCESS);
    }
    assert!(
        apply_strict_dictation_target(&target, "must never paste", |_| panic!(
            "paste attempted after a real edit"
        ))
        .is_err()
    );
    println!("PASS native edit and revert invalidated the target; paste was never attempted");
}

// The paste acceptance runs through the debug executable main thread.
// libtest worker threads do not service NSWorkspace foreground notifications.
