use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    pub pid: i32,
    pub text: String,
    pub selection: (isize, isize),
}
pub(crate) struct CommitGuard {
    baseline: Fingerprint,
    dirty: AtomicBool,
    first_failure: Mutex<Option<&'static str>>,
    committed: AtomicBool,
}
impl CommitGuard {
    pub fn new(baseline: Fingerprint) -> Self {
        Self {
            baseline,
            dirty: AtomicBool::new(false),
            first_failure: Mutex::new(None),
            committed: AtomicBool::new(false),
        }
    }
    pub fn invalidate(&self) {
        self.invalidate_with_reason("dictationTargetInvalidated");
    }
    /// Callers supply fixed codes only, never host text or native error messages.
    pub fn invalidate_with_reason(&self, reason: &'static str) {
        self.first_failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(reason);
        self.dirty.store(true, Ordering::Release);
    }
    /// Read only a previously observed sticky failure; never claims a commit
    /// or compares document values.
    pub fn rejection_cause(&self) -> Option<&'static str> {
        self.dirty.load(Ordering::Acquire).then(|| {
            self.first_failure
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .unwrap_or("dictationTargetInvalidated")
        })
    }
    /// AX notifications can repeat without a document mutation. Only invalidate
    /// after checking the actual target; a real change remains sticky if reverted.
    pub fn observe(&self, current: &Fingerprint, same_element: bool, safe: bool) {
        if let Some(reason) = self.validation_failure(current, same_element, safe) {
            self.invalidate_with_reason(reason);
        }
    }
    /// Fixed diagnostic codes only; never return the compared document values.
    pub fn validation_failure(
        &self,
        current: &Fingerprint,
        same_element: bool,
        safe: bool,
    ) -> Option<&'static str> {
        if !safe {
            Some("dictationTargetUnsafe")
        } else if !same_element {
            Some("dictationTargetElementChanged")
        } else if let Some(reason) = self.rejection_cause() {
            Some(reason)
        } else if current.pid != self.baseline.pid {
            Some("dictationTargetProcessChanged")
        } else if current.text != self.baseline.text {
            Some("dictationTargetTextChanged")
        } else if current.selection != self.baseline.selection {
            Some("dictationTargetRangeChanged")
        } else {
            None
        }
    }
    pub fn validate(
        &self,
        current: &Fingerprint,
        same_element: bool,
        safe: bool,
    ) -> Result<(), String> {
        if let Some(reason) = self.validation_failure(current, same_element, safe) {
            return Err(reason.into());
        }
        Ok(())
    }
    pub fn claim(
        &self,
        current: &Fingerprint,
        same_element: bool,
        safe: bool,
    ) -> Result<(), String> {
        self.committed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "dictationAlreadyCommitted".to_string())?;
        self.validate(current, same_element, safe)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn original() -> Fingerprint {
        Fingerprint {
            pid: 42,
            text: "draft".into(),
            selection: (5, 0),
        }
    }
    #[test]
    fn repeated_ax_notifications_do_not_block_a_long_unchanged_dictation() {
        let guard = CommitGuard::new(original());
        for _ in 0..6000 {
            guard.observe(&original(), true, true);
        }
        assert!(guard.claim(&original(), true, true).is_ok());
    }
    #[test]
    fn real_edit_then_revert_still_blocks_commit() {
        let guard = CommitGuard::new(original());
        guard.observe(
            &Fingerprint {
                text: "edited".into(),
                ..original()
            },
            true,
            true,
        );
        guard.observe(&original(), true, true);
        assert!(guard.claim(&original(), true, true).is_err());
    }
    #[test]
    fn mutations_in_same_field_and_selection_are_rejected() {
        for changed in [
            Fingerprint {
                text: "draft changed".into(),
                ..original()
            },
            Fingerprint {
                selection: (2, 0),
                ..original()
            },
            Fingerprint {
                selection: (1, 3),
                ..original()
            },
            Fingerprint {
                pid: 99,
                ..original()
            },
        ] {
            assert!(CommitGuard::new(original())
                .claim(&changed, true, true)
                .is_err());
        }
    }
    #[test]
    fn rejection_diagnostics_distinguish_causes_without_returning_document_text() {
        let guard = CommitGuard::new(original());
        assert_eq!(guard.validation_failure(&original(), true, true), None);
        assert_eq!(
            guard.validation_failure(&original(), false, true),
            Some("dictationTargetElementChanged")
        );
        assert_eq!(
            guard.validation_failure(
                &Fingerprint {
                    pid: 99,
                    ..original()
                },
                true,
                true
            ),
            Some("dictationTargetProcessChanged")
        );
        assert_eq!(
            guard.validation_failure(
                &Fingerprint {
                    text: "PRIVATE DOCUMENT".into(),
                    ..original()
                },
                true,
                true
            ),
            Some("dictationTargetTextChanged")
        );
        assert_eq!(
            guard.validation_failure(
                &Fingerprint {
                    selection: (0, 0),
                    ..original()
                },
                true,
                true
            ),
            Some("dictationTargetRangeChanged")
        );
        assert_eq!(
            guard.validation_failure(&original(), true, false),
            Some("dictationTargetUnsafe")
        );
        guard.invalidate();
        assert_eq!(
            guard.validation_failure(&original(), true, true),
            Some("dictationTargetInvalidated")
        );
    }
    #[test]
    fn lost_focus_secure_unreadable_and_observed_reverted_edits_are_rejected() {
        assert!(CommitGuard::new(original())
            .claim(&original(), false, true)
            .is_err());
        assert!(CommitGuard::new(original())
            .claim(&original(), true, false)
            .is_err());
        let guard = CommitGuard::new(original());
        guard.invalidate();
        assert!(guard.claim(&original(), true, true).is_err());
        let failed = CommitGuard::new(original());
        assert!(failed.claim(&original(), false, true).is_err());
        assert!(failed.claim(&original(), true, true).is_err());
    }
    #[test]
    fn simultaneous_finish_attempts_acquire_only_one_commit() {
        let guard = std::sync::Arc::new(CommitGuard::new(original()));
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let guard = std::sync::Arc::clone(&guard);
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    guard.claim(&original(), true, true).is_ok()
                })
            })
            .collect();
        assert_eq!(
            threads
                .into_iter()
                .map(|thread| usize::from(thread.join().unwrap()))
                .sum::<usize>(),
            1
        );
    }
    #[test]
    fn one_target_has_only_one_insertion_attempt_even_after_failure() {
        let guard = CommitGuard::new(original());
        assert!(guard.claim(&original(), true, true).is_ok());
        assert!(guard.claim(&original(), true, true).is_err());
        let failed = CommitGuard::new(original());
        assert!(failed.claim(&original(), false, true).is_err());
        assert!(failed.claim(&original(), true, true).is_err());
    }
}

