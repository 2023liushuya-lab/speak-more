//! Presentation ownership for explicit recovery. No transcript or audio lives here.
use openless_core::{RecoveryKind, RecoveryTicket, SessionId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Ready,
    ConfirmMissing,
    Running,
}

pub(crate) struct Prompt {
    pub ticket: RecoveryTicket,
    pub stage: Stage,
    pub epoch: u64,
}

#[derive(Default)]
pub(crate) struct PromptState {
    pub current: Option<Prompt>,
    pub pending: Option<SessionId>,
    epoch: u64,
    seen: std::collections::VecDeque<SessionId>,
}

impl PromptState {
    pub fn remember_failure(&mut self, id: SessionId) {
        if !self.seen.contains(&id) {
            self.pending = Some(id);
        }
    }
    pub fn install(&mut self, ticket: RecoveryTicket) -> Option<Prompt> {
        self.install_stage(ticket, Stage::Ready)
    }
    pub fn install_stage(&mut self, ticket: RecoveryTicket, stage: Stage) -> Option<Prompt> {
        self.epoch = self.epoch.wrapping_add(1);
        if self.seen.len() == 32 {
            self.seen.pop_front();
        }
        if !self.seen.contains(&ticket.source_id) {
            self.seen.push_back(ticket.source_id);
        }
        self.pending = None;
        self.current.replace(Prompt {
            ticket,
            stage,
            epoch: self.epoch,
        })
    }
    pub fn take_matching(&mut self, token: SessionId, epoch: u64) -> Option<Prompt> {
        if !self
            .current
            .as_ref()
            .is_some_and(|p| p.ticket.token == token && p.epoch == epoch)
        {
            return None;
        }
        self.current.take()
    }
    pub fn confirm(&mut self, token: SessionId) -> Option<bool> {
        let p = self.current.as_mut().filter(|p| p.ticket.token == token)?;
        if p.stage == Stage::Running {
            return None;
        }
        if p.ticket.requires_confirmation && p.stage == Stage::Ready {
            p.stage = Stage::ConfirmMissing;
            return Some(false);
        }
        p.stage = Stage::Running;
        self.epoch = self.epoch.wrapping_add(1);
        p.epoch = self.epoch;
        Some(true)
    }
}

pub(crate) fn prompt_text(kind: RecoveryKind, stage: Stage, uncertain: bool) -> &'static str {
    match stage {
        Stage::Running => match kind {
            RecoveryKind::Transcription => "正在重新识别…",
            RecoveryKind::Insertion => "正在重新回填…",
        },
        Stage::ConfirmMissing => "确认没有填入？再次重试可能重复输入",
        Stage::Ready if uncertain => "请先检查文字是否已填入，避免重复",
        Stage::Ready => match kind {
            RecoveryKind::Transcription => "识别失败 · 回到输入框后重试",
            RecoveryKind::Insertion => "回填失败 · 回到输入框后重试",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ticket(uncertain: bool) -> RecoveryTicket {
        RecoveryTicket {
            token: SessionId::new(),
            source_id: SessionId::new(),
            kind: RecoveryKind::Insertion,
            requires_confirmation: uncertain,
        }
    }
    #[test]
    fn uncertain_delivery_needs_two_separate_explicit_actions() {
        let mut s = PromptState::default();
        let t = ticket(true);
        let token = t.token;
        s.install(t);
        assert_eq!(s.confirm(token), Some(false));
        assert_eq!(s.confirm(token), Some(true));
        assert_eq!(s.confirm(token), None);
    }
    #[test]
    fn old_expiry_and_old_helper_cannot_affect_new_prompt() {
        let mut s = PromptState::default();
        let first = ticket(false);
        let old = first.token;
        s.install(first);
        let epoch = s.current.as_ref().unwrap().epoch;
        let next = ticket(false);
        let current = next.token;
        s.install(next);
        assert!(s.take_matching(old, epoch).is_none());
        assert_eq!(s.confirm(old), None);
        assert_eq!(s.confirm(current), Some(true));
    }
    #[test]
    fn one_failure_is_not_represented_on_every_history_event() {
        let mut s = PromptState::default();
        let t = ticket(false);
        let id = t.source_id;
        s.remember_failure(id);
        assert_eq!(s.pending, Some(id));
        s.install(t);
        s.current = None;
        s.remember_failure(id);
        assert!(s.pending.is_none());
    }
    #[test]
    fn rotating_confirmation_ticket_rejects_queued_old_clicks_and_expiry() {
        let mut s = PromptState::default();
        let first = ticket(true);
        let old_token = first.token;
        let source_id = first.source_id;
        s.install(first);
        let old_epoch = s.current.as_ref().unwrap().epoch;
        assert_eq!(s.confirm(old_token), Some(false));

        // The host re-arms the same source before presenting the second step.
        let mut second = ticket(true);
        second.source_id = source_id;
        let current_token = second.token;
        let replaced = s.install_stage(second, Stage::ConfirmMissing).unwrap();
        assert_eq!(replaced.ticket.token, old_token);
        assert_eq!(s.confirm(old_token), None);
        assert!(s.take_matching(old_token, old_epoch).is_none());
        assert_eq!(s.current.as_ref().unwrap().ticket.token, current_token);
        assert_eq!(s.confirm(current_token), Some(true));
        assert_eq!(s.confirm(current_token), None);
    }
    #[test]
    fn initial_expiry_cannot_close_a_running_attempt_with_the_same_token() {
        let mut s = PromptState::default();
        let t = ticket(false);
        let token = t.token;
        s.install(t);
        let ready_epoch = s.current.as_ref().unwrap().epoch;
        assert_eq!(s.confirm(token), Some(true));
        let running = s.current.as_ref().unwrap();
        assert_eq!(running.stage, Stage::Running);
        assert_ne!(running.epoch, ready_epoch);
        assert!(s.take_matching(token, ready_epoch).is_none());
        assert_eq!(s.current.as_ref().unwrap().stage, Stage::Running);
        assert_eq!(s.confirm(token), None);
    }
    #[test]
    fn expired_prompt_cannot_accept_a_late_helper_action() {
        let mut s = PromptState::default();
        let t = ticket(false);
        let token = t.token;
        s.install(t);
        let epoch = s.current.as_ref().unwrap().epoch;
        assert!(s.take_matching(token, epoch).is_some());
        assert_eq!(s.confirm(token), None);
        assert!(s.take_matching(token, epoch).is_none());
    }
    #[test]
    fn old_prompt_actions_cannot_clear_a_new_failure_waiting_for_admission() {
        let mut s = PromptState::default();
        let old = ticket(false);
        let old_token = old.token;
        s.install(old);
        let old_epoch = s.current.as_ref().unwrap().epoch;
        // The old control is dismissed when the new voice owner takes over.
        assert!(s.take_matching(old_token, old_epoch).is_some());
        let next_source = SessionId::new();
        s.remember_failure(next_source);
        assert_eq!(s.pending, Some(next_source));
        assert_eq!(s.confirm(old_token), None);
        assert!(s.take_matching(old_token, old_epoch).is_none());
        assert_eq!(s.pending, Some(next_source));
    }
}
