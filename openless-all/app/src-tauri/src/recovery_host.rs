//! Explicit, nonactivating recovery controls. Only Core-issued tickets cross
//! this UI boundary; it cannot supply arbitrary text, paths, or native targets.
use crate::recovery_prompt::{automatic_failure_source, prompt_text, PromptState, Stage};
use openless_capsule::{
    supervisor::CapsuleSupervisor, Action, CapsuleLabels, CapsuleNoticeKind, CapsulePopupState,
    Frame,
};
use openless_core::{BackendEvent, BackendEventKind, OpenLessBackend, RecoveryTicket, SessionId};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

struct RecoveryHost {
    app: AppHandle,
    state: parking_lot::Mutex<PromptState>,
    supervisor: CapsuleSupervisor,
}

fn host(app: &AppHandle) -> Result<Arc<RecoveryHost>, String> {
    if let Some(h) = app.try_state::<Arc<RecoveryHost>>() {
        return Ok(Arc::clone(&h));
    }
    let executable = std::env::current_exe().map_err(|_| "无法找到回填浮条程序")?;
    let name = if cfg!(windows) {
        "openless-native-capsule.exe"
    } else {
        "openless-native-capsule"
    };
    let packaged = executable
        .parent()
        .ok_or("无法找到回填浮条程序")?
        .join(name);
    let dev = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../target/debug")
        .join(name);
    let executable = if packaged.is_file() { packaged } else { dev };
    if !executable.is_file() {
        return Err("回填浮条暂不可用，请先保留结果".into());
    }
    let callback_app = app.clone();
    let supervisor = CapsuleSupervisor::spawn(
        tauri::async_runtime::handle().inner(),
        executable,
        Arc::new(move |token, action| {
            let Ok(uuid) = uuid::Uuid::parse_str(&token) else {
                return;
            };
            let Some(h) = callback_app.try_state::<Arc<RecoveryHost>>() else {
                return;
            };
            Arc::clone(&h).action(SessionId::from_uuid(uuid), action);
        }),
        Arc::new(|| {}),
    );
    let h = Arc::new(RecoveryHost {
        app: app.clone(),
        state: Default::default(),
        supervisor,
    });
    app.manage(Arc::clone(&h));
    Ok(Arc::clone(&app.state::<Arc<RecoveryHost>>()))
}

impl RecoveryHost {
    fn backend(&self) -> Arc<OpenLessBackend> {
        Arc::clone(&self.app.state::<Arc<OpenLessBackend>>())
    }

