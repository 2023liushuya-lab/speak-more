//! Independent, nonactivating notices. They never animate or mutate a live
//! recording capsule, and only recovery notices own any pointer input.
use eframe::egui::{self, pos2, vec2, Color32, FontId, Rect, Sense, Stroke, StrokeKind};
use openless_capsule::{renderer::CapsuleAction, CapsuleNoticeKind, Frame};

use crate::pointer_region::PointerRegion;

#[derive(Default)]
pub struct NoticeRenderer {
    region: Option<PointerRegion>,
}

impl NoticeRenderer {
    pub fn pointer_region(&self) -> Option<PointerRegion> {
        self.region
    }

    pub fn show(&mut self, ui: &mut egui::Ui, frame: &Frame) -> CapsuleAction {
        let recovery = frame.state.notice_kind == Some(CapsuleNoticeKind::Recovery);
        let retry_enabled = frame.state.phase == "failed";
        let painter = ui.painter().clone();
        let font = FontId::proportional(12.0);
        let ink = Color32::from_rgb(244, 244, 244);
        let retry = painter.layout_no_wrap(frame.labels.retry.clone(), font.clone(), ink);
        let dismiss = painter.layout_no_wrap(frame.labels.dismiss.clone(), font.clone(), ink);
        let retry_width = (retry.size().x + 24.0).clamp(52.0, 132.0);
        let dismiss_width = (dismiss.size().x + 18.0).clamp(44.0, 112.0);
        let controls_width = if recovery {
            retry_width + dismiss_width + 12.0
        } else {
            0.0
        };
        let max_text_width = (416.0 - 50.0 - controls_width).max(88.0);
        let mut job =
            egui::text::LayoutJob::simple(frame.state.text.clone(), font, ink, max_text_width);
        job.wrap.max_rows = 2;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
        let message = painter.layout_job(job);
        let width = (message.size().x + 50.0 + controls_width).min(428.0);
        let height = (message.size().y + 20.0).max(if recovery { 44.0 } else { 36.0 });
        let stage = ui.max_rect();
        let shell = Rect::from_center_size(
            pos2(stage.center().x, stage.bottom() - 16.0 - height / 2.0),
            vec2(width, height),
        );
        let radius = 18.0;
        self.region = recovery.then_some(PointerRegion {
            rect: shell,
            radius,
        });
        let opacity = if frame.leaving { 0.0 } else { 1.0 };
        painter.rect_filled(
            shell.translate(vec2(0.0, 2.0)).expand(1.0),
            19.0,
            Color32::from_black_alpha(28).gamma_multiply(opacity),
        );
        painter.rect_filled(
            shell,
            18.0,
            Color32::from_rgb(28, 27, 27).gamma_multiply(opacity),
        );
        painter.rect_stroke(
            shell.shrink(0.5),
            18.0,
            Stroke::new(1.0, Color32::from_gray(76).gamma_multiply(opacity)),
            StrokeKind::Inside,
        );
        let icon = pos2(shell.left() + 19.0, shell.center().y);
        if recovery {
            painter.circle_stroke(icon, 6.0, Stroke::new(1.4, Color32::from_gray(204)));
            painter.line_segment(
                [icon - vec2(0.0, 3.0), icon + vec2(0.0, 0.8)],
                Stroke::new(1.4, ink),
            );
            painter.circle_filled(icon + vec2(0.0, 3.0), 0.8, ink);
        } else {
            painter.line_segment(
                [icon - vec2(4.0, 0.0), icon - vec2(1.0, -3.0)],
                Stroke::new(1.7, ink),
            );
            painter.line_segment(
                [icon - vec2(1.0, -3.0), icon + vec2(5.0, -4.0)],
                Stroke::new(1.7, ink),
            );
        }
        painter.galley(
            pos2(
                shell.left() + 34.0,
                shell.center().y - message.size().y / 2.0,
            ),
            message,
            ink.gamma_multiply(opacity),
        );
        if !recovery || !frame.interactive || frame.leaving {
            return CapsuleAction::None;
        }
        let confirm_rect = Rect::from_center_size(
            pos2(shell.right() - 8.0 - retry_width / 2.0, shell.center().y),
            vec2(retry_width, 28.0),
        );
        let dismiss_rect = Rect::from_center_size(
            pos2(
                confirm_rect.left() - 4.0 - dismiss_width / 2.0,
                shell.center().y,
            ),
            vec2(dismiss_width, 28.0),
        );
        let dismiss_response =
            ui.interact(dismiss_rect, ui.scope_id().with("notice-dismiss"), Sense::click());
        let retry_response =
            ui.interact(confirm_rect, ui.scope_id().with("notice-retry"), Sense::click());
        if dismiss_response.hovered() {
            painter.rect_filled(dismiss_rect, 14.0, Color32::from_gray(61));
        }
        painter.rect_filled(
            confirm_rect,
            14.0,
            Color32::from_gray(if !retry_enabled {
                84
            } else if retry_response.hovered() {
                218
            } else {
                243
            }),
        );
        painter.galley(dismiss_rect.center() - dismiss.size() / 2.0, dismiss, ink);
        // The galley is laid out once in light ink and recoloured for the white button.
        painter.galley_with_override_text_color(
            confirm_rect.center() - retry.size() / 2.0,
            retry,
            Color32::from_gray(if retry_enabled { 30 } else { 166 }),
        );
        if dismiss_response.clicked() {
            CapsuleAction::Cancel
        } else if retry_enabled && retry_response.clicked() {
            CapsuleAction::Confirm
        } else {
            CapsuleAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openless_capsule::{CapsuleLabels, CapsulePopupState, ThemeMode};

    fn frame(kind: CapsuleNoticeKind) -> Frame {
        Frame {
            session_id: "synthetic-notice".into(),
            sequence: 9,
            state: CapsulePopupState {
                phase: "failed".into(),
                text: "已将「VIP」加入词典".into(),
                notice_kind: Some(kind),
                ..Default::default()
            },
            transcript: String::new(),
            show_transcript: false,
            transcript_font_size: 15.0,
            labels: CapsuleLabels::for_locale("zh-CN"),
            theme: ThemeMode::System,
            leaving: false,
            bounds: None,
            interactive: true,
        }
    }

    #[test]
    fn only_recovery_owns_the_painted_shell_and_not_its_transparent_padding() {
        let context = egui::Context::default();
        let mut renderer = NoticeRenderer::default();
        let mut frame = frame(CapsuleNoticeKind::VocabularyLearned);
        let mut output = context.run_ui(Default::default(), |ui| {
            renderer.show(ui, &frame);
        });
        output.textures_delta.clear();
        assert!(renderer.pointer_region().is_none());
        frame.state.notice_kind = Some(CapsuleNoticeKind::Recovery);
        let mut output = context.run_ui(Default::default(), |ui| {
            renderer.show(ui, &frame);
        });
        output.textures_delta.clear();
        let region = renderer.pointer_region().unwrap();
        assert!(region.contains(region.rect.center()));
        assert!(!region.contains(region.rect.min));
        assert!(!region.contains(region.rect.center() - vec2(0.0, 70.0)));
    }
}
