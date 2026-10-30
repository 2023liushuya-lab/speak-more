//! Mouse ownership is limited to the shell actually painted this frame.
use eframe::egui::{Pos2, Rect};
use openless_capsule::{CapsuleNoticeKind, Frame};

/// Recover hover while AppKit ignores this window. Actual button events, including
/// their original position and ordering, remain exclusively owned by the OS.
pub fn refresh_hover(input: &mut eframe::egui::RawInput, point: Option<Pos2>) {
    use eframe::egui::Event;
    if input
        .events
        .iter()
        .any(|event| matches!(event, Event::PointerButton { .. }))
    {
        return;
    }
    input
        .events
        .retain(|event| !matches!(event, Event::PointerMoved(_) | Event::PointerGone));
    input
        .events
        .push(point.map_or(Event::PointerGone, Event::PointerMoved));
}

/// AppKit view coordinates are logical points; egui also applies its own zoom.
/// The native scale cancels only when egui's scale has no additional zoom.
pub fn view_point_to_egui(
    point: [f64; 2],
    view: [f64; 4],
    flipped: bool,
    native_scale: f64,
    pixels_per_point: f64,
) -> Option<Pos2> {
    if point
        .into_iter()
        .chain(view)
        .chain([native_scale, pixels_per_point])
        .any(|value| !value.is_finite())
        || native_scale <= 0.0
        || pixels_per_point <= 0.0
    {
        return None;
    }
    let x = point[0] - view[0];
    let y = if flipped {
        point[1] - view[1]
    } else {
        view[1] + view[3] - point[1]
    };
    let factor = native_scale / pixels_per_point;
    Some(Pos2::new((x * factor) as f32, (y * factor) as f32))
}

#[derive(Clone, Copy, Debug)]
pub struct PointerRegion {
    pub rect: Rect,
    pub radius: f32,
}

impl PointerRegion {
    pub fn contains(self, point: Pos2) -> bool {
        if !point.x.is_finite() || !point.y.is_finite() || !self.rect.contains(point) {
            return false;
        }
        let radius = self
            .radius
            .min(self.rect.width() / 2.0)
            .min(self.rect.height() / 2.0)
            .max(0.0);
        let inner = self.rect.shrink(radius);
        let nearest = inner.clamp(point);
        point.distance_sq(nearest) <= radius * radius
    }
}

pub fn mouse_passthrough(
    frame: &Frame,
    point: Option<Pos2>,
    region: Option<PointerRegion>,
) -> bool {
    !frame.interactive
        || frame.leaving
        || frame.state.selection_polish
        || frame.state.notice_kind == Some(CapsuleNoticeKind::VocabularyLearned)
        || !point
            .zip(region)
            .is_some_and(|(point, region)| region.contains(point))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, Event, Modifiers, PointerButton, RawInput};

    #[test]
    fn appkit_points_agree_at_retina_nonretina_and_egui_zoom() {
        let view = [0.0, 0.0, 460.0, 158.0];
        assert_eq!(
            view_point_to_egui([230.0, 38.0], view, false, 1.0, 1.0),
            Some(pos2(230.0, 120.0))
        );
        assert_eq!(
            view_point_to_egui([230.0, 38.0], view, false, 2.0, 2.0),
            Some(pos2(230.0, 120.0))
        );
        assert_eq!(
            view_point_to_egui([230.0, 120.0], view, true, 2.0, 4.0),
            Some(pos2(115.0, 60.0))
        );
        assert_eq!(
            view_point_to_egui([240.0, 58.0], [10.0, 20.0, 460.0, 158.0], false, 2.0, 2.0),
            Some(pos2(230.0, 120.0))
        );
        assert_eq!(
            view_point_to_egui([f64::NAN, 0.0], view, true, 2.0, 2.0),
            None
        );
        assert_eq!(view_point_to_egui([0.0, 0.0], view, true, 2.0, 0.0), None);
    }

    #[test]
    fn polling_preserves_original_mouse_buttons_and_their_order() {
        let events = vec![
            Event::PointerMoved(pos2(289.0, 120.0)),
            Event::PointerButton {
                pos: pos2(289.0, 120.0),
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: pos2(289.0, 120.0),
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ];
        let mut input = RawInput {
            events: events.clone(),
            ..Default::default()
        };
        refresh_hover(&mut input, Some(pos2(20.0, 20.0)));
        assert_eq!(
            input.events, events,
            "a later sampled position cannot replace the position of an original OS click"
        );
        let mut input = RawInput {
            events: vec![Event::PointerMoved(pos2(289.0, 120.0))],
            ..Default::default()
        };
        refresh_hover(&mut input, None);
        assert_eq!(input.events, vec![Event::PointerGone]);
        refresh_hover(&mut input, Some(pos2(230.0, 120.0)));
        assert_eq!(
            input.events,
            vec![Event::PointerMoved(pos2(230.0, 120.0))],
            "read-only observation synthesizes no press or release"
        );
    }
}