/// AX offsets use UTF-16; reject a split surrogate or an invalid range.
pub(crate) fn expected_text(
    text: &str,
    selection: (isize, isize),
    inserted: &str,
) -> Option<String> {
    let (location, length) = selection;
    if location < 0 || length < 0 {
        return None;
    }
    let original: Vec<u16> = text.encode_utf16().collect();
    let start = location as usize;
    let end = start.checked_add(length as usize)?;
    if end > original.len() {
        return None;
    }
    let mut output = original[..start].to_vec();
    output.extend(inserted.encode_utf16());
    output.extend_from_slice(&original[end..]);
    String::from_utf16(&output).ok()
}
#[cfg(test)]
mod text_tests {
    use super::*;
    #[test]
    fn expected_readback_inserts_at_caret_or_replaces_exact_utf16_selection() {
        assert_eq!(expected_text("a😀b", (1, 2), "字"), Some("a字b".into()));
        assert_eq!(expected_text("draft", (2, 0), "X"), Some("drXaft".into()));
        assert_eq!(expected_text("😀", (1, 0), "X"), None);
    }
}

#[cfg(test)]
mod diagnostic_regressions {
    use super::*;
    fn baseline() -> Fingerprint {
        Fingerprint {
            pid: 7,
            text: "private fixture".into(),
            selection: (3, 0),
        }
    }
    #[test]
    fn reading_startup_rejection_does_not_consume_the_commit_claim() {
        let guard = CommitGuard::new(baseline());
        assert_eq!(guard.rejection_cause(), None);
        assert_eq!(guard.rejection_cause(), None);
        assert!(guard.claim(&baseline(), true, true).is_ok());
        assert_eq!(
            guard.claim(&baseline(), true, true).unwrap_err(),
            "dictationAlreadyCommitted"
        );
    }
    #[test]
    fn startup_rejection_query_preserves_the_first_sticky_cause() {
        let guard = CommitGuard::new(baseline());
        guard.invalidate_with_reason("dictationTargetWindowChanged");
        assert_eq!(
            guard.rejection_cause(),
            Some("dictationTargetWindowChanged")
        );
        guard.invalidate_with_reason("dictationTargetAppChanged");
        assert_eq!(
            guard.rejection_cause(),
            Some("dictationTargetWindowChanged")
        );
        assert_eq!(
            guard.claim(&baseline(), true, true).unwrap_err(),
            "dictationTargetWindowChanged"
        );
    }
    #[test]
    fn commit_error_preserves_the_specific_rejection_cause() {
        for (current, same, safe, reason) in [
            (baseline(), false, true, "dictationTargetElementChanged"),
            (
                Fingerprint {
                    pid: 8,
                    ..baseline()
                },
                true,
                true,
                "dictationTargetProcessChanged",
            ),
            (
                Fingerprint {
                    text: "other private fixture".into(),
                    ..baseline()
                },
                true,
                true,
                "dictationTargetTextChanged",
            ),
            (
                Fingerprint {
                    selection: (4, 0),
                    ..baseline()
                },
                true,
                true,
                "dictationTargetRangeChanged",
            ),
            (baseline(), true, false, "dictationTargetUnsafe"),
        ] {
            let guard = CommitGuard::new(baseline());
            assert_eq!(guard.claim(&current, same, safe).unwrap_err(), reason);
        }
    }
    #[test]
    fn observed_then_reverted_change_keeps_its_first_cause() {
        let guard = CommitGuard::new(baseline());
        guard.observe(
            &Fingerprint {
                selection: (4, 0),
                ..baseline()
            },
            true,
            true,
        );
        guard.observe(
            &Fingerprint {
                text: "later private fixture".into(),
                ..baseline()
            },
            true,
            true,
        );
        guard.observe(&baseline(), true, true);
        assert_eq!(
            guard.claim(&baseline(), true, true).unwrap_err(),
            "dictationTargetRangeChanged"
        );
    }
}
