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
fn bars_follow_recent_real_audio_without_idle_animation() {
    assert_eq!(bar_samples(&[0.0; 10]), vec![2.5; 10]);
    let mut levels = [0.0; 10];
    levels[5] = 0.5;
    let bars = bar_samples(&levels);
    assert!(bars[5] > bars[0] * 3.0);
    assert!(bar_samples(&[f32::NAN; 10]).iter().all(|v| v.is_finite()));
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
fn action_targets_match_shell_height_and_do_not_overlap() {
    let (cancel, confirm) = targets(egui::pos2(230.0, 100.0), EXPANDED_WIDTH);
    assert!(cancel.width() >= SHELL_HEIGHT && cancel.height() >= SHELL_HEIGHT);
    assert!(confirm.width() >= SHELL_HEIGHT && confirm.height() >= SHELL_HEIGHT);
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
fn transparent_host_margin_and_rounded_corners_do_not_own_mouse_clicks() {
    let ctx = egui::Context::default();
    let mut capsule = BorderlessCapsule::default();
    let frame = sample_frame();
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
    let passes = |point| {
        crate::pointer_region::mouse_passthrough(&frame, Some(point), capsule.pointer_region())
    };
    assert!(
        !passes(pos2(230.0, 120.0)),
        "visible shell accepts the original OS click"
    );
    assert!(
        passes(pos2(20.0, 20.0)),
        "transparent window margin lets the lower app receive the click"
    );
    assert!(
        passes(pos2(193.0, 103.0)),
        "a rounded corner is transparent even inside the shell bounding box"
    );
    assert!(
        passes(pos2(270.0, 120.0)),
        "collapsed shell must not claim the maximum expanded area"
    );
}
#[test]
fn polled_hover_expands_without_window_events_and_never_synthesizes_a_click() {
    let ctx = egui::Context::default();
    let mut capsule = BorderlessCapsule::default();
    let frame = sample_frame();
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
        ..Default::default()
    };
    crate::pointer_region::refresh_hover(&mut input, Some(pos2(230.0, 120.0)));
    let mut action = CapsuleAction::None;
    openless_capsule::run_pass(&ctx, input, |ui| {
        action = capsule.show(ui, &frame, false, true);
    });
    assert_eq!(
        action,
        CapsuleAction::None,
        "observing a pointer must never create a button press"
    );
    assert_eq!(
        capsule.pointer_region().unwrap().rect.width(),
        EXPANDED_WIDTH,
        "hover still works while AppKit is passing real events through"
    );
    let mut outside = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
        ..Default::default()
    };
    crate::pointer_region::refresh_hover(&mut outside, None);
    openless_capsule::run_pass(&ctx, outside, |ui| {
        capsule.show(ui, &frame, false, true);
    });
    assert_eq!(
        capsule.pointer_region().unwrap().rect.width(),
        COMPACT_WIDTH,
        "moving away clears stale hover even without a real MouseExited event"
    );
}
#[test]
fn polled_pointer_only_expands_from_the_current_visible_rounded_shell() {
    for reduced in [false, true] {
        for outside in [pos2(270.0, 120.0), pos2(193.0, 103.0)] {
            let ctx = egui::Context::default();
            let mut capsule = BorderlessCapsule::default();
            let frame = sample_frame();
            let mut time = 0.0;
            let mut render = |point, capsule: &mut BorderlessCapsule| {
                time += 0.016;
                let mut input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
                    time: Some(time),
                    ..Default::default()
                };
                crate::pointer_region::refresh_hover(&mut input, point);
                openless_capsule::run_pass(&ctx, input, |ui| {
                    assert_eq!(
                        capsule.show(ui, &frame, false, reduced),
                        CapsuleAction::None
                    );
                });
            };
            render(None, &mut capsule);
            for _ in 0..64 {
                render(Some(outside), &mut capsule);
                assert_eq!(capsule.pointer_region().unwrap().rect.width(), COMPACT_WIDTH,
                    "hovering transparent margin or rounded corner must never expand into the lower app's click area");
                assert!(crate::pointer_region::mouse_passthrough(
                    &frame,
                    Some(outside),
                    capsule.pointer_region()
                ));
            }
            for _ in 0..64 {
                render(Some(pos2(230.0, 120.0)), &mut capsule);
            }
            assert!(
                capsule.pointer_region().unwrap().rect.width() > EXPANDED_WIDTH - 0.1,
                "entering the visible shell still expands the controls"
            );
            for _ in 0..64 {
                render(Some(pos2(292.0, 120.0)), &mut capsule);
            }
            assert!(capsule.pointer_region().unwrap().rect.width() < COMPACT_WIDTH + 0.1,
                "leaving the visible expanded shell collapses it even inside the old hover rectangle");
        }
    }
}
#[test]
fn native_mouse_ownership_follows_the_shell_during_expansion_and_terminal_states() {
    let ctx = egui::Context::default();
    let mut capsule = BorderlessCapsule::default();
    let frame = sample_frame();
    let input = |time, hover| egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
        time: Some(time),
        events: if hover {
            vec![egui::Event::PointerMoved(pos2(230.0, 120.0))]
        } else {
            vec![]
        },
        ..Default::default()
    };
    openless_capsule::run_pass(&ctx, input(0.0, false), |ui| {
        capsule.show(ui, &frame, false, false);
    });
    openless_capsule::run_pass(&ctx, input(0.016, true), |ui| {
        capsule.show(ui, &frame, false, false);
    });
    assert!(!crate::pointer_region::mouse_passthrough(
        &frame,
        Some(pos2(266.0, 120.0)),
        capsule.pointer_region()
    ));
    assert!(
        crate::pointer_region::mouse_passthrough(
            &frame,
            Some(pos2(272.0, 120.0)),
            capsule.pointer_region()
        ),
        "future expanded width does not intercept clicks before it is painted"
    );
    openless_capsule::run_pass(&ctx, input(0.032, true), |ui| {
        capsule.show(ui, &frame, false, true);
    });
    assert!(
        !crate::pointer_region::mouse_passthrough(
            &frame,
            Some(pos2(287.0, 120.0)),
            capsule.pointer_region()
        ),
        "newly visible expanded edge accepts the OS event"
    );
    for state in 0..3 {
        let mut inactive = frame.clone();
        match state {
            0 => inactive.interactive = false,
            1 => inactive.leaving = true,
            _ => inactive.state.selection_polish = true,
        }
        assert!(crate::pointer_region::mouse_passthrough(
            &inactive,
            Some(pos2(230.0, 120.0)),
            capsule.pointer_region()
        ));
    }
    assert!(crate::pointer_region::mouse_passthrough(
        &frame,
        None,
        capsule.pointer_region()
    ));
}
#[test]
fn compact_renderer_draws_flat_shell_and_finishes_only_once() {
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
            .any(|s| matches!(s.shape, Shape::Mesh(_))),
        "flat shell has no metallic gradient mesh"
    );
    assert!(output.shapes.iter().any(|s| match &s.shape {
        Shape::Rect(r) =>
            (r.rect.width() - COMPACT_WIDTH).abs() < 0.1
                && (r.rect.height() - SHELL_HEIGHT).abs() < 0.1,
        _ => false,
    }));
    openless_capsule::run_pass(
        &ctx,
        input(vec![egui::Event::PointerMoved(pos2(230.0, 120.0))]),
        |ui| {
            capsule.show(ui, &frame, false, true);
        },
    );
    let click = || {
        vec![
            egui::Event::PointerMoved(pos2(269.5, 120.0)),
            egui::Event::PointerButton {
                pos: pos2(269.5, 120.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
            egui::Event::PointerButton {
                pos: pos2(269.5, 120.0),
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
        ("inserting", 190.5, false),
        ("inserting", 269.5, false),
        ("polishing", 190.5, true),
        ("polishing", 269.5, false),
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
        // Enter the currently visible shell to reveal controls, while egui
        // registers their hit rectangles on its first layout pass.
        openless_capsule::run_pass(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
                events: vec![egui::Event::PointerMoved(pos2(230.0, 120.0))],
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
                    Shape::LineSegment { .. } => true,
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
        assert!(output.shapes.iter().any(|s| match &s.shape {
            Shape::Rect(r) =>
                (r.rect.width() - COMPACT_WIDTH).abs() < 0.1
                    && (r.rect.height() - SHELL_HEIGHT).abs() < 0.1,
            _ => false,
        }));
        if phase == "recording" {
            assert_eq!(
                output
                    .shapes
                    .iter()
                    .filter(|s| match &s.shape {
                        Shape::Rect(r) => (r.rect.width() - 2.0).abs() < 0.1,
                        _ => false,
                    })
                    .count(),
                10
            );
        } else {
            assert!(
                output.shapes.iter().any(|s| match &s.shape {
                    Shape::Rect(r) =>
                        (r.rect.width() - 46.0).abs() < 0.1 && (r.rect.height() - 2.5).abs() < 0.1,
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
                    (r.rect.left() - 207.0).abs() < 0.1
                        && (r.rect.width() - 46.0 * capsule.progress).abs() < 0.1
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

#[test]
fn hover_reveals_round_actions_and_expands_the_same_shell() {
    let ctx = egui::Context::default();
    let mut capsule = BorderlessCapsule::default();
    let output = openless_capsule::run_pass(
        &ctx,
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
            events: vec![egui::Event::PointerMoved(pos2(230.0, 120.0))],
            ..Default::default()
        },
        |ui| {
            capsule.show(ui, &sample_frame(), false, true);
        },
    );
    assert!(output.shapes.iter().any(|s| match &s.shape {
        Shape::Rect(r) =>
            (r.rect.width() - EXPANDED_WIDTH).abs() < 0.1
                && (r.rect.height() - SHELL_HEIGHT).abs() < 0.1,
        _ => false,
    }));
    assert!(output.shapes.iter().any(|s| match &s.shape {
        Shape::Circle(c) => c.center == pos2(269.5, 120.0) && c.radius == 12.0 && c.fill.a() > 240,
        _ => false,
    }));
}

fn animated_input(time: f64, events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(460.0, 158.0))),
        time: Some(time),
        events,
        ..Default::default()
    }
}

fn pointer_click(point: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(point),
        egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        },
        egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        },
    ]
}

#[test]
fn quick_click_on_compact_shell_does_not_activate_hidden_actions() {
    for x in [190.0, 270.0] {
        let ctx = egui::Context::default();
        let mut capsule = BorderlessCapsule::default();
        let frame = sample_frame();
        openless_capsule::run_pass(&ctx, animated_input(0.0, vec![]), |ui| {
            capsule.show(ui, &frame, false, false);
        });
        let mut action = CapsuleAction::None;
        openless_capsule::run_pass(
            &ctx,
            animated_input(0.016, pointer_click(pos2(x, 120.0))),
            |ui| action = capsule.show(ui, &frame, false, false),
        );
        assert!(
            matches!(action, CapsuleAction::None),
            "a click at {x} must only reveal the controls, not activate an invisible action"
        );
    }
}

#[test]
fn animated_actions_keep_shell_sized_targets_centered_on_the_drawn_buttons() {
    for confirm in [false, true] {
        let ctx = egui::Context::default();
        // Measure the declared 34pt target without egui's optional pointer tolerance.
        ctx.style_mut_of(egui::Theme::Light, |style| {
            style.interaction.interact_radius = 0.0
        });
        ctx.style_mut_of(egui::Theme::Dark, |style| {
            style.interaction.interact_radius = 0.0
        });
        let mut capsule = BorderlessCapsule::default();
        let frame = sample_frame();
        openless_capsule::run_pass(&ctx, animated_input(0.0, vec![]), |ui| {
            capsule.show(ui, &frame, false, false);
        });
        let mut drawn_center = None;
        for step in 1..=18 {
            let output = openless_capsule::run_pass(
                &ctx,
                animated_input(
                    step as f64 * 0.02,
                    vec![egui::Event::PointerMoved(pos2(230.0, 120.0))],
                ),
                |ui| {
                    capsule.show(ui, &frame, false, false);
                },
            );
            drawn_center = output.shapes.iter().find_map(|shape| match &shape.shape {
                Shape::Circle(circle)
                    if circle.radius == 12.0
                        && circle.fill.a() > 100
                        && (circle.center.x > 230.0) == confirm =>
                {
                    Some(circle.center)
                }
                _ => None,
            });
        }
        // 16pt from the drawn center uses the extra padding of its 34pt target.
        let point = drawn_center.expect("expanded action is visible")
            + vec2(if confirm { -16.0 } else { 16.0 }, 0.0);
        let mut action = CapsuleAction::None;
        openless_capsule::run_pass(&ctx, animated_input(0.38, pointer_click(point)), |ui| {
            action = capsule.show(ui, &frame, false, false);
        });
        assert!(
            matches!(action, CapsuleAction::Confirm) && confirm
                || matches!(action, CapsuleAction::Cancel) && !confirm,
            "the click target must move with the visible action while the shell expands"
        );
    }
}

fn key_press(key: egui::Key) -> Vec<egui::Event> {
    [true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Default::default(),
        })
        .collect()
}

#[test]
fn tab_and_enter_can_activate_both_actions_before_the_animation_settles() {
    for tabs in [1, 2] {
        let ctx = egui::Context::default();
        let mut capsule = BorderlessCapsule::default();
        let frame = sample_frame();
        openless_capsule::run_pass(&ctx, animated_input(0.0, vec![]), |ui| {
            capsule.show(ui, &frame, false, false);
        });
        for step in 1..=tabs {
            openless_capsule::run_pass(
                &ctx,
                animated_input(step as f64 * 0.016, key_press(egui::Key::Tab)),
                |ui| {
                    capsule.show(ui, &frame, false, false);
                },
            );
        }
        let mut action = CapsuleAction::None;
        openless_capsule::run_pass(
            &ctx,
            animated_input((tabs + 1) as f64 * 0.016, key_press(egui::Key::Enter)),
            |ui| action = capsule.show(ui, &frame, false, false),
        );
        assert!(
            matches!(action, CapsuleAction::Cancel) && tabs == 1
                || matches!(action, CapsuleAction::Confirm) && tabs == 2,
            "Tab navigation and Enter must remain available during expansion"
        );
    }
}
