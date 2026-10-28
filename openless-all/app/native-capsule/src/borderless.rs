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
        Rect::from_center_size(center - vec2(48.0, 0.0), vec2(44.0, 44.0)),
        Rect::from_center_size(center + vec2(48.0, 0.0), vec2(44.0, 44.0)),
    )
}
/// A single set of bars morphs between RMS and indeterminate activity.
/// Processing never consumes microphone amplitude; reduced motion freezes time.
fn bar_samples(level: f32, time: f32, blend: f32, reduced: bool) -> Vec<[f32; 2]> {
    let level = if level.is_finite() {
        level.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let t = if reduced { 0.0 } else { time };
    let blend = blend.clamp(0.0, 1.0);
    (0..31)
        .map(|i| {
            let u = i as f32 / 30.0;
            let envelope = (std::f32::consts::PI * u).sin().max(0.0).powf(0.8);
            let wave = 0.38 + 0.62 * (i as f32 * 0.39 - t * std::f32::consts::PI).sin().abs();
            let recording = 2.0 + envelope * 16.0 * (level / 0.35).min(1.0).sqrt() * wave;
            let light =
                (0.5 + 0.5 * (u * std::f32::consts::TAU - t * std::f32::consts::PI).cos()).powi(7);
            let processing = 2.0 + 6.0 * light;
            [
                recording * (1.0 - blend) + processing * blend,
                (0.37 + 0.63 * envelope) * (1.0 - blend) + (0.24 + 0.76 * light) * blend,
            ]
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
fn paint_shell(painter: &egui::Painter, center: egui::Pos2, opacity: f32) {
    let rect = Rect::from_center_size(center, vec2(136.0, 30.0));
    // Small concentric shadows stay inside the existing transparent host window.
    for (spread, alpha) in [(6.0, 3), (4.0, 5), (2.0, 8)] {
        painter.rect_filled(
            rect.translate(vec2(0.0, 3.0)).expand(spread),
            15.0 + spread,
            Color32::from_black_alpha(alpha).gamma_multiply(opacity),
        );
    }
    let mut mesh = egui::epaint::Mesh::default();
    mesh.colored_vertex(
        center,
        Color32::from_rgb(39, 46, 51).gamma_multiply(opacity),
    );
    let mut outline = Vec::new();
    // Rounded capsule perimeter with a quiet vertical material gradient.
    for (cx, start) in [
        (53.0, -std::f32::consts::FRAC_PI_2),
        (-53.0, std::f32::consts::FRAC_PI_2),
    ] {
        for i in 0..=24 {
            let angle = start + std::f32::consts::PI * i as f32 / 24.0;
            let point = center + vec2(cx + 15.0 * angle.cos(), 15.0 * angle.sin());
            let f = ((point.y - center.y + 15.0) / 30.0).clamp(0.0, 1.0);
            let color = Color32::from_rgb(
                (52.0 - 24.0 * f) as u8,
                (59.0 - 25.0 * f) as u8,
                (64.0 - 25.0 * f) as u8,
            );
            mesh.colored_vertex(point, color.gamma_multiply(opacity));
            outline.push(point);
        }
    }
    for i in 1..outline.len() as u32 {
        mesh.add_triangle(0, i, i + 1);
    }
    mesh.add_triangle(0, outline.len() as u32, 1);
    painter.add(Shape::mesh(mesh));
    outline.push(outline[0]);
    painter.add(Shape::line(
        outline,
        Stroke::new(0.8, Color32::from_white_alpha(30).gamma_multiply(opacity)),
    ));
    painter.line_segment(
        [center + vec2(-48.0, -13.8), center + vec2(48.0, -13.8)],
        Stroke::new(0.8, Color32::from_white_alpha(22).gamma_multiply(opacity)),
    );
}
#[derive(Default)]
pub struct BorderlessCapsule {
    session: String,
    leaving_since: Option<f64>,
    last_time: Option<f64>,
    smoothed: f32,
    processing_mix: f32,
    motion_time: f32,
    progress: f32,
    confirm_sent: bool,
    cancel_sent: bool,
}
impl BorderlessCapsule {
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
        let (cancel, confirm) = targets(center);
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
        paint_shell(ui.painter(), center, opacity);
        let ink = Color32::from_rgb(216, 225, 230).gamma_multiply(opacity);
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
        if !reduced {
            self.motion_time += dt;
        }
        for (i, [height, alpha]) in bar_samples(
            self.smoothed,
            self.motion_time,
            self.processing_mix,
            reduced,
        )
        .into_iter()
        .enumerate()
        {
            let bar = Rect::from_center_size(
                center + vec2(-24.0 + i as f32 * 1.6, 0.0),
                vec2(1.5, height),
            );
            ui.painter().rect_filled(
                bar,
                1.0,
                ink.gamma_multiply(alpha * (1.0 - self.processing_mix)),
            );
        }
        let goal = self.progress.max(processing_progress(phase));
        self.progress = if phase == "completed" {
            1.0
        } else {
            approach(self.progress, goal, dt, reduced)
        };
        let mix = self.processing_mix;
        if mix > 0.001 {
            let track =
                Rect::from_min_size(center + vec2(-26.0, -1.25), vec2(52.0 + 24.0 * mix, 2.5));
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
            let color = ink.gamma_multiply(if confirm_icon && (processing || self.confirm_sent) {
                1.0 - self.processing_mix
            } else if enabled {
                1.0
            } else {
                0.28
            });
            if response.hovered() && enabled {
                ui.painter().circle_filled(
                    rect.center(),
                    17.0,
                    Color32::from_white_alpha(14).gamma_multiply(opacity),
                );
            }
            let glyph = |stroke: Stroke| {
                if confirm_icon {
                    ui.painter().add(Shape::line(
                        vec![
                            rect.center() + vec2(-5.0, 0.0),
                            rect.center() + vec2(-1.0, 4.0),
                            rect.center() + vec2(6.0, -4.0),
                        ],
                        stroke,
                    ));
                } else {
                    for direction in [-1.0, 1.0] {
                        ui.painter().line_segment(
                            [
                                rect.center() + vec2(-4.0, -4.0 * direction),
                                rect.center() + vec2(4.0, 4.0 * direction),
                            ],
                            stroke,
                        );
                    }
                }
            };
            glyph(Stroke::new(
                if response.hovered() && enabled {
                    1.8
                } else {
                    1.5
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
        } else {
            ""
        };
        if !notice.is_empty() {
            ui.painter().text(
                center - vec2(0.0, 46.0),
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
