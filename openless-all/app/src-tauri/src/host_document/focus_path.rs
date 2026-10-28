//! Bounded metadata-only focus canonicalization. Never identifies controls by text.
pub(crate) fn reported_focus_wraps_original<N: Clone>(
    original: &N,
    reported: &N,
    original_is_focused: bool,
    mut parent: impl FnMut(&N) -> Option<N>,
    same: impl Fn(&N, &N) -> bool,
) -> bool {
    if !original_is_focused {
        return false;
    }
    let mut current = original.clone();
    let mut visited = vec![current.clone()];
    for _ in 0..8 {
        let Some(next) = parent(&current) else {
            return false;
        };
        if visited.iter().any(|node| same(node, &next)) {
            return false;
        }
        if same(&next, reported) {
            return true;
        }
        visited.push(next.clone());
        current = next;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wraps(original: u8, reported: u8, focused: bool) -> bool {
        reported_focus_wraps_original(
            &original,
            &reported,
            focused,
            |n| match n {
                1 | 2 => Some(3),
                3 => Some(4),
                _ => None,
            },
            |a, b| a == b,
        )
    }
    #[test]
    fn live_focused_editor_can_be_reported_as_its_wrapper() {
        assert!(wraps(1, 3, true));
        assert!(wraps(1, 4, true));
    }
    #[test]
    fn another_editor_is_never_equivalent_even_with_identical_empty_text() {
        assert!(!wraps(1, 2, true));
        assert!(!wraps(1, 3, false));
        assert!(!wraps(1, 9, true));
    }
    #[test]
    fn broken_cyclic_and_excessively_deep_paths_fail_closed() {
        assert!(!reported_focus_wraps_original(
            &1,
            &9,
            true,
            |_| None,
            |a, b| a == b
        ));
        assert!(!reported_focus_wraps_original(
            &1,
            &9,
            true,
            |n| Some(if *n == 1 { 2 } else { 1 }),
            |a, b| a == b
        ));
        assert!(!reported_focus_wraps_original(
            &0,
            &20,
            true,
            |n| Some(n + 1),
            |a, b| a == b
        ));
    }
}
