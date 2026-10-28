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
fn bars_follow_real_audio_and_reduce_motion_freezes_time() {
    let peak = |samples: Vec<[f32; 2]>| samples.into_iter().map(|p| p[0]).fold(0.0_f32, f32::max);
    assert!(
        peak(bar_samples(0.8, 0.0, 0.0, false)) > peak(bar_samples(0.0, 0.0, 0.0, false)) * 3.0
    );
    assert_eq!(
        bar_samples(0.5, 0.0, 0.0, true),
        bar_samples(0.5, 50.0, 0.0, true)
    );
    assert_eq!(
        bar_samples(0.0, 1.0, 1.0, false),
        bar_samples(1.0, 1.0, 1.0, false)
    );
    assert_eq!(
        bar_samples(0.0, 0.0, 1.0, true),
        bar_samples(0.0, 50.0, 1.0, true)
    );
    assert_ne!(
        bar_samples(0.0, 0.0, 1.0, false),
        bar_samples(0.0, 0.5, 1.0, false)
    );
    assert!(bar_samples(f32::NAN, 0.0, 0.0, false)
        .iter()
        .flatten()
        .all(|v| v.is_finite()));
}
#[test]
fn phase_switch_settles_continuously_and_reduced_motion_is_immediate() {
    let mut blend = 0.0;
    for _ in 0..18 {
        let next = approach(blend, 1.0, 1.0 / 60.0, false);
        assert!(next > blend && next - blend < 0.14);
        blend = next;
    }
    assert!(blend > 0.9 && blend < 1.0);
    assert_eq!(approach(0.0, 1.0, 0.016, true), 1.0);
    assert_eq!(approach(0.0, 1.0, 0.0, false), 0.0);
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
fn silver_renderer_draws_shell_and_finishes_only_once() {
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
        output
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape, Shape::Mesh(_))),
        "silver capsule paints its material shell"
    );
    let shell = output
        .shapes
        .iter()
        .find(|shape| matches!(shape.shape, Shape::Mesh(_)))
        .unwrap()
        .shape
        .visual_bounding_rect();
    assert!((shell.width() - 136.0).abs() < 0.1);
    assert!((shell.height() - 30.0).abs() < 0.1);
    let click = || {
        vec![
            egui::Event::PointerMoved(pos2(290.0, 120.0)),
            egui::Event::PointerButton {
                pos: pos2(290.0, 120.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerButton {
                pos: pos2(290.0, 120.0),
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
        ("inserting", 170.0, false),
        ("inserting", 290.0, false),
        ("polishing", 170.0, true),
        ("polishing", 290.0, false),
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
            // Shell overlaps both control slots; only the short X strokes indicate cancel.
            assert!(
                !output.shapes.iter().any(|shape| match &shape.shape {
                    Shape::LineSegment { points, .. } =>
                        (points[0].x - 166.0).abs() < 0.1 && (points[1].x - 174.0).abs() < 0.1,
                    _ => false,
                }),
                "commit paints no cancel glyph"
            );
        }
    }
}

#[test]
fn renderer_uses_one_stable_shell_and_bars_in_all_active_phases() {
    for phase in ["recording", "transcribing", "polishing", "inserting"] {
        let ctx = egui::Context::default();
        let mut capsule = BorderlessCapsule::default();
        let mut frame = sample_frame();
        frame.state.phase = phase.into();
        let output = openless_capsule::run_pass(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
                ..Default::default()
            },
            |ui| {
                capsule.show(ui, &frame, false, true);
            },
        );
        assert!(!output
            .shapes
            .iter()
            .any(|s| matches!(s.shape, Shape::Text(_))));
        assert!(output
            .shapes
            .iter()
            .any(|s| matches!(s.shape, Shape::Mesh(_))));
        if phase == "recording" {
            assert_eq!(
                output
                    .shapes
                    .iter()
                    .filter(|s| match &s.shape {
                        Shape::Rect(r) => (r.rect.width() - 1.5).abs() < 0.1,
                        _ => false,
                    })
                    .count(),
                31
            );
        } else {
            assert!(
                output.shapes.iter().any(|s| match &s.shape {
                    Shape::Rect(r) =>
                        (r.rect.width() - 76.0).abs() < 0.1 && (r.rect.height() - 2.5).abs() < 0.1,
                    _ => false,
                }),
                "{phase} paints a continuous progress track"
            );
        }
    }
}

#[test]
fn progress_is_left_anchored_monotonic_and_completes_only_on_success() {
    let ctx = egui::Context::default();
    let mut capsule = BorderlessCapsule::default();
    let mut frame = sample_frame();
    let mut previous = 0.0;
    for phase in ["transcribing", "polishing", "inserting", "completed"] {
        frame.state.phase = phase.into();
        for _ in 0..3 {
            let output = openless_capsule::run_pass(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
                    ..Default::default()
                },
                |ui| {
                    capsule.show(ui, &frame, false, true);
                },
            );
            assert!(capsule.progress >= previous);
            assert_eq!(capsule.progress, processing_progress(phase));
            assert_eq!(capsule.progress == 1.0, phase == "completed");
            assert!(output.shapes.iter().any(|s| match &s.shape {
                Shape::Rect(r) =>
                    (r.rect.left() - 204.0).abs() < 0.1
                        && (r.rect.width() - 76.0 * capsule.progress).abs() < 0.1
                        && (r.rect.height() - 2.5).abs() < 0.1,
                _ => false,
            }));
            previous = capsule.progress;
        }
    }
    frame.session_id = "next".into();
    frame.state.phase = "recording".into();
    openless_capsule::run_pass(&ctx, Default::default(), |ui| {
        capsule.show(ui, &frame, false, true);
    });
    assert_eq!(capsule.progress, 0.0);
    assert_eq!(processing_progress("failed"), 0.0);
    assert_eq!(processing_progress("cancelled"), 0.0);
}
