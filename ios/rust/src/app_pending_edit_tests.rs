use super::*;
use crate::app::crop_edit::CropEdit;
use eframe::egui::{epaint::Shape, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

fn text_point(shape: &Shape, clip: Rect, label: &str) -> Option<Pos2> {
    match shape {
        Shape::Text(text) if text.galley.text() == label => {
            let point = text.visual_bounding_rect().center();
            clip.contains(point).then_some(point)
        }
        Shape::Vec(shapes) => shapes
            .iter()
            .find_map(|shape| text_point(shape, clip, label)),
        _ => None,
    }
}

fn click(app: &mut PreviewApp, label: &str, width: f32) {
    let context = egui::Context::default();
    tablet::style(&context);
    let mut frame = |events| {
        context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 760.))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show_inside(ui, |_| {});
                app.pending_edit_dialog(&context);
            },
        )
    };
    frame(Vec::new());
    let output = frame(Vec::new());
    let point = output
        .shapes
        .iter()
        .rev()
        .find_map(|shape| text_point(&shape.shape, shape.clip_rect, label))
        .unwrap_or_else(|| panic!("no visible {label}"));
    let event = |pressed| Event::PointerButton {
        pos: point,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::default(),
    };
    frame(vec![Event::PointerMoved(point), event(true)]);
    frame(vec![event(false)]);
}

fn dirty_crop() -> PreviewApp {
    let mut app = PreviewApp::from_path(Default::default());
    app.panel = PanelMode::Crop;
    app.crop_edit = Some(CropEdit::new(&mut app.edits));
    app.edits.working_mut().crop = Some(rpe_core::Crop {
        x: 0.1,
        width: 0.8,
        ..Default::default()
    });
    assert!(app.edits.commit_as(DevelopAction::Crop));
    app
}

#[test]
fn dirty_crop_leave_buttons_cancel_apply_and_discard_with_undo() {
    for width in [390., 820.] {
        let mut app = dirty_crop();
        let edited = app.edits.working().clone();
        assert!(!app.request_leave(Leave::Gallery));
        click(&mut app, "Cancel", width);
        assert!(app.leave.is_none());
        assert!(app.ready_leave.is_none());
        assert!(app.crop_edit.is_some());
        assert_eq!(app.edits.working(), &edited);
        assert!(!app.request_leave(Leave::Gallery));
        click(&mut app, "Discard", width);
        assert!(matches!(app.ready_leave, Some(Leave::Gallery)));
        assert!(app.crop_edit.is_none());
        assert!(app.edits.working().crop.is_none());
        assert!(app.edits.undo());
        assert_eq!(app.edits.working(), &edited);
        let mut app = dirty_crop();
        assert!(!app.request_leave(Leave::Photo(42)));
        click(&mut app, "Apply", width);
        assert!(matches!(app.ready_leave, Some(Leave::Photo(42))));
        assert_eq!(app.edits.working(), &edited);
    }
}

#[test]
fn mask_discard_reverts_whole_mode_as_one_undoable_step() {
    let mut app = PreviewApp::from_path(Default::default());
    app.toggle_panel(PanelMode::Masking);
    app.edits
        .working_mut()
        .masks
        .push(rpe_core::Mask::from_geometry(
            rpe_core::MaskGeometry::Linear {
                start: [0., 0.],
                end: [1., 1.],
            },
        ));
    assert!(app.edits.commit_as(DevelopAction::Mask));
    assert!(!app.request_leave(Leave::Photo(9)));
    click(&mut app, "Discard", 390.);
    assert!(app.edits.working().masks.is_empty());
    assert!(app.edits.undo());
    assert_eq!(app.edits.working().masks.len(), 1);
    assert!(matches!(app.ready_leave, Some(Leave::Photo(9))));
}
