//! Short-lived, bounded, single-use delivery receipts keyed by dictation session.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
pub(crate) const RECEIPT_TTL: Duration = Duration::from_secs(3);
/// An existing bound control owns the read. Losing its validation must never
/// redirect observation to whichever unrelated control happens to be focused.
pub(crate) fn capture_learning_anchor<S, T>(
    bound: Option<&S>,
    refresh_bound: impl FnOnce(&S) -> Option<T>,
    capture_unbound: impl FnOnce() -> Option<T>,
) -> Option<T> {
    match bound {
        Some(original) => refresh_bound(original),
        None => capture_unbound(),
    }
}
pub(crate) struct DeliveryReceipts<K, T> {
    entries: VecDeque<(K, Instant, T)>,
}
impl<K: PartialEq, T> Default for DeliveryReceipts<K, T> {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
        }
    }
}
impl<K: PartialEq, T> DeliveryReceipts<K, T> {
    pub fn prune(&mut self, now: Instant) {
        self.entries
            .retain(|(_, created, _)| now.saturating_duration_since(*created) < RECEIPT_TTL);
    }
    pub fn insert(&mut self, key: K, value: T, now: Instant) {
        self.prune(now);
        self.entries.retain(|(existing, _, _)| *existing != key);
        if self.entries.len() >= 2 {
            self.entries.pop_front();
        }
        self.entries.push_back((key, now, value));
    }
    pub fn take(&mut self, key: &K, now: Instant) -> Option<T> {
        self.prune(now);
        let i = self.entries.iter().position(|(k, _, _)| k == key)?;
        self.entries.remove(i).map(|(_, _, value)| value)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_learning_uses_original_control_even_if_focus_capture_is_unavailable() {
        assert_eq!(capture_learning_anchor(Some(&42), |original| Some(*original),
            || panic!("must not recapture wrapper or sibling")), Some(42));
    }
    #[test]
    fn invalid_original_never_falls_back_to_another_focused_control() {
        assert_eq!(capture_learning_anchor(Some(&42), |_| None::<i32>,
            || panic!("must not observe a replacement editor")), None);
    }
    #[test]
    fn unbound_capture_still_uses_its_own_privacy_gated_path() {
        assert_eq!(capture_learning_anchor(None::<&i32>, |_| panic!("no original"),
            || Some(7)), Some(7));
    }
    #[test]
    fn receipts_cannot_cross_sessions_or_be_consumed_twice() {
        let now = Instant::now();
        let mut receipts = DeliveryReceipts::default();
        receipts.insert(1, "first control", now);
        assert!(receipts.take(&2, now).is_none());
        assert_eq!(receipts.take(&1, now), Some("first control"));
        assert!(receipts.take(&1, now).is_none());
    }
    #[test]
    fn expiry_and_capacity_release_old_receipts() {
        let now = Instant::now();
        let mut receipts = DeliveryReceipts::default();
        receipts.insert(1, "old", now);
        receipts.insert(2, "middle", now);
        receipts.insert(3, "new", now);
        assert!(receipts.take(&1, now).is_none());
        assert!(receipts.take(&2, now + RECEIPT_TTL).is_none());
        assert!(receipts.entries.is_empty());
    }
}
