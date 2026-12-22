#[cfg(test)]
#[path = "borderless_tests.rs"]
mod tests;

use eframe::egui::{self, pos2, vec2, Color32, Rect, Shape, Stroke};
use openless_capsule::renderer::CapsuleAction;
use openless_capsule::{Action, Frame};

struct Presentation {
    cancel: bool,
    confirm: bool,
    processing_label: bool,
}
fn presentation(phase: &str, warming: bool, leaving: bool) -> Presentation {
    let processing = matches!(phase, "transcribing" | "polishing");
    Presentation {
        cancel: !leaving && matches!(phase, "recording" | "transcribing" | "polishing"),
        confirm: !leaving && !warming && phase == "recording",
        processing_label: processing,
    }
}
fn targets(center: egui::Pos2, width: f32) -> (Rect, Rect) {
    let offset = width / 2.0 - 18.5;
    (
        Rect::from_center_size(center - vec2(offset, 0.0), vec2(34.0, 34.0)),
        Rect::from_center_size(center + vec2(offset, 0.0), vec2(34.0, 34.0)),
    )
}
/// Recent microphone levels, with no decorative sine wave or idle motion.
fn bar_samples(levels: &[f32; 10]) -> Vec<f32> {
    levels
        .iter()
        .enumerate()
        .map(|(index, level)| {
            let level = if level.is_finite() {
                level.clamp(0.0, 1.0)
            } else {
                0.0
            };
            2.5 + 15.5
                * (level / 0.35).min(1.0).sqrt()
                * (std::f32::consts::PI * index as f32 / 9.0).sin().max(0.12)
        })
        .collect()
}
fn approach(value: f32, target: f32, dt: f32, reduced: bool) -> f32 {
    if reduced {
        target
    } else {
        value + (target - value) * (1.0 - (-dt / 0.12).exp())
    }
}
/// Workflow milestones: advancing requires a backend phase change, never a clock.
fn processing_progress(phase: &str) -> f32 {
    match phase {
        "transcribing" => 0.18,
        "polishing" => 0.65,
        "inserting" => 0.9,
        "completed" => 1.0,
        _ => 0.0,
    }
}
const COMPACT_WIDTH: f32 = 74.0;
const EXPANDED_WIDTH: f32 = 116.0;
const SHELL_HEIGHT: f32 = 34.0;
const SHELL_RADIUS: f32 = 17.0;
fn shell_region(center: egui::Pos2, width: f32) -> crate::pointer_region::PointerRegion {
    crate::pointer_region::PointerRegion {
        rect: Rect::from_center_size(center, vec2(width, SHELL_HEIGHT)),
        radius: SHELL_RADIUS,
    }
}
fn paint_shell(painter: &egui::Painter, center: egui::Pos2, width: f32, opacity: f32) {
    let rect = shell_region(center, width).rect;
    painter.rect_filled(
        rect.translate(vec2(0.0, 1.0)).expand(1.0),
        SHELL_RADIUS + 1.0,
        Color32::from_black_alpha(12).gamma_multiply(opacity),
    );
    painter.rect_filled(
        rect,
        SHELL_RADIUS,
        Color32::from_rgb(28, 27, 27).gamma_multiply(opacity),
    );
    painter.rect_stroke(
        rect,
        SHELL_RADIUS,
        Stroke::new(1.0, Color32::from_rgb(94, 93, 92).gamma_multiply(opacity)),
        egui::StrokeKind::Inside,
    );
}
#[derive(Default)]
pub struct BorderlessCapsule {
    session: String,
    leaving_since: Option<f64>,
    last_time: Option<f64>,
    smoothed: f32,
    processing_mix: f32,
    levels: [f32; 10],
    controls_mix: f32,
    controls_focused: bool,
    sample_elapsed: f32,
    progress: f32,
    confirm_sent: bool,
    cancel_sent: bool,
    pointer_region: Option<crate::pointer_region::PointerRegion>,
}
impl BorderlessCapsule {
    pub fn pointer_region(&self) -> Option<crate::pointer_region::PointerRegion> {
        self.pointer_region
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        _dark: bool,
        reduced: bool,
    ) -> CapsuleAction {
        let now = ui.input(|i| i.time);
        let phase = frame.state.phase.as_str();
        let busy = matches!(
            phase,
            "transcribing" | "polishing" | "inserting" | "completed"
        ) || frame.state.warming;
        if self.session != frame.session_id {
            *self = Self {
                session: frame.session_id.clone(),
                processing_mix: if busy { 1.0 } else { 0.0 },
                ..Default::default()
            };
        }
        let busy = busy || (self.confirm_sent && phase == "recording");
        let processing = matches!(phase, "transcribing" | "polishing");
        let state = presentation(phase, frame.state.warming, frame.leaving);
        let opacity = if frame.leaving {
            let start = *self.leaving_since.get_or_insert(now);
            if reduced {
                0.0
            } else {
                (1.0 - ((now - start) / 0.15) as f32).clamp(0.0, 1.0)
            }
        } else {
            self.leaving_since = None;
            1.0
        };
        if frame.leaving && opacity > 0.0 {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
        let bounds = ui.max_rect();
        let center = pos2(bounds.center().x, bounds.bottom() - 38.0);
        if processing {
            ui.interact(
                Rect::from_center_size(center, vec2(64.0, 24.0)),
                ui.scope_id().with("processing"),
                egui::Sense::hover(),
            )
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, "正在整理")
            });
        }

        let ink = Color32::from_rgb(233, 232, 230).gamma_multiply(opacity);
        let target = frame
            .state
            .audio_level
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        let dt = self
            .last_time
            .map_or(0.016, |before| ((now - before) as f32).clamp(0.0, 0.05));
        self.last_time = Some(now);
        // Hover may be sampled even where AppKit is passing events through.
        // Only the shell already visible before this animation step can open
        // controls; a transparent future expansion area belongs to the app below.
        let current_shell = shell_region(
            center,
            COMPACT_WIDTH + (EXPANDED_WIDTH - COMPACT_WIDTH) * self.controls_mix,
        );
        let hovering = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|point| current_shell.contains(point));
        self.controls_mix = approach(
            self.controls_mix,
            if frame.interactive && (hovering || self.controls_focused) {
                1.0
            } else {
                0.0
            },
            dt,
            reduced,
        );
        self.controls_focused = false;
        let width = COMPACT_WIDTH + (EXPANDED_WIDTH - COMPACT_WIDTH) * self.controls_mix;
        self.pointer_region = (opacity > 0.0).then_some(shell_region(center, width));
        let (cancel, confirm) = targets(center, width);
        let pointer_ready = self.controls_mix >= 0.95;
        paint_shell(ui.painter(), center, width, opacity);

        if !busy {
            self.smoothed = if reduced {
                target
            } else {
                self.smoothed
                    + (target - self.smoothed)
                        * (1.0 - (-dt / if target > self.smoothed { 0.035 } else { 0.09 }).exp())
            };
        }
        self.processing_mix = approach(
            self.processing_mix,
            if busy { 1.0 } else { 0.0 },
            dt,
            reduced,
        );
        if !busy {
            if reduced {
                self.levels.fill(self.smoothed);
            } else {
                self.sample_elapsed += dt;
                if self.sample_elapsed >= 0.045 {
                    self.sample_elapsed %= 0.045;
                    self.levels.rotate_left(1);
                    self.levels[9] = self.smoothed;
                }
            }
        }
        for (i, height) in bar_samples(&self.levels).into_iter().enumerate() {
            let bar = Rect::from_center_size(
                center + vec2(-18.0 + i as f32 * 4.0, 0.0),
                vec2(2.0, height),
            );
            ui.painter()
                .rect_filled(bar, 1.0, ink.gamma_multiply(1.0 - self.processing_mix));
        }
        let goal = self.progress.max(processing_progress(phase));
        self.progress = if phase == "completed" {
            1.0
        } else {
            approach(self.progress, goal, dt, reduced)
        };
        let mix = self.processing_mix;
        if mix > 0.001 {
            let track = Rect::from_min_size(center + vec2(-23.0, -1.25), vec2(46.0, 2.5));
            ui.painter()
                .rect_filled(track, 1.25, ink.gamma_multiply(0.18 * mix));
            if self.progress > 0.0 {
                let segment = Rect::from_min_max(
                    pos2(track.left(), track.top()),
                    pos2(track.left() + track.width() * self.progress, track.bottom()),
                );
                ui.painter()
                    .rect_filled(segment, 1.25, ink.gamma_multiply(0.94 * mix));
            }
        }
        let mut action = CapsuleAction::None;
        let cancel_enabled = frame.interactive && state.cancel && !self.cancel_sent;
        let confirm_enabled =
            frame.interactive && state.confirm && !self.confirm_sent && !self.cancel_sent;
        for (rect, name, enabled, confirm_icon) in [
            (cancel, "取消录音", cancel_enabled, false),
            (confirm, "完成录音", confirm_enabled, true),
        ] {
            if confirm_icon
                && (matches!(phase, "inserting" | "completed")
                    || ((processing || self.confirm_sent) && self.processing_mix > 0.99))
            {
                continue;
            }
            // Native insertion cannot be withdrawn: remove the cancel glyph
            // and its hit target entirely for the explicit commit phase.
            if matches!(phase, "inserting" | "completed") && !confirm_icon {
                continue;
            }
            let id = ui.scope_id().with(name);
            let keyboard_focused = ui.memory(|memory| memory.has_focus(id));
            let response = ui.interact(
                rect,
                id,
                if enabled && (pointer_ready || keyboard_focused) {
                    egui::Sense::click()
                } else if enabled {
                    // Keep Tab navigation while invisible controls ignore pointer presses.
                    egui::Sense::focusable_noninteractive()
                } else {
                    egui::Sense::hover()
                },
            );
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
            self.controls_focused |= response.has_focus();
            let action_center = rect.center();
            let visibility = if response.has_focus() {
                1.0
            } else {
                ((self.controls_mix - 0.5) * 2.0).clamp(0.0, 1.0)
            } * if confirm_icon {
                1.0 - self.processing_mix
            } else {
                1.0
            };
            let color = ink.gamma_multiply(
                visibility
                    * if confirm_icon && (processing || self.confirm_sent) {
                        1.0 - self.processing_mix
                    } else if enabled {
                        1.0
                    } else {
                        0.28
                    },
            );
            let circle_color = if confirm_icon {
                Color32::from_rgb(250, 249, 247)
            } else if response.hovered() {
                Color32::from_rgb(80, 79, 78)
            } else {
                Color32::from_rgb(65, 64, 63)
            };
            ui.painter().circle_filled(
                action_center,
                12.0,
                circle_color.gamma_multiply(opacity * visibility),
            );
            if response.has_focus() {
                ui.painter()
                    .circle_stroke(action_center, 14.0, Stroke::new(1.0, ink));
            }
            let glyph = |stroke: Stroke| {
                if confirm_icon {
                    ui.painter().add(Shape::line(
                        vec![
                            action_center + vec2(-6.0, 0.0),
                            action_center + vec2(-1.5, 4.2),
                            action_center + vec2(6.5, -4.5),
                        ],
                        stroke,
                    ));
                } else {
                    for direction in [-1.0, 1.0] {
                        ui.painter().line_segment(
                            [
                                action_center + vec2(-3.8, -3.8 * direction),
                                action_center + vec2(3.8, 3.8 * direction),
                            ],
                            stroke,
                        );
                    }
                }
            };
            let icon_ink = if confirm_icon {
                Color32::from_rgb(65, 64, 63)
                    .gamma_multiply(opacity * visibility * if enabled { 1.0 } else { 0.28 })
            } else {
                color
            };
            glyph(Stroke::new(if confirm_icon { 1.8 } else { 1.6 }, icon_ink));
            if enabled
                && response.clicked()
                && (pointer_ready || !response.clicked_by(egui::PointerButton::Primary))
            {
                action = if confirm_icon {
                    CapsuleAction::Confirm
                } else {
                    CapsuleAction::Cancel
                };
            }
        }
        if cancel_enabled && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            action = CapsuleAction::Cancel;
        }
        if matches!(action, CapsuleAction::Confirm) {
            self.confirm_sent = true;
        }
        if matches!(action, CapsuleAction::Cancel) {
            self.cancel_sent = true;
        }
        let notice = if phase == "failed" {
            frame.state.text.as_str()
        } else {
            ""
        };
        if !notice.is_empty() {
            ui.painter().text(
                center - vec2(0.0, 36.0),
                egui::Align2::CENTER_CENTER,
                notice,
                egui::FontId::proportional(11.0),
                if _dark {
                    Color32::from_gray(239)
                } else {
                    Color32::from_gray(52)
                }
                .gamma_multiply(opacity),
            );
        }
        if !reduced
            && !frame.leaving
            && matches!(
                phase,
                "recording" | "transcribing" | "polishing" | "inserting" | "completed"
            )
        {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        } else if processing && !state.processing_label {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        // Never let UI-only states broaden Core's accepted action set.
        if matches!(action, CapsuleAction::Confirm)
            && !frame.accepts(&frame.session_id, frame.sequence, Action::Confirm)
        {
            return CapsuleAction::None;
        }
        action
    }
}
