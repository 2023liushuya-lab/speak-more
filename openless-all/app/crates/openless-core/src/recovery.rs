//! Short-lived, memory-only recovery. Audio never crosses the host IPC contract.
use crate::{DictationContext, DictationSession, SessionId};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) const RECOVERY_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_RECORDS: usize = 3;
const MAX_PCM_BYTES: usize = 5 * 60 * 16_000 * 2;
const MAX_TEXT_BYTES: usize = 1024 * 1024;

/// Deliberately opaque and content-free in Debug output.
#[derive(Clone, PartialEq)]
pub struct RecoveryPcm(Arc<Vec<u8>>);
impl std::fmt::Debug for RecoveryPcm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoveryPcm")
            .field("bytes", &self.0.len())
            .finish()
    }
}
impl RecoveryPcm {
    pub(crate) fn new(pcm: Arc<Vec<u8>>) -> Option<Self> {
        (!pcm.is_empty() && pcm.len() <= MAX_PCM_BYTES && pcm.len().is_multiple_of(2))
            .then_some(Self(pcm))
    }
    pub(crate) fn bytes(&self) -> Vec<u8> {
        self.0.as_ref().clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryKind {
    Transcription,
    Polishing,
    Insertion,
}
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryAvailability {
    pub source_id: SessionId,
    pub kind: RecoveryKind,
    pub expires_in_seconds: u64,
    pub requires_confirmation: bool,
}
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryTicket {
    pub token: SessionId,
    pub source_id: SessionId,
    pub kind: RecoveryKind,
    pub requires_confirmation: bool,
}
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryResult {
    pub source_id: SessionId,
    pub attempt_id: SessionId,
    pub inserted: crate::types::InsertStatus,
}

#[derive(Clone)]
pub(crate) struct RecoveryRecord {
    pub created: Instant,
    pub pcm: Option<RecoveryPcm>,
    pub entry: Option<DictationSession>,
    pub context: Arc<DictationContext>,
}
impl RecoveryRecord {
    pub fn kind(&self) -> Option<RecoveryKind> {
        let entry = self.entry.as_ref()?;
        if self.pcm.is_some()
            && self.context.pipeline_mode == crate::shared_types::PipelineMode::Traditional
            && matches!(
                entry.error_code.as_deref(),
                Some("transcribeFailed" | "emptyTranscript")
            )
        {
            Some(RecoveryKind::Transcription)
        } else if entry.error_code.as_deref() == Some("polishFailed") {
            (!entry.raw_transcript.trim().is_empty()
                && entry.insert_status != crate::HistoryInsertStatus::Inserted)
                .then_some(RecoveryKind::Polishing)
        } else if !entry.final_text.trim().is_empty()
            && entry.insert_status != crate::HistoryInsertStatus::Inserted
            && entry.error_code.as_deref() != Some("cancelled")
        {
            Some(RecoveryKind::Insertion)
        } else {
            None
        }
    }
}
#[derive(Default)]
pub(crate) struct RecoveryStore {
    pub records: HashMap<SessionId, RecoveryRecord>,
    pub tickets: HashMap<SessionId, RecoveryTicket>,
    pub active: Option<(SessionId, SessionId)>,
}
impl RecoveryStore {
    pub fn prune(&mut self) {
        let active_source = self.active.map(|(_, source)| source);
        self.records.retain(|id, r| {
            if r.created.elapsed() < RECOVERY_TTL {
                return true;
            }
            // Expiry releases PCM immediately, but an already committed native
            // write still needs its metadata until its real outcome is recorded.
            r.pcm = None;
            active_source == Some(*id)
        });
        self.tickets
            .retain(|_, t| self.records.contains_key(&t.source_id));
    }
    pub fn remove(&mut self, id: SessionId) {
        self.records.remove(&id);
        self.tickets.retain(|_, t| t.source_id != id);
    }
    pub fn clear(&mut self) {
        self.records.clear();
        self.tickets.clear();
    }
    fn admit(&mut self, id: SessionId) -> bool {
        self.prune();
        if self.records.contains_key(&id) {
            return true;
        }
        if self.records.len() >= MAX_RECORDS {
            let oldest = self
                .records
                .iter()
                .filter(|(id, _)| !self.active.is_some_and(|(_, source)| source == **id))
                .min_by_key(|(_, r)| r.created)
                .map(|(id, _)| *id);
            if let Some(oldest) = oldest {
                self.remove(oldest);
            } else {
                return false;
            }
        }
        true
    }
    pub fn audio(&mut self, id: SessionId, pcm: RecoveryPcm, context: Arc<DictationContext>) {
        if self.admit(id) {
            self.records.insert(
                id,
                RecoveryRecord {
                    created: Instant::now(),
                    pcm: Some(pcm),
                    entry: None,
                    context,
                },
            );
        }
    }
    pub fn failure(
        &mut self,
        id: SessionId,
        entry: DictationSession,
        context: Arc<DictationContext>,
    ) {
        if entry.raw_transcript.len() + entry.final_text.len() > MAX_TEXT_BYTES || !self.admit(id) {
            return;
        }
        let r = self.records.entry(id).or_insert_with(|| RecoveryRecord {
            created: Instant::now(),
            pcm: None,
            entry: None,
            context: Arc::clone(&context),
        });
        r.entry = Some(entry);
        r.context = context;
        if r.kind() != Some(RecoveryKind::Transcription) {
            r.pcm = None;
        }
        if r.kind().is_none() {
            self.remove(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_audio_is_bounded_and_debug_never_contains_samples() {
        let pcm = RecoveryPcm::new(Arc::new(vec![17, 23, 42, 9])).unwrap();
        assert_eq!(format!("{pcm:?}"), "RecoveryPcm { bytes: 4 }");
        assert!(RecoveryPcm::new(Arc::new(vec![])).is_none());
        assert!(RecoveryPcm::new(Arc::new(vec![1])).is_none());
        assert!(RecoveryPcm::new(Arc::new(vec![0; MAX_PCM_BYTES + 2])).is_none());
    }
}
