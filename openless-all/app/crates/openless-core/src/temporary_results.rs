//! Session-only recovery when history is disabled. Never serialized to disk.
use crate::{DictationSession, HistoryInsertStatus};
#[derive(Default)]
pub struct TemporaryResults {
    pending: Vec<DictationSession>,
    last_success: Option<DictationSession>,
}
impl TemporaryResults {
    pub fn full(&self) -> bool {
        self.pending.iter().filter(|session|
            !session.final_text.trim().is_empty() || !session.raw_transcript.trim().is_empty()).count() >= 3
    }
    /// True means the result is retained. Empty results and a new pending
    /// result beyond capacity are refused, so callers cannot report false success.
    pub fn keep(&mut self, session: DictationSession) -> bool {
        if session.final_text.trim().is_empty() && session.raw_transcript.trim().is_empty()
            && !matches!(session.error_code.as_deref(), Some("transcribeFailed" | "emptyTranscript")) {
            return false;
        }
        if session.insert_status == HistoryInsertStatus::Inserted && session.error_code.is_none() {
            self.pending.retain(|existing| existing.id != session.id);
            self.last_success = Some(session);
            return true;
        }
        if let Some(existing) = self
            .pending
            .iter_mut()
            .find(|existing| existing.id == session.id)
        {
            *existing = session.clone();
        } else {
            if self.full() {
                return false;
            }
            // Empty ASR-failure cards describe a bounded recovery source, not
            // text awaiting copying. They must never block later recording or
            // grow forever after that source expires.
            if self.pending.len() >= 3 {
                if let Some(index) = self.pending.iter().position(|entry|
                    entry.final_text.trim().is_empty() && entry.raw_transcript.trim().is_empty()) {
                    self.pending.remove(index);
                } else { return false; }
            }
            self.pending.push(session.clone());
        }
        if self
            .last_success
            .as_ref()
            .is_some_and(|existing| existing.id == session.id)
        {
            self.last_success = None;
        }
        true
    }
    pub fn list(&self) -> Vec<DictationSession> {
        self.pending
            .iter()
            .chain(self.last_success.iter())
            .cloned()
            .collect()
    }
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
    pub fn dismiss(&mut self, id: &str) {
        self.pending.retain(|s| s.id != id);
        if self.last_success.as_ref().is_some_and(|s| s.id == id) {
            self.last_success = None;
        }
    }
    pub fn clear(&mut self) {
        self.pending.clear();
        self.last_success = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn entry(id: &str, status: HistoryInsertStatus) -> DictationSession {
        serde_json::from_value(serde_json::json!({"id":id,"createdAt":"2026-10-26T00:00:00Z","rawTranscript":format!("raw-{id}"),"finalText":format!("final-{id}"),"mode":"structured","insertStatus":status})).unwrap()
    }
    #[test]
    fn queue_refuses_fourth_pending_without_overwriting_existing_text() {
        let mut store = TemporaryResults::default();
        for id in ["a", "b", "c"] {
            store.keep(entry(id, HistoryInsertStatus::NotRequested));
        }
        assert!(store.full());
        assert!(!store.keep(entry("d", HistoryInsertStatus::NotRequested)));
        assert_eq!(store.pending_count(), 3);
        assert!(store.keep(entry("a", HistoryInsertStatus::NotRequested)));
        assert_eq!(
            store
                .list()
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
    }
    #[test]
    fn successful_result_replaces_only_last_success_and_preserves_pending() {
        let mut store = TemporaryResults::default();
        store.keep(entry("pending", HistoryInsertStatus::Failed));
        store.keep(entry("first", HistoryInsertStatus::Inserted));
        store.keep(entry("second", HistoryInsertStatus::Inserted));
        assert_eq!(store.pending_count(), 1);
        assert_eq!(
            store
                .list()
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["pending", "second"]
        );
    }
    #[test]
    fn upsert_migrates_a_session_between_pending_and_success_without_duplicates() {
        let mut store = TemporaryResults::default();
        store.keep(entry("same", HistoryInsertStatus::NotRequested));
        store.keep(entry("same", HistoryInsertStatus::Inserted));
        assert_eq!(store.pending_count(), 0);
        assert_eq!(store.list().len(), 1);
        store.keep(entry("same", HistoryInsertStatus::Failed));
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.pending_count(), 1);
        let mut update = entry("same", HistoryInsertStatus::Failed);
        update.final_text = "updated".into();
        store.keep(update);
        assert_eq!(store.list()[0].final_text, "updated");
    }
    #[test]
    fn unconfirmed_paste_and_polish_failure_are_pending_not_replaceable_success() {
        let mut store = TemporaryResults::default();
        store.keep(entry("uncertain", HistoryInsertStatus::PasteSent));
        assert_eq!(store.pending_count(), 1);
        let mut failed = entry("polish-failure", HistoryInsertStatus::Inserted);
        failed.error_code = Some("polishFailed".into());
        store.keep(failed);
        store.keep(entry("success", HistoryInsertStatus::Inserted));
        assert_eq!(store.pending_count(), 2);
        assert_eq!(store.list().len(), 3);
    }
    #[test]
    fn whitespace_is_not_a_recovery_result_and_dismiss_clear_are_idempotent() {
        let mut store = TemporaryResults::default();
        let mut empty = entry("blank", HistoryInsertStatus::Failed);
        empty.raw_transcript = " \n".into();
        empty.final_text = "\t".into();
        store.keep(empty);
        assert!(store.list().is_empty());
        store.keep(entry("pending", HistoryInsertStatus::Failed));
        store.keep(entry("last", HistoryInsertStatus::Inserted));
        store.dismiss("missing");
        store.dismiss("pending");
        store.dismiss("pending");
        assert_eq!(store.pending_count(), 0);
        assert_eq!(store.list().len(), 1);
        store.clear();
        store.clear();
        assert!(store.list().is_empty());
        assert!(!store.full());
    }
}
