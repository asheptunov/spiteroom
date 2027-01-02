use super::*;
use crate::app::Shown;
use rpe_core::{Crop, Orientation};

#[test]
fn export_size_follows_current_crop_and_orientation_even_with_a_stale_preview() {
    let mut app = PreviewApp::from_path("photo.ARW".into());
    app.shown = Some(Shown {
        id: 0,
        interactive: false,
        screen_proof: false,
        crop: None,
        oriented_size: (4000, 6000),
        orientation: Some(Orientation::Rotate90),
    });
    app.edits.working_mut().orientation = Some(Orientation::Rotate180);
    app.edits.working_mut().crop = Some(Crop {
        x: 0.1,
        y: 0.1,
        width: 0.5,
        height: 0.6,
        angle: 4.0,
    });
    assert_eq!(app.export_dimensions(), Some((3000, 2400)));
}

#[test]
fn versions_and_export_modals_block_develop_navigation() {
    use eframe::{egui, App};
    let mut app = PreviewApp::from_path("photo.ARW".into());
    let ctx = egui::Context::default();
    let input = || egui::RawInput {
        events: vec![egui::Event::Key {
            key: egui::Key::ArrowRight,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    app.raw_input_hook(&ctx, &mut input());
    assert_eq!(app.keyboard_command.len(), 1);
    app.export_options = true;
    app.raw_input_hook(&ctx, &mut input());
    assert!(app.keyboard_command.is_empty());
    app.export_options = false;
    app.versions.open(&app.edits);
    app.raw_input_hook(&ctx, &mut input());
    assert!(app.keyboard_command.is_empty());
}
