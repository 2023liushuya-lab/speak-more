//! Short, nonactivating automatic-learning feedback. This owns a separate
//! helper supervisor: its timer can never close recording or recovery UI.
use crate::capsule_mirrors::{self, MonitorRect};
use crate::types::{CapsuleState, ThemeMode};
use openless_capsule::{
    supervisor::CapsuleSupervisor, CapsuleLabels, CapsuleNoticeKind, CapsulePopupState, Frame,
};
use openless_core::{BackendEvent, BackendEventKind, DictationPhase, OpenLessBackend};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tauri::Manager;

const TOAST_MS: u64 = 2_400;
const RECENT_ENTRIES: usize = 64;

#[derive(Default)]
struct ToastLease {
    epoch: u64,
    active: bool,
    // IDs only: no words retained in dedup state or timer closures.
    seen: VecDeque<String>,
}

impl ToastLease {
    fn claim(&mut self, entry_id: &str) -> Option<u64> {
        if self.seen.iter().any(|id| id == entry_id) {
            return None;
        }
        self.seen.push_back(entry_id.to_owned());
        while self.seen.len() > RECENT_ENTRIES {
            self.seen.pop_front();
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.active = true;
        Some(self.epoch)
    }

    fn owns(&self, epoch: u64) -> bool {
        self.active && self.epoch == epoch
    }

    fn clear(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.active = false;
    }
}

#[derive(Default)]
struct ToastState {
    lease: ToastLease,
    supervisor: Option<CapsuleSupervisor>,
}

struct LearningToast {
    app: tauri::AppHandle,
    state: parking_lot::Mutex<ToastState>,
}

pub(crate) fn register(app: &tauri::AppHandle) {
    app.manage(Arc::new(LearningToast {
        app: app.clone(),
        state: parking_lot::Mutex::new(ToastState::default()),
    }));
}

pub(crate) fn dismiss(app: &tauri::AppHandle) {
    if let Some(toast) = app.try_state::<Arc<LearningToast>>() {
        toast.clear();
    }
}

pub(crate) fn on_event(app: &tauri::AppHandle, backend: &OpenLessBackend, event: &BackendEvent) {
    if event_preempts_toast(&event.kind) {
        dismiss(app);
        return;
    }
    let BackendEventKind::VocabularyLearned { entry_id } = &event.kind else {
        return;
    };
    if !presentation_allowed(app, backend) {
        return;
    }
    let Some(toast) = app.try_state::<Arc<LearningToast>>() else {
        return;
    };
    // The event carries only an ID, so replay, diagnostics and general WebView
    // broadcasts never receive the learned phrase.
    let Ok(Some(entry)) = backend.get_vocabulary_entry(entry_id) else {
        return;
    };
    if !entry.enabled || entry.phrase.is_empty() {
        return;
    }
    let toast = Arc::clone(&toast);
    let Some(epoch) = toast.state.lock().lease.claim(entry_id) else {
        return;
    };
    let display_toast = Arc::clone(&toast);
    if app
        .run_on_main_thread(move || display_toast.present(epoch, entry.phrase))
        .is_err()
    {
        toast.expire(epoch);
        return;
    }
    // Capture no word/frame in the timer. Clearing the supervisor drops its
    // latest-frame payload and reaps only the disposable toast helper.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(TOAST_MS)).await;
        toast.expire(epoch);
    });
}

fn event_preempts_toast(kind: &BackendEventKind) -> bool {
    match kind {
        BackendEventKind::DictationStateChanged(state) => matches!(
            state.phase,
            DictationPhase::Starting
                | DictationPhase::Recording
                | DictationPhase::Transcribing
                | DictationPhase::Polishing
                | DictationPhase::Inserting
        ),
        BackendEventKind::QaState(state) => matches!(
            state.kind,
            openless_core::QaStateKind::Recording
                | openless_core::QaStateKind::Loading
                | openless_core::QaStateKind::Thinking
                | openless_core::QaStateKind::AwaitingApproval
        ),
        BackendEventKind::SelectionVoiceStateChanged(state) => matches!(
            state.phase,
            openless_core::SelectionVoicePhase::Recording
                | openless_core::SelectionVoicePhase::Processing
                | openless_core::SelectionVoicePhase::AwaitingIntent
                | openless_core::SelectionVoicePhase::Preview
                | openless_core::SelectionVoicePhase::Applying
        ),
        BackendEventKind::LessComputerEvent(event) => matches!(&event.kind,
            openless_core::LessComputerEventKind::VoiceState { phase, .. }
                if *phase != openless_core::LessComputerVoicePhase::Idle),
        BackendEventKind::BackendStopping | BackendEventKind::InsertFallback(_) => true,
        _ => false,
    }
}

fn presentation_allowed(app: &tauri::AppHandle, backend: &OpenLessBackend) -> bool {
    if crate::recovery_host::is_presenting(app) { return false; }
    let preferences = backend.get_preferences();
    if !preferences.vocabulary_learning_enabled
        || !preferences.vocabulary_learning_settings.auto_add
        || !backend.recovery_presentation_idle()
    {
        return false;
    }
    let Some(coordinator) = app.try_state::<Arc<crate::coordinator::Coordinator>>() else {
        return false;
    };
    coordinator
        .tauri_host()
        .capsule_snapshot()
        .is_none_or(|snapshot| {
            !snapshot.committing
                && !matches!(
                    snapshot.payload.state,
                    CapsuleState::Recording | CapsuleState::Transcribing | CapsuleState::Polishing
                )
        })
}

