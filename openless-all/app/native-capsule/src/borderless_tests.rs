use super::*;
#[test]
fn presentation_disables_submit_before_microphone_and_during_processing() {
    let starting = presentation("recording", true, false);
    assert!(starting.cancel);
    assert!(!starting.confirm);
    let recording = presentation("recording", false, false);
    assert!(recording.cancel && recording.confirm);
    let processing = presentation("polishing", false, false);
    assert!(processing.cancel && !processing.confirm);
    assert!(processing.processing_label);
    assert!(presentation("transcribing", false, false).processing_label);
    assert!(!presentation("inserting", false, false).cancel);
    assert!(!presentation("recording", false, true).confirm);
}
#[test]
fn wave_is_real_level_driven_and_reduced_motion_has_no_time_animation() {
    let silent = wave_points(0.0, 0.0, 0, false);
    let loud = wave_points(0.8, 0.0, 0, false);
    let peak = |points: &Vec<[f32; 2]>| points.iter().map(|p| p[1].abs()).fold(0.0_f32, f32::max);
    assert!(peak(&loud) > peak(&silent) * 3.0);
    assert_eq!(
        wave_points(0.5, 0.0, 2, true),
        wave_points(0.5, 50.0, 2, true)
    );
    assert_ne!(
        wave_points(0.5, 0.0, 2, false),
        wave_points(0.5, 1.0, 2, false)
    );
    assert!(wave_points(f32::NAN, 0.0, 1, false)
        .iter()
        .all(|p| p[1].is_finite()));
}
#[test]
fn action_targets_are_44_points_and_do_not_overlap() {
    let (cancel, confirm) = targets(egui::pos2(230.0, 100.0));
    assert!(cancel.width() >= 44.0 && cancel.height() >= 44.0);
    assert!(confirm.width() >= 44.0 && confirm.height() >= 44.0);
    assert!(!cancel.intersects(confirm));
}
fn sample_frame() -> Frame {
    Frame {
        session_id: "test".into(),
        sequence: 1,
        state: openless_capsule::CapsulePopupState {
            phase: "recording".into(),
            audio_level: Some(0.3),
            ..Default::default()
        },
        transcript: "must not be drawn".into(),
        show_transcript: true,
        transcript_font_size: 15.0,
        labels: Default::default(),
        theme: openless_capsule::ThemeMode::Light,
        leaving: false,
        bounds: None,
        interactive: true,
    }
}
#[test]
fn actual_renderer_draws_no_container_and_finishes_only_once() {
    let ctx = egui::Context::default();
    let mut capsule = BorderlessCapsule::default();
    let frame = sample_frame();
    let input = |events| egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
        events,
        ..Default::default()
    };
    let output = openless_capsule::run_pass(&ctx, input(vec![]), |ui| {
        capsule.show(ui, &frame, false, true);
    });
    assert!(
        !output
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape, Shape::Rect(_))),
        "transparent recorder draws no enclosing rectangle"
    );
    let click = || {
        vec![
            egui::Event::PointerMoved(pos2(324.0, 120.0)),
            egui::Event::PointerButton {
                pos: pos2(324.0, 120.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerButton {
                pos: pos2(324.0, 120.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            },
        ]
    };
    let mut action = CapsuleAction::None;
    openless_capsule::run_pass(&ctx, input(click()), |ui| {
        action = capsule.show(ui, &frame, false, true);
    });
    assert!(matches!(action, CapsuleAction::Confirm));
    openless_capsule::run_pass(&ctx, input(click()), |ui| {
        action = capsule.show(ui, &frame, false, true);
    });
    assert!(
        matches!(action, CapsuleAction::None),
        "double click must not finish twice"
    );
}
#[test]
fn escape_cancels_processing_once_and_never_cancels_insert_commit() {
    let ctx = egui::Context::default();
    let mut capsule = BorderlessCapsule::default();
    let mut frame = sample_frame();
    frame.state.phase = "polishing".into();
    let mut action = CapsuleAction::None;
    let input = || egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
        events: vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
        ..Default::default()
    };
    openless_capsule::run_pass(&ctx, input(), |ui| {
        action = capsule.show(ui, &frame, false, true);
    });
    assert!(matches!(action, CapsuleAction::Cancel));
    openless_capsule::run_pass(&ctx, input(), |ui| {
        action = capsule.show(ui, &frame, false, true);
    });
    assert!(matches!(action, CapsuleAction::None));
    frame.session_id = "other-session".into();
    frame.state.phase = "inserting".into();
    openless_capsule::run_pass(&ctx, input(), |ui| {
        action = capsule.show(ui, &frame, false, true);
    });
    assert!(matches!(action, CapsuleAction::None));
}

#[test]
fn actual_renderer_hides_cancel_and_rejects_both_click_targets_during_commit() {
    for (phase, x, should_cancel) in [
        ("inserting", 136.0, false),
        ("inserting", 324.0, false),
        ("polishing", 136.0, true),
        ("polishing", 324.0, false),
    ] {
        let ctx = egui::Context::default();
        let mut capsule = BorderlessCapsule::default();
        let mut frame = sample_frame();
        frame.state.phase = phase.into();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
            events: vec![
                egui::Event::PointerMoved(pos2(x, 120.0)),
                egui::Event::PointerButton {
                    pos: pos2(x, 120.0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
                egui::Event::PointerButton {
                    pos: pos2(x, 120.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ],
            ..Default::default()
        };
        // egui registers hit rectangles on its first layout pass.
        openless_capsule::run_pass(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
                ..Default::default()
            },
            |ui| {
                capsule.show(ui, &frame, false, true);
            },
        );
        let mut action = CapsuleAction::None;
        let output = openless_capsule::run_pass(&ctx, input, |ui| {
            action = capsule.show(ui, &frame, false, true);
        });
        assert_eq!(
            matches!(action, CapsuleAction::Cancel),
            should_cancel,
            "{phase} click at {x}"
        );
        assert!(!matches!(action, CapsuleAction::Confirm));
        if phase == "inserting" {
            let (cancel, _) = targets(pos2(230.0, 120.0));
            assert!(
                !output
                    .shapes
                    .iter()
                    .any(|shape| shape.shape.visual_bounding_rect().intersects(cancel)),
                "commit paints no cancel glyph"
            );
        }
    }
}

#[test]
fn processing_is_indeterminate_not_an_audio_meter_and_respects_reduce_motion() {
    assert_eq!(
        activity_points(0.0, 1.0, 1, false, true),
        activity_points(1.0, 1.0, 1, false, true)
    );
    assert_ne!(
        activity_points(0.0, 1.0, 1, false, true),
        activity_points(0.0, 2.0, 1, false, true)
    );
    assert_eq!(
        activity_points(0.0, 1.0, 1, true, true),
        activity_points(0.0, 2.0, 1, true, true)
    );
    let wave = wave_points(1.0, 0.0, 0, false);
    assert_eq!(wave.last().unwrap()[0] - wave.first().unwrap()[0], 128.0);
}

#[test]
fn renderer_uses_graphics_without_recording_or_processing_labels() {
    for phase in ["recording", "transcribing", "polishing", "inserting"] {
        let ctx = egui::Context::default();
        let mut capsule = BorderlessCapsule::default();
        let mut frame = sample_frame();
        frame.state.phase = phase.into();
        let output = openless_capsule::run_pass(&ctx, egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0,158.0))),
            ..Default::default()
        }, |ui| { capsule.show(ui, &frame, false, true); });
        assert!(!output.shapes.iter().any(|shape| matches!(shape.shape, Shape::Text(_))), "{phase} draws no redundant labels");
        if phase != "recording" {
            assert!(output.shapes.iter().any(|shape| match &shape.shape {
                Shape::LineSegment { points, .. } => (points[1].x - points[0].x).abs() >= 124.0 && points[0].y == points[1].y,
                _ => false,
            }), "{phase} draws the compact progress rail");
        }
    }
}
