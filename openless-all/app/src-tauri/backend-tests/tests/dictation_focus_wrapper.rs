#[path = "../../src/host_document/dictation_guard.rs"]
mod dictation_guard;
#[path = "../../src/host_document/focus_path.rs"]
mod focus_path;
use dictation_guard::{CommitGuard, Fingerprint};
fn original() -> Fingerprint {
    Fingerprint {
        pid: 42,
        text: "fixture draft".into(),
        selection: (13, 0),
    }
}
fn wrapper(original_focused: bool) -> bool {
    focus_path::reported_focus_wraps_original(
        &1,
        &3,
        original_focused,
        |node| if *node == 1 { Some(3) } else { None },
        |a, b| a == b,
    )
}
#[test]
fn wrapper_normalization_keeps_all_commit_protections() {
    assert!(CommitGuard::new(original())
        .claim(&original(), wrapper(true), true)
        .is_ok());
    for (fingerprint, same, safe) in [
        (
            Fingerprint {
                text: "changed fixture".into(),
                ..original()
            },
            wrapper(true),
            true,
        ),
        (
            Fingerprint {
                selection: (1, 0),
                ..original()
            },
            wrapper(true),
            true,
        ),
        (
            Fingerprint {
                pid: 43,
                ..original()
            },
            wrapper(true),
            true,
        ),
        (original(), wrapper(false), true),
        (original(), wrapper(true), false),
    ] {
        assert!(CommitGuard::new(original())
            .claim(&fingerprint, same, safe)
            .is_err());
    }
}
#[test]
fn real_focus_change_is_sticky_even_if_original_returns_inside_a_wrapper() {
    let guard = CommitGuard::new(original());
    guard.observe(&original(), false, true);
    assert!(guard.claim(&original(), wrapper(true), true).is_err());
    assert!(guard.claim(&original(), wrapper(true), true).is_err());
}