impl LearningToast {
    fn clear(&self) {
        let mut state = self.state.lock();
        state.lease.clear();
        if let Some(supervisor) = &state.supervisor {
            supervisor.stop();
        }
    }

    fn expire(&self, epoch: u64) {
        let mut state = self.state.lock();
        if !state.lease.owns(epoch) {
            return;
        }
        state.lease.clear();
        if let Some(supervisor) = &state.supervisor {
            supervisor.stop();
        }
    }

    fn present(&self, epoch: u64, phrase: String) {
        let Some(coordinator) = self.app.try_state::<Arc<crate::coordinator::Coordinator>>() else {
            return;
        };
        let backend = coordinator.backend();
        if !presentation_allowed(&self.app, &backend) {
            self.expire(epoch);
            return;
        }
        let mut state = self.state.lock();
        if !state.lease.owns(epoch) {
            return;
        }
        if state.supervisor.is_none() {
            let Some(executable) = helper_executable() else {
                state.lease.clear();
                return;
            };
            state.supervisor = Some(CapsuleSupervisor::spawn(
                tauri::async_runtime::handle().inner(),
                executable,
                Arc::new(|_, _| {}),
                Arc::new(|| {}),
            ));
        }
        let locale = self
            .app
            .path()
            .app_config_dir()
            .ok()
            .and_then(|path| std::fs::read_to_string(path.join("native-capsule.locale")).ok())
            .unwrap_or_else(|| std::env::var("LANG").unwrap_or_else(|_| "zh-CN".into()));
        let message = learning_message(&locale, &phrase);
        let preferences = backend.get_preferences();
        let monitor = self
            .app
            .cursor_position()
            .ok()
            .and_then(|point| self.app.monitor_from_point(point.x, point.y).ok().flatten())
            .or_else(|| self.app.primary_monitor().ok().flatten());
        let bounds = monitor.as_ref().map(|monitor| {
            let (width, height, x, y) = capsule_mirrors::capsule_placement(
                460.0,
                158.0,
                12.0,
                MonitorRect::from_tauri(monitor),
            );
            [x, y, width as i32, height as i32]
        });
        state.supervisor.as_ref().unwrap().present(Frame {
            session_id: format!("learning-toast-{epoch}"),
            sequence: epoch,
            state: CapsulePopupState {
                phase: "completed".into(),
                text: message,
                notice_kind: Some(CapsuleNoticeKind::VocabularyLearned),
                ..Default::default()
            },
            transcript: String::new(),
            show_transcript: false,
            transcript_font_size: 15.0,
            labels: CapsuleLabels::for_locale(&locale),
            theme: match preferences.theme_mode {
                ThemeMode::System => openless_capsule::ThemeMode::System,
                ThemeMode::Light => openless_capsule::ThemeMode::Light,
                ThemeMode::Dark => openless_capsule::ThemeMode::Dark,
            },
            leaving: false,
            bounds,
            interactive: false,
        });
    }
}

fn helper_executable() -> Option<std::path::PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let name = format!("openless-native-capsule{suffix}");
    let packaged = executable.parent()?.join(&name);
    let development = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/debug")
        .join(name);
    [packaged, development]
        .into_iter()
        .find(|path| path.is_file())
}

fn learning_message(locale: &str, phrase: &str) -> String {
    if locale.starts_with("zh-TW") || locale.starts_with("zh-HK") {
        format!("已將「{phrase}」加入詞典")
    } else if locale.starts_with("zh") {
        format!("已将「{phrase}」加入词典")
    } else {
        format!("Added “{phrase}” to dictionary")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learning_notice_deduplicates_ids_and_does_not_retain_words() {
        let mut lease = ToastLease::default();
        let first = lease.claim("synthetic-vip-entry").unwrap();
        assert!(lease.owns(first));
        assert!(lease.claim("synthetic-vip-entry").is_none());
        assert_eq!(learning_message("zh-CN", "VIP"), "已将「VIP」加入词典");
        assert_eq!(lease.seen.front().unwrap(), "synthetic-vip-entry");
    }

    #[test]
    fn old_timer_cannot_hide_a_new_toast_and_recording_invalidates_posted_work() {
        let mut lease = ToastLease::default();
        let old = lease.claim("first-entry").unwrap();
        let current = lease.claim("second-entry").unwrap();
        assert!(!lease.owns(old));
        assert!(lease.owns(current));
        lease.clear();
        assert!(!lease.owns(current));
    }

    #[test]
    fn a_new_recording_preempts_feedback_and_learning_itself_does_not() {
        let mut snapshot = openless_core::DictationStateSnapshot::default();
        snapshot.phase = DictationPhase::Starting;
        assert!(event_preempts_toast(
            &BackendEventKind::DictationStateChanged(snapshot)
        ));
        assert!(!event_preempts_toast(
            &BackendEventKind::VocabularyLearned {
                entry_id: "entry-id".into()
            }
        ));
    }
}
