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
fn bar_samples(levels: &[f32; 10]) -> [f32; 10] {
    std::array::from_fn(|index| {
        let level = levels[index];
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if level <= 0.0 {
            return 2.5;
        }
        let envelope = 0.28 + 0.72 * (std::f32::consts::PI * index as f32 / 9.0).sin().powf(0.75);
        2.5 + 19.5 * (level / 0.18).min(1.0).powf(0.45) * envelope
    })
}
fn approach_tau(value: f32, target: f32, dt: f32, tau: f32, reduced: bool) -> f32 {
    if reduced {
        target
    } else {
        value + (target - value) * (1.0 - (-dt / tau).exp())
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
    // Soft multi-layer ambient drop shadow matching Typeless's elevated floating pill.
    for (offset_y, spread, alpha) in [(3.0, 3.0, 14), (2.0, 1.5, 22), (1.0, 0.5, 28)] {
        painter.rect_filled(
            rect.translate(vec2(0.0, offset_y)).expand(spread),
            SHELL_RADIUS + spread,
            Color32::from_black_alpha(alpha).gamma_multiply(opacity),
        );
    }
    painter.rect_filled(
        rect,
        SHELL_RADIUS,
        Color32::from_rgb(0, 0, 0).gamma_multiply(opacity),
    );
    painter.rect_stroke(
        rect,
        SHELL_RADIUS,
        Stroke::new(1.0, Color32::from_rgb(82, 82, 82).gamma_multiply(opacity)),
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
    displayed_levels: [f32; 10],
    controls_mix: f32,
    controls_focused: bool,
    processing_since: Option<f64>,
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
            ui.ctx().request_repaint();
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

        let ink = Color32::from_rgb(255, 255, 255).gamma_multiply(opacity);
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
        let want_expand = frame.interactive && (hovering || self.controls_focused);
        self.controls_mix = approach_tau(
            self.controls_mix,
            if want_expand { 1.0 } else { 0.0 },
            dt,
            if want_expand { 0.065 } else { 0.095 },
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
                approach_tau(
                    self.smoothed,
                    target,
                    dt,
                    if target > self.smoothed { 0.018 } else { 0.070 },
                    false,
                )
            };
        }
        // Snap waveform away quickly on submit so it collapses cleanly into the progress track.
        self.processing_mix = approach_tau(
            self.processing_mix,
            if busy { 1.0 } else { 0.0 },
            dt,
            if busy { 0.042 } else { 0.09 },
            reduced,
        );
        if !busy {
            self.processing_since = None;
            if reduced {
                self.levels.fill(self.smoothed);
                self.displayed_levels = self.levels;
            } else if self.smoothed <= 0.004 {
                self.levels.fill(0.0);
                for shown in &mut self.displayed_levels {
                    *shown = approach_tau(*shown, 0.0, dt, 0.045, false);
                }
            } else {
                // Typeless-style fluid harmonic bars: every bar responds immediately to live
                // microphone energy at display refresh rate, with zero choppy scroll stepping.
                let t = now as f32;
                let energy = self.smoothed;
                for i in 0..10 {
                    let phase = i as f32 * 0.72;
                    let ripple = 0.56
                        + 0.28 * (t * 11.5 + phase).sin().abs()
                        + 0.16 * (t * 17.3 - phase * 1.35).cos().abs();
                    self.levels[i] = (energy * ripple).clamp(0.0, 1.0);
                    self.displayed_levels[i] =
                        approach_tau(self.displayed_levels[i], self.levels[i], dt, 0.020, false);
                }
            }
        }
        let bar_alpha = ((1.0 - self.processing_mix) * 1.25 - 0.25).clamp(0.0, 1.0);
        let collapse = (1.0 - self.processing_mix).clamp(0.0, 1.0);
        if bar_alpha > 0.01 {
            for (i, raw_height) in bar_samples(&self.displayed_levels).into_iter().enumerate() {
                let height = 2.5 + (raw_height - 2.5) * collapse;
                let bar = Rect::from_center_size(
                    center + vec2(-18.0 + i as f32 * 4.0, 0.0),
                    vec2(2.0, height),
                );
                ui.painter().rect_filled(bar, 1.0, ink.gamma_multiply(bar_alpha));
            }
        }
        let mix = self.processing_mix;
        if mix > 0.01 {
            // Typeless-style minimal processing indicator: 3 crisp white breathing/bouncing
            // dots centered inside the pure-black capsule, with zero chunky progress bar stutter.
            let start = *self.processing_since.get_or_insert(now);
            let elapsed = (now - start) as f32;
            for i in 0..3 {
                let offset_x = (i as f32 - 1.0) * 9.0;
                let (lift, dot_alpha, radius) = if reduced {
                    (0.0, 0.9, 2.2)
                } else if phase == "completed" {
                    (0.0, 1.0, 2.4)
                } else {
                    let wave = (elapsed * 5.6 - i as f32 * 0.65).sin();
                    let bounce = wave.max(0.0);
                    (-2.8 * bounce, 0.36 + 0.64 * (0.5 + 0.5 * wave), 2.1 + 0.45 * bounce)
                };
                ui.painter().circle_filled(
                    center + vec2(offset_x, lift),
                    radius,
                    ink.gamma_multiply(dot_alpha * mix),
                );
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
                Color32::from_rgb(255, 255, 255)
            } else if response.hovered() {
                Color32::from_rgb(92, 92, 92)
            } else {
                Color32::from_rgb(68, 68, 68)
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
                            action_center + vec2(-5.8, 0.2),
                            action_center + vec2(-1.4, 4.3),
                            action_center + vec2(6.2, -4.3),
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
                Color32::from_rgb(10, 10, 10)
                    .gamma_multiply(opacity * visibility * if enabled { 1.0 } else { 0.28 })
            } else {
                color
            };
            glyph(Stroke::new(if confirm_icon { 2.0 } else { 1.6 }, icon_ink));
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
            ui.ctx().request_repaint();
        } else if processing && !state.processing_label {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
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
