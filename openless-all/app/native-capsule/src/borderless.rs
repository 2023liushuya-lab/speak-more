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
fn presentation(phase: &str, warming: bool, leaving: bool, elapsed: f64) -> Presentation {
    let processing = matches!(phase, "transcribing" | "polishing");
    Presentation {
        cancel: !leaving && matches!(phase, "recording" | "transcribing" | "polishing"),
        confirm: !leaving && !warming && phase == "recording",
        processing_label: processing && elapsed >= 3.0,
    }
}
fn targets(center: egui::Pos2) -> (Rect, Rect) {
    (
        Rect::from_center_size(center - vec2(142.0, 0.0), vec2(44.0, 44.0)),
        Rect::from_center_size(center + vec2(142.0, 0.0), vec2(44.0, 44.0)),
    )
}
/// RMS sets the amplitude. Time only changes phase; it never invents speech.
fn wave_points(level: f32, time: f32, layer: usize, reduced: bool) -> Vec<[f32; 2]> {
    let level = if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let amplitude = 2.0 + 20.0 * (level / 0.35).clamp(0.0, 1.0).sqrt();
    (0..=100)
        .map(|index| {
            let x = index as f32 / 100.0;
            let envelope = (std::f32::consts::PI * x).sin().powi(2);
            let phase = x * std::f32::consts::TAU * (1.5 + layer as f32 * 0.16)
                + layer as f32 * 0.9
                - if reduced { 0.0 } else { time * 2.4 };
            [
                (x - 0.5) * 216.0,
                phase.sin() * envelope * amplitude * (1.0 - layer as f32 * 0.11),
            ]
        })
        .collect()
}
#[derive(Default)]
pub struct BorderlessCapsule {
    session: String,
    processing_since: Option<f64>,
    leaving_since: Option<f64>,
    last_time: Option<f64>,
    smoothed: f32,
    confirm_sent: bool,
    cancel_sent: bool,
}
impl BorderlessCapsule {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Frame,
        dark: bool,
        reduced: bool,
    ) -> CapsuleAction {
        let now = ui.input(|i| i.time);
        if self.session != frame.session_id {
            *self = Self {
                session: frame.session_id.clone(),
                ..Default::default()
            };
        }
        let phase = frame.state.phase.as_str();
        let processing = matches!(phase, "transcribing" | "polishing");
        if processing {
            self.processing_since.get_or_insert(now);
        } else {
            self.processing_since = None;
        }
        let elapsed = self.processing_since.map_or(0.0, |start| now - start);
        let state = presentation(phase, frame.state.warming, frame.leaving, elapsed);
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
        let (cancel, confirm) = targets(center);
        let ink = (if dark {
            Color32::from_rgb(230, 235, 245)
        } else {
            Color32::from_rgb(103, 113, 134)
        })
        .gamma_multiply(opacity);
        let blue = (if dark {
            Color32::from_rgb(147, 176, 255)
        } else {
            Color32::from_rgb(96, 133, 250)
        })
        .gamma_multiply(opacity);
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
        self.smoothed = if reduced {
            target
        } else {
            self.smoothed
                + (target - self.smoothed)
                    * (1.0 - (-dt / if target > self.smoothed { 0.035 } else { 0.09 }).exp())
        };
        let wave_level = if processing {
            0.035
        } else if frame.state.warming {
            0.0
        } else {
            self.smoothed
        };
        for layer in 0..5 {
            let points = wave_points(
                wave_level,
                now as f32 * if processing { 0.4 } else { 1.0 },
                layer,
                reduced,
            )
            .into_iter()
            .map(|point| center + vec2(point[0], point[1]))
            .collect();
            ui.painter().add(Shape::line(
                points,
                Stroke::new(
                    if layer == 0 { 2.0 } else { 1.4 },
                    blue.gamma_multiply(1.0 - layer as f32 * 0.15),
                ),
            ));
        }
        let mut action = CapsuleAction::None;
        let cancel_enabled = frame.interactive && state.cancel && !self.cancel_sent;
        let confirm_enabled =
            frame.interactive && state.confirm && !self.confirm_sent && !self.cancel_sent;
        for (rect, name, enabled, confirm_icon) in [
            (cancel, "取消录音", cancel_enabled, false),
            (confirm, "完成录音", confirm_enabled, true),
        ] {
            // Native insertion cannot be withdrawn: remove the cancel glyph
            // and its hit target entirely for the explicit commit phase.
            if phase == "inserting" && !confirm_icon {
                continue;
            }
            let response = ui.interact(
                rect,
                ui.scope_id().with(name),
                if enabled {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                },
            );
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
            let color = ink.gamma_multiply(if enabled { 1.0 } else { 0.28 });
            // A local glyph halo maintains contrast without drawing a container.
            let glyph = |stroke: Stroke| {
                if confirm_icon {
                    ui.painter().add(Shape::line(
                        vec![
                            rect.center() + vec2(-9.0, 0.0),
                            rect.center() + vec2(-2.0, 7.0),
                            rect.center() + vec2(10.0, -7.0),
                        ],
                        stroke,
                    ));
                } else {
                    for direction in [-1.0, 1.0] {
                        ui.painter().line_segment(
                            [
                                rect.center() + vec2(-8.0, -8.0 * direction),
                                rect.center() + vec2(8.0, 8.0 * direction),
                            ],
                            stroke,
                        );
                    }
                }
            };
            glyph(Stroke::new(
                4.5,
                (if dark {
                    Color32::from_black_alpha(95)
                } else {
                    Color32::from_white_alpha(175)
                })
                .gamma_multiply(opacity),
            ));
            glyph(Stroke::new(
                if response.hovered() && enabled {
                    2.3
                } else {
                    1.8
                },
                color,
            ));
            if enabled && response.clicked() {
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
        } else if state.processing_label {
            "正在整理…"
        } else if frame.state.warming {
            "正在启动…"
        } else {
            ""
        };
        if !notice.is_empty() {
            ui.painter().text(
                center - vec2(0.0, 39.0),
                egui::Align2::CENTER_CENTER,
                notice,
                egui::FontId::proportional(12.0),
                ink,
            );
        }
        if !reduced && !frame.leaving && matches!(phase, "recording" | "transcribing" | "polishing")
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