    fn install(self: &Arc<Self>, ticket: RecoveryTicket) -> Result<(), String> {
        self.install_stage(ticket, Stage::Ready, false)
    }
    fn install_automatic(self: &Arc<Self>, ticket: RecoveryTicket) -> Result<(), String> {
        self.install_stage(ticket, Stage::Ready, true)
    }
    fn install_stage(
        self: &Arc<Self>,
        ticket: RecoveryTicket,
        stage: Stage,
        automatic: bool,
    ) -> Result<(), String> {
        let token = ticket.token;
        let mut s = self.state.lock();
        if !self.backend().recovery_presentation_idle() {
            let _ = self.backend().cancel_recovery(token);
            return Err("请先结束当前录音或处理，再重试".into());
        }
        let source = ticket.source_id;
        if automatic
            && (s.current.is_some()
                || !self.backend().list_recoveries().iter().any(|r| {
                    r.source_id == source && r.kind == ticket.kind && !r.requires_confirmation
                }))
        {
            let _ = self.backend().cancel_recovery(token);
            return Ok(());
        }
        let replaced = if automatic {
            match s.install_automatic(ticket) {
                Ok(previous) => previous,
                Err(ticket) => {
                    let _ = self.backend().cancel_recovery(ticket.token);
                    return Ok(());
                }
            }
        } else {
            s.install_stage(ticket, stage)
        };
        if let Some(old) = replaced {
            let _ = self.backend().cancel_recovery(old.ticket.token);
        }
        let epoch = s.current.as_ref().unwrap().epoch;
        drop(s);
        crate::learning_toast::dismiss(&self.app);
        if let Some(coord) = self.app.try_state::<Arc<crate::coordinator::Coordinator>>() {
            // Only this source's old terminal notice may be replaced. A new
            // recording that won admission cannot lose its native capsule.
            coord
                .tauri_host()
                .dismiss_terminal_native_capsule(&source.to_string());
        }
        self.present();
        let h = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            // Keep the control long enough to choose a field; the Core cache
            // has its own separate, bounded lifetime and remains in History.
            tokio::time::sleep(std::time::Duration::from_secs(45)).await;
            let mut s = h.state.lock();
            if s.current.as_ref().is_some_and(|p| {
                p.ticket.token == token && p.epoch == epoch && p.stage != Stage::Running
            }) {
                let _ = s.take_matching(token, epoch);
                h.supervisor.stop();
                let _ = h.backend().cancel_recovery(token);
            }
        });
        Ok(())
    }

    fn present(&self) {
        let s = self.state.lock();
        let Some(p) = s.current.as_ref() else {
            self.supervisor.stop();
            return;
        };
        let frame = Frame {
            session_id: p.ticket.token.to_string(),
            sequence: p.epoch,
            state: CapsulePopupState {
                phase: if p.stage == Stage::Running {
                    "transcribing"
                } else {
                    "failed"
                }
                .into(),
                text: prompt_text(p.ticket.kind, p.stage, p.ticket.requires_confirmation).into(),
                notice_kind: Some(CapsuleNoticeKind::Recovery),
                style: "classic".into(),
                ..Default::default()
            },
            transcript: String::new(),
            show_transcript: false,
            transcript_font_size: 15.0,
            labels: CapsuleLabels::for_locale("zh-CN"),
            theme: openless_capsule::ThemeMode::Dark,
            leaving: false,
            bounds: None,
            interactive: true,
        };
        let token = p.ticket.token;
        let epoch = p.epoch;
        drop(s);
        let app = self.app.clone();
        let _ = self.app.run_on_main_thread(move || {
            let Some(h) = app.try_state::<Arc<RecoveryHost>>() else {
                return;
            };
            let s = h.state.lock();
            if !s
                .current
                .as_ref()
                .is_some_and(|p| p.ticket.token == token && p.epoch == epoch)
            {
                return;
            }
            let backend = h.backend();
            if !backend.recovery_presentation_idle()
                && !s.current.as_ref().is_some_and(|p| {
                    p.stage == Stage::Running && backend.recovery_attempt_active(token)
                })
            {
                return;
            }
            let monitor = app
                .cursor_position()
                .ok()
                .and_then(|point| app.monitor_from_point(point.x, point.y).ok().flatten())
                .or_else(|| app.primary_monitor().ok().flatten());
            let mut frame = frame;
            if let Some(monitor) = monitor {
                let (w, height, x, y) = crate::capsule_mirrors::capsule_placement(
                    460.0,
                    158.0,
                    12.0,
                    crate::capsule_mirrors::MonitorRect::from_tauri(&monitor),
                );
                frame.bounds = Some([x, y, w as i32, height as i32]);
            }
            h.supervisor.present(frame);
        });
    }

    fn action(self: Arc<Self>, token: SessionId, action: Action) {
        match action {
            Action::Cancel => {
                let mut s = self.state.lock();
                if !s.current.as_ref().is_some_and(|p| p.ticket.token == token) {
                    return;
                }
                s.current = None;
                self.supervisor.stop();
                let _ = self.backend().cancel_recovery(token);
            }
            Action::Confirm => {
                let should_run = self.state.lock().confirm(token);
                match should_run {
                    None => return,
                    Some(false) => {
                        let source = self
                            .state
                            .lock()
                            .current
                            .as_ref()
                            .map(|p| p.ticket.source_id);
                        // Rotate the opaque ticket between confirmation steps.
                        // Queued double-clicks from the old helper cannot count
                        // as the second confirmation before the new UI appears.
                        if let Some(source) = source {
                            if let Ok(ticket) = self.backend().arm_recovery(source) {
                                let _ = self.install_stage(ticket, Stage::ConfirmMissing, false);
                            }
                        }
                        return;
                    }
                    Some(true) => self.present(),
                }
                tauri::async_runtime::spawn(async move {
                    let backend = self.backend();
                    let result = backend.retry_recovery(token).await;
                    let mut s = self.state.lock();
                    let Some(p) = s.current.as_ref().filter(|p| p.ticket.token == token) else {
                        return;
                    };
                    let source_id = p.ticket.source_id;
                    s.current = None;
                    self.supervisor.stop();
                    drop(s);
                    if result.is_err() && backend.recovery_presentation_idle() {
                        // A retry is always another explicit action; no loop or
                        // automatic paste after a network/target failure.
                        if let Ok(ticket) = backend.arm_recovery(source_id) {
                            let _ = self.install_automatic(ticket);
                        }
                    }
                });
            }
        }
    }
}

