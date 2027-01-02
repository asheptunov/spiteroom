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
