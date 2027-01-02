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
        assert!(app.modal_open());
        assert!(!app.request_leave(Leave::Photo(43)));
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

#[test]
fn pending_brush_and_shape_survive_cancel_then_apply() {
    use crate::app::canvas_input::ToolPointer;
    use rpe_core::develop::{Mask, MaskGeometry};
    let image = Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(400., 200.));
    for geometry in [
        MaskGeometry::Brush { strokes: vec![] },
        MaskGeometry::Linear {
            start: [0.2, 0.2],
            end: [0.8, 0.8],
        },
    ] {
        let brush = matches!(geometry, MaskGeometry::Brush { .. });
        let mut app = PreviewApp::from_path(Default::default());
        app.edits
            .working_mut()
            .masks
            .push(Mask::from_geometry(geometry));
        assert!(app.edits.commit());
        let baseline = app.edits.working().clone();
        app.toggle_panel(PanelMode::Masking);
        app.masking.refresh_selection(app.edits.working());
        let events = vec![
            ToolPointer::Start {
                position: egui::pos2(80., 40.),
                force: None,
            },
            ToolPointer::Move {
                position: egui::pos2(120., 60.),
                force: None,
            },
        ];
        if brush {
            app.masking
                .brush_events(&mut app.edits, image, (400, 200), events);
        } else {
            app.masking
                .shape_events(&mut app.edits, image, (400, 200), events);
        }
        assert!(app.masking.has_draft());
        assert_eq!(app.edits.working(), &baseline);
        app.toggle_panel(PanelMode::Adjust);
        assert!(app.panel == PanelMode::Masking);
        app.enter_crop();
        assert!(app.crop_edit.is_none());
        assert!(app.masking.has_draft());
        assert!(!app.request_leave(Leave::Gallery));
        click(&mut app, "Cancel", 390.);
        assert!(app.masking.has_draft());
        assert!(!app.request_leave(Leave::Gallery));
        click(&mut app, "Apply", 390.);
        assert!(!app.masking.has_draft());
        assert!(matches!(app.ready_leave, Some(Leave::Gallery)));
        assert_ne!(app.edits.working(), &baseline);
        assert!(app.edits.undo());
        assert_eq!(app.edits.working(), &baseline);
    }
}

#[test]
fn failed_leave_retry_continues_once_and_discard_returns_to_editor() {
    use std::rc::Rc;
    for retry in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("fixture.dng");
        std::fs::write(
            &photo,
            rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
        )
        .unwrap();
        let path = dir.path().join("catalog.rpedb");
        let catalog = Rc::new(rpe_catalog::Catalog::open(&path).unwrap());
        let id =
            rpe_catalog::import::import_files(&catalog, &[photo], rpe_catalog::RollPolicy::First)
                .unwrap()
                .imported[0];
        let asset = catalog.get(id).unwrap().unwrap();
        let mut app = PreviewApp::from_path(Default::default());
        app.edits =
            crate::app::edit_history::EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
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
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        assert!(!app.request_leave(Leave::Gallery));
        click(&mut app, "Discard", 390.);
        assert!(app.edits.save_failed());
        assert!(app.leave_choice.is_some());
        db.execute_batch("DROP TRIGGER refuse_history;").unwrap();
        click(&mut app, if retry { "Retry" } else { "Discard edit" }, 390.);
        assert!(
            !app.edits.save_failed(),
            "retry={retry}, error={:?}",
            app.edits.error()
        );
        assert!(app.leave.is_none());
        assert!(app.leave_choice.is_none());
        if retry {
            assert!(matches!(app.ready_leave, Some(Leave::Gallery)));
            assert!(app.edits.working().masks.is_empty());
        } else {
            assert!(app.ready_leave.is_none());
            assert_eq!(app.edits.working().masks.len(), 1);
        }
    }
}

#[test]
fn escape_cancels_dirty_crop_dialog_without_editing_recipe() {
    let mut app = dirty_crop();
    let edited = app.edits.working().clone();
    assert!(!app.request_leave(Leave::Gallery));
    let context = egui::Context::default();
    tablet::style(&context);
    let mut frame = |events| {
        context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(390., 760.))),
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
    frame(Vec::new());
    frame(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }]);
    assert!(app.leave.is_none());
    assert!(app.crop_edit.is_some());
    assert_eq!(app.edits.working(), &edited);
}

#[test]
fn discard_after_photo_rowid_reuse_retires_old_editor_without_rebinding() {
    use std::rc::Rc;
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("first.dng");
    std::fs::write(
        &photo,
        rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
    )
    .unwrap();
    let path = dir.path().join("catalog.rpedb");
    let catalog = Rc::new(rpe_catalog::Catalog::open(&path).unwrap());
    let id = rpe_catalog::import::import_files(&catalog, &[photo], rpe_catalog::RollPolicy::First)
        .unwrap()
        .imported[0];
    let asset = catalog.get(id).unwrap().unwrap();
    let mut app = PreviewApp::from_path(Default::default());
    app.edits =
        crate::app::edit_history::EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_history BEFORE INSERT ON develop_history BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
    app.edits.working_mut().exposure = 2.5;
    assert!(!app.edits.commit());
    db.execute_batch("DROP TRIGGER refuse_history;").unwrap();
    catalog.remove_asset(id).unwrap();
    let second = dir.path().join("second.dng");
    std::fs::write(
        &second,
        rpe_core::test_support::mosaic_dng(32, 16, &vec![9000; 512]),
    )
    .unwrap();
    let replacement =
        rpe_catalog::import::import_files(&catalog, &[second], rpe_catalog::RollPolicy::First)
            .unwrap()
            .imported[0];
    assert_eq!(
        replacement, id,
        "fixture must reuse the original SQLite row ID"
    );
    let new_asset = catalog.get(id).unwrap().unwrap();
    assert_ne!(new_asset.content_hash, asset.content_hash);
    assert!(!app.edits.retry_failed());
    assert_eq!(catalog.get(id).unwrap().unwrap().develop, new_asset.develop);
    click(&mut app, "Discard edit", 390.);
    assert!(matches!(
        app.ready_leave,
        Some(Leave::Invalidated {
            catalog_changed: false
        })
    ));
    assert!(app.modal_open());
    assert_eq!(catalog.get(id).unwrap().unwrap().develop, new_asset.develop);
}