pub(crate) fn arm(app: &AppHandle, source_id: SessionId) -> Result<RecoveryTicket, String> {
    let h = host(app)?;
    let backend = h.backend();
    if !backend.recovery_presentation_idle() {
        return Err("请先结束当前录音或处理，再重试".into());
    }
    let ticket = backend
        .arm_recovery(source_id)
        .map_err(|_| "此结果已过期或无需重试".to_string())?;
    h.install(ticket.clone())?;
    Ok(ticket)
}

pub(crate) fn dismiss(app: &AppHandle, token: SessionId) {
    if let Some(h) = app.try_state::<Arc<RecoveryHost>>() {
        Arc::clone(&h).action(token, Action::Cancel);
    }
}

pub(crate) fn is_presenting(app: &AppHandle) -> bool {
    app.try_state::<Arc<RecoveryHost>>()
        .is_some_and(|h| h.state.lock().current.is_some())
}

pub(crate) fn dismiss_for_voice(app: &AppHandle) {
    if let Some(h) = app.try_state::<Arc<RecoveryHost>>() {
        let mut s = h.state.lock();
        s.pending = None;
        // A recovery owns a separate Core lease and presentation. Only a new
        // normal voice turn may dismiss an armed (not running) ticket.
        if s.current
            .as_ref()
            .is_some_and(|p| p.stage != Stage::Running)
        {
            if let Some(p) = s.current.take() {
                let _ = h.backend().cancel_recovery(p.ticket.token);
            }
            h.supervisor.stop();
        }
    }
}

pub(crate) fn on_event(app: &AppHandle, backend: &Arc<OpenLessBackend>, event: &BackendEvent) {
    if matches!(event.kind, BackendEventKind::BackendStopping) {
        if let Some(h) = app.try_state::<Arc<RecoveryHost>>() {
            let mut s = h.state.lock();
            s.pending = None;
            if let Some(p) = s.current.take() {
                let _ = backend.cancel_recovery(p.ticket.token);
            }
            h.supervisor.stop();
        }
        return;
    }
    if let Some(h) = app.try_state::<Arc<RecoveryHost>>() {
        if let Some(prompt) = h.state.lock().observe_completion(&event.kind) {
            h.supervisor.stop();
            let _ = backend.cancel_recovery(prompt.ticket.token);
        }
    }
    let source = automatic_failure_source(&event.kind);
    if source.is_none() && app.try_state::<Arc<RecoveryHost>>().is_none() {
        return;
    }
    let Ok(h) = host(app) else {
        return;
    };
    let Some(source) = source else {
        return;
    };
    {
        let mut s = h.state.lock();
        if s.pending == Some(source) {
            return;
        }
        s.remember_failure(source);
        if s.pending != Some(source) {
            return;
        }
    }
    let h = Arc::clone(&h);
    tauri::async_runtime::spawn(async move {
        // Terminal/history events precede the last native cleanup. Wait for
        // actual Core admission rather than depending on another event arriving.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(220)).await;
            let backend = h.backend();
            let mut s = h.state.lock();
            if s.pending != Some(source) || s.current.is_some() {
                return;
            }
            if !backend.snapshot().running || std::time::Instant::now() >= deadline {
                s.pending = None;
                return;
            }
            if !backend.recovery_presentation_idle() {
                continue;
            }
            if !backend
                .list_recoveries()
                .iter()
                .any(|r| r.source_id == source && !r.requires_confirmation)
            {
                s.pending = None;
                return;
            }
            let ticket = backend.arm_recovery(source);
            s.pending = None;
            drop(s);
            if let Ok(ticket) = ticket {
                let _ = h.install_automatic(ticket);
            }
            return;
        }
    });
}
