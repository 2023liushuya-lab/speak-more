pub fn can_restore(
    current_text: Option<&str>,
    inserted: &str,
    expected_generation: Option<i64>,
    current_generation: Option<i64>,
    requires_generation: bool,
) -> bool {
    current_text == Some(inserted)
        && (!requires_generation
            || matches!((expected_generation,current_generation),(Some(expected),Some(current)) if expected==current))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_copy_of_identical_text_changes_generation_and_must_not_be_overwritten() {
        assert!(!can_restore(Some("same"), "same", Some(10), Some(11), true));
    }
    #[test]
    fn missing_native_generation_fails_closed() {
        assert!(!can_restore(Some("same"), "same", None, None, true));
    }
    #[test]
    fn our_unchanged_clipboard_can_restore_but_other_text_cannot() {
        assert!(can_restore(Some("same"), "same", Some(10), Some(10), true));
        assert!(!can_restore(Some("new"), "same", Some(10), Some(10), true));
    }
    #[test]
    fn other_platforms_retain_existing_text_only_policy() {
        assert!(can_restore(Some("same"), "same", None, None, false));
    }
}
pub fn can_reuse_original(previous: Option<i64>, batch: Option<i64>, required: bool) -> bool {
    !required
        || matches!((previous,batch),(Some(before),Some(previous_write)) if before==previous_write)
}
#[cfg(test)]
mod batch_tests {
    use super::*;
    #[test]
    fn user_copy_between_two_pastes_starts_a_new_original_clipboard_batch() {
        assert!(!can_reuse_original(Some(12), Some(10), true));
        assert!(can_reuse_original(Some(10), Some(10), true));
        assert!(!can_reuse_original(None, None, true));
        assert!(can_reuse_original(None, None, false));
    }
}
