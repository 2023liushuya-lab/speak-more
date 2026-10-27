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
fn targets(center: egui::Pos2) -> (Rect, Rect) {
    (
        Rect::from_center_size(center - vec2(94.0, 0.0), vec2(44.0, 44.0)),
        Rect::from_center_size(center + vec2(94.0, 0.0), vec2(44.0, 44.0)),
    )
}
/// RMS sets the amplitude. Time only changes phase; it never invents speech.
#[cfg(test)]
fn wave_points(level: f32, time: f32, layer: usize, reduced: bool) -> Vec<[f32; 2]> {
    activity_points(level, time, layer, reduced, false)
}
fn activity_points(
    level: f32,
    time: f32,
    layer: usize,
    reduced: bool,
    processing: bool,
) -> Vec<[f32; 2]> {
    let level = if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let amplitude = if processing {
        4.5
    } else {
        1.2 + 12.0 * (level / 0.35).clamp(0.0, 1.0).sqrt()
    };
    (0..=100)
        .map(|index| {
            let x = index as f32 / 100.0;
            let envelope = (std::f32::consts::PI * x).sin().powi(2);
            let phase = x
                * std::f32::consts::TAU
                * if processing {
                    2.0
                } else {
                    1.5 + layer as f32 * 0.16
                }
                + layer as f32 * 0.9
                - if reduced {
                    0.0
                } else {
                    time * if processing { 3.2 } else { 2.4 }
                };
            [
                (x - 0.5) * 128.0,
                phase.sin() * envelope * amplitude * (1.0 - layer as f32 * 0.11),
            ]
        })
        .collect()
}
#[derive(Default)]
pub struct BorderlessCapsule {
    session: String,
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
        let (cancel, confirm) = targets(center);
        if processing {
            ui.interact(
                Rect::from_center_size(center, vec2(128.0, 36.0)),
                ui.scope_id().with("processing"),
                egui::Sense::hover(),
            )
            .widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, "正在整理")
            });
        }
        let ink = (if dark {
            Color32::from_rgb(239, 239, 239)
        } else {
            Color32::from_rgb(52, 53, 54)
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
        let wave_level = if frame.state.warming {
            0.0
        } else {
            self.smoothed
        };
        if processing || phase == "inserting" || frame.state.warming {
            let rail = [center - vec2(64.0, 0.0), center + vec2(64.0, 0.0)];
            ui.painter().line_segment(rail, Stroke::new(4.0, ink.gamma_multiply(0.18)));
            let fraction = if reduced { 0.5 } else {
                (1.0 - (now as f32 * 2.5).cos()) * 0.5
            };
            let start = center + vec2(-62.0 + fraction * 88.0, 0.0);
            ui.painter().line_segment([start, start + vec2(36.0, 0.0)], Stroke::new(4.0, ink));
        } else {
        for layer in 0..3 {
            let points: Vec<egui::Pos2> =
                activity_points(wave_level, now as f32, layer, reduced, processing)
                    .into_iter()
                    .map(|point| center + vec2(point[0], point[1]))
                    .collect();
            // A glyph-local halo keeps the transparent indicator legible on
            // light and dark documents, without adding an enclosing panel.
            let halo = if dark {
                Color32::from_black_alpha(95)
            } else {
                Color32::from_white_alpha(175)
            };
            ui.painter().add(Shape::line(
                points.clone(),
                Stroke::new(
                    if layer == 0 { 3.6 } else { 2.6 },
                    halo.gamma_multiply(opacity),
                ),
            ));
            ui.painter().add(Shape::line(
                points,
                Stroke::new(
                    if layer == 0 { 1.8 } else { 1.25 },
                    ink.gamma_multiply(1.0 - layer as f32 * 0.24),
                ),
            ));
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
            if confirm_icon && (processing || phase == "inserting") {
                continue;
            }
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
        let notice = if phase == "failed" { frame.state.text.as_str() } else { "" };
        if !notice.is_empty() {
            ui.painter().text(
                center - vec2(0.0, 32.0),
                egui::Align2::CENTER_CENTER,
                notice,
                egui::FontId::proportional(11.0),
                ink,
            );
        }
        if !reduced && !frame.leaving && matches!(phase, "recording" | "transcribing" | "polishing" | "inserting")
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
