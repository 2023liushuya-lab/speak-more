#[path = "../../src/host_document/privacy_gate.rs"]
mod privacy_gate;
use privacy_gate::*;

#[test]
fn terminal_accepts_insertion_without_permitting_content_reads() {
    for bundle in [
        "com.apple.Terminal",
        "com.googlecode.iterm2",
        "com.mitchellh.ghostty",
    ] {
        let gate = GateInputs {
            bundle_id: Some(bundle.into()),
            role: Some("AXTextArea".into()),
            ..Default::default()
        };
        assert_eq!(evaluate_gate(&gate), Some(BlockReason::BlockedApp));
        assert_eq!(evaluate_insertion_gate(&gate), None);
    }
}

#[test]
fn insertion_still_blocks_passwords_sensitive_apps_and_secure_input() {
    for bundle in [
        "com.apple.Terminal",
        "com.openai.codex",
        "com.apple.TextEdit",
    ] {
        let gate = GateInputs {
            bundle_id: Some(bundle.into()),
            secure_input: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate_insertion_gate(&gate),
            Some(BlockReason::SecureInput)
        );
        for role in ["AXSecureTextField", "axsecuretextfield"] {
            let gate = GateInputs {
                bundle_id: Some(bundle.into()),
                role: Some(role.into()),
                ..Default::default()
            };
            assert_eq!(
                evaluate_insertion_gate(&gate),
                Some(BlockReason::SecureTextField)
            );
        }
        let gate = GateInputs {
            bundle_id: Some(bundle.into()),
            subrole: Some("AXSecureTextField".into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_insertion_gate(&gate),
            Some(BlockReason::SecureTextField)
        );
    }
    for bundle in [
        "com.1password.1password",
        "com.apple.keychainaccess",
        "com.bitwarden.desktop",
        "com.apple.Passwords",
    ] {
        let gate = GateInputs {
            bundle_id: Some(bundle.into()),
            ..Default::default()
        };
        assert_eq!(
            evaluate_insertion_gate(&gate),
            Some(BlockReason::BlockedApp)
        );
        assert_eq!(evaluate_gate(&gate), Some(BlockReason::BlockedApp));
    }
}

#[path = "../../src/host_document/dictation_guard.rs"]
mod dictation_guard;
use dictation_guard::{CommitGuard, Fingerprint};

#[test]
fn content_free_insertion_guards_still_reject_focus_process_and_caret_changes() {
    let baseline = Fingerprint {
        pid: 42,
        text: String::new(),
        selection: (-1, 0),
    };
    assert!(CommitGuard::new(baseline.clone())
        .claim(&baseline, true, true)
        .is_ok());
    assert!(CommitGuard::new(baseline.clone())
        .claim(&baseline, false, true)
        .is_err());
    assert!(CommitGuard::new(baseline.clone())
        .claim(
            &Fingerprint {
                pid: 43,
                ..baseline.clone()
            },
            true,
            true
        )
        .is_err());
    assert!(CommitGuard::new(baseline.clone())
        .claim(&baseline, true, false)
        .is_err());
    let guard = CommitGuard::new(baseline.clone());
    guard.observe(&baseline, false, true);
    assert!(
        guard.claim(&baseline, true, true).is_err(),
        "returning to the original target must not undo invalidation"
    );
    let caret = Fingerprint {
        selection: (10, 0),
        ..baseline
    };
    assert!(CommitGuard::new(caret.clone())
        .claim(
            &Fingerprint {
                selection: (11, 0),
                ..caret
            },
            true,
            true
        )
        .is_err());
}
