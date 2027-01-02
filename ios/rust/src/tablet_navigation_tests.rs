use super::*;

#[test]
fn navigation_has_touch_targets_outside_photo_and_adjustments() {
    for size in [vec2(1024.0, 768.0), vec2(768.0, 1024.0), vec2(360.0, 600.0)] {
        let content = Rect::from_min_size(pos2(0.0, 0.0), size);
        for adjustments in [false, true] {
            let layout = TabletLayout::new(content, adjustments, true);
            let row = layout.navigation.unwrap();
            assert!(layout.canvas.is_positive());
            assert!(row.height() >= 44.0 && row.width() >= 96.0);
            assert!(!row.intersects(layout.canvas));
            assert!(!row.intersects(layout.header));
            if let Some(panel) = layout.panel {
                assert!(!row.intersects(panel.rect));
            }
            assert!(content.contains_rect(row));
        }
    }
}

#[test]
fn navigation_controls_enable_only_existing_adjacent_photos() {
    let ctx = egui::Context::default();
    let content = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
    let layout = TabletLayout::new(content, true, true);
    let row = layout.navigation.unwrap();
    let frame = |events| {
        let raw = egui::RawInput {
            screen_rect: Some(content),
            events,
            ..Default::default()
        };
        let mut action = None;
        let _ = ctx.run_ui(raw, |ui| {
            action = layout.navigation(
                ui,
                Navigation {
                    previous: false,
                    next: true,
                },
            );
        });
        action
    };
    frame(vec![]);
    for (x, expected) in [
        (row.center().x - 55.0, None),
        (row.center().x + 55.0, Some(Direction::Next)),
    ] {
        let pos = pos2(x, row.center().y);
        assert_eq!(
            frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }
            ]),
            None
        );
        assert_eq!(
            frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]),
            expected
        );
    }
}

#[test]
fn crop_modal_actions_are_reachable_in_side_panel_and_bottom_sheet() {
    use super::super::{crop_edit::CropEdit, crop_ui::Command, edit_history::EditHistory};
    for size in [vec2(1194., 834.), vec2(834., 1194.), vec2(360., 600.)] {
        let ctx = egui::Context::default();
        style(&ctx);
        let content = Rect::from_min_size(pos2(0., 0.), size);
        let layout = TabletLayout::new(content, true, false);
        let panel = layout.panel.unwrap();
        assert!(!panel.rect.intersects(layout.canvas));
        let mut history = EditHistory::default();
        let mut edit = CropEdit::new(&mut history);
        let mut frame = |events| {
            let mut command = Command::Continue;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(content),
                    events,
                    ..Default::default()
                },
                |ui| {
                    command = panel.show_crop(ui, &mut edit, &mut history, 4. / 3., true);
                },
            );
            command
        };
        frame(vec![]);
        let apply = panel.rect.right_top() + vec2(-44., 29.);
        frame(vec![
            egui::Event::PointerMoved(apply),
            egui::Event::PointerButton {
                pos: apply,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        assert!(
            matches!(
                frame(vec![egui::Event::PointerButton {
                    pos: apply,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE
                }]),
                Command::Apply
            ),
            "Apply at {size:?}"
        );
        let cancel = apply - vec2(74., 0.);
        frame(vec![
            egui::Event::PointerMoved(cancel),
            egui::Event::PointerButton {
                pos: cancel,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        assert!(
            matches!(
                frame(vec![egui::Event::PointerButton {
                    pos: cancel,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE
                }]),
                Command::Cancel
            ),
            "Cancel at {size:?}"
        );
    }
}

#[test]
fn tools_menu_reaches_each_action_in_compact_header() {
    for size in [vec2(320., 600.), vec2(360., 600.), vec2(768., 1024.)] {
        let ctx = egui::Context::default();
        style(&ctx);
        let screen = Rect::from_min_size(pos2(0., 0.), size);
        let layout = TabletLayout::new(screen, false, false);
        let staged = std::cell::Cell::new(false);
        let frame = |events, cropping: bool| {
            let mut action = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = layout.header(
                        ui,
                        "RAW.ARW",
                        Some([6000, 4000]),
                        Zoom::Fit,
                        None,
                        true,
                        false,
                        false,
                        false,
                        !cropping,
                        cropping,
                        true,
                        staged.get(),
                    );
                },
            );
            (action, output)
        };
        let click = |pos, cropping| {
            let event = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(pos), event(true)], cropping);
            frame(vec![event(false)], cropping).0
        };
        let point = |output: egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .rev()
                .find_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                        let point = text.visual_bounding_rect().center();
                        shape.clip_rect.contains(point).then_some(point)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing {label} at {size:?}"))
        };
        for (label, expected) in [
            ("Adjust", HeaderAction::ToggleAdjustments),
            ("Masking", HeaderAction::ToggleMasking),
            ("Crop", HeaderAction::ToggleCrop),
            ("Soft proof", HeaderAction::ToggleSoftProof),
            ("Versions", HeaderAction::Versions),
            ("Info", HeaderAction::Info),
            ("Export", HeaderAction::Export),
        ] {
            frame(vec![], false);
            let menu = point(frame(vec![], false).1, "Tools ...");
            click(menu, false);
            frame(vec![], false);
            let option = point(frame(vec![], false).1, label);
            assert!(screen.contains(option));
            assert_eq!(click(option, false), Some(expected), "{size:?} {label}");
        }
        staged.set(true);
        frame(vec![], false);
        let menu = point(frame(vec![], false).1, "Tools ...");
        click(menu, false);
        frame(vec![], false);
        let option = point(frame(vec![], false).1, "Info");
        assert!(
            click(option, false).is_none(),
            "Info must wait for an active mask draft"
        );
    }
}
