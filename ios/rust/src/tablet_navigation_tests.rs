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
fn crop_and_export_are_independently_reachable_in_compact_header() {
    for size in [vec2(320., 600.), vec2(360., 600.), vec2(768., 1024.)] {
        let ctx = egui::Context::default();
        style(&ctx);
        let screen = Rect::from_min_size(pos2(0., 0.), size);
        let layout = TabletLayout::new(screen, false, false);
        let bar = layout.header;
        let narrow = bar.width() < 336.;
        let compact = bar.width() < 660.;
        let gap = if narrow { 4. } else { 8. };
        let mask_width = if compact { 44. } else { 90. };
        let crop_width = if narrow {
            44.
        } else if compact {
            52.
        } else {
            76.
        };
        let lens_width = if compact { 44. } else { 101. };
        let export_width = if narrow {
            44.
        } else if compact {
            52.
        } else {
            78.
        };
        let crop_x = bar.right() - mask_width - gap - crop_width / 2.;
        let export_x = crop_x - crop_width / 2. - 2. * gap - lens_width - export_width / 2.;
        let y = if bar.height() > 54. {
            bar.bottom() - 22.
        } else {
            bar.center().y
        };
        let frame = |events, cropping: bool| {
            let mut action = None;
            let _ = ctx.run_ui(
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
                        !cropping,
                        cropping,
                    );
                },
            );
            action
        };
        frame(vec![], false);
        for (x, export) in [(crop_x, false), (export_x, true)] {
            let pos = pos2(x, y);
            assert!(bar.contains(pos));
            frame(
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                false,
            );
            let action = frame(
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                false,
            );
            assert!(
                if export {
                    matches!(action, Some(HeaderAction::Export))
                } else {
                    matches!(action, Some(HeaderAction::ToggleCrop))
                },
                "{size:?} export={export}"
            );
        }
        let pos = pos2(export_x, y);
        frame(
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            true,
        );
        assert!(frame(
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE
            }],
            true
        )
        .is_none());
    }
}
