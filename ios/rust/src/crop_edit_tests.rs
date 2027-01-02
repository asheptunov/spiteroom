use super::*;
use eframe::egui::{pos2, vec2};

fn frame() -> Rect {
    Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 300.0))
}
fn start(pos: Pos2) -> ToolPointer {
    ToolPointer::Start {
        position: pos,
        force: None,
    }
}
fn movement(pos: Pos2) -> ToolPointer {
    ToolPointer::Move {
        position: pos,
        force: None,
    }
}
fn end(pos: Pos2) -> ToolPointer {
    ToolPointer::End {
        position: pos,
        force: None,
    }
}

#[test]
fn crop_gesture_then_cancel_is_an_undoable_revert() {
    let mut history = EditHistory::default();
    let mut edit = CropEdit::new(&mut history);
    edit.pointer(&mut history, frame(), start(frame().left_top()));
    edit.pointer(&mut history, frame(), movement(pos2(50., 50.)));
    edit.pointer(&mut history, frame(), end(pos2(90., 80.)));
    let crop = CropEdit::crop(&history);
    assert!((crop.x - 0.2).abs() < 1e-5);
    assert!((crop.y - 0.2).abs() < 1e-5);
    edit.cancel(&mut history);
    assert_eq!(history.working().crop, None);
    assert!(history.undo());
    assert_eq!(history.working().crop, Some(crop));
    assert!(history.undo());
    assert_eq!(history.working().crop, None);
}

#[test]
fn second_finger_cancels_pending_gesture_and_preserves_redo() {
    let mut history = EditHistory::default();
    let mut edit = CropEdit::new(&mut history);
    edit.pointer(&mut history, frame(), start(frame().right_bottom()));
    edit.pointer(&mut history, frame(), end(pos2(310., 260.)));
    assert!(history.undo());
    edit.pointer(&mut history, frame(), start(frame().left_top()));
    edit.pointer(&mut history, frame(), movement(pos2(100., 100.)));
    assert!(history.working().crop.is_some());
    edit.pointer(&mut history, frame(), ToolPointer::Cancel);
    assert_eq!(history.working().crop, None);
    assert!(history.can_redo());
}

#[test]
fn orientation_and_crop_cancel_restore_exact_entry_recipe() {
    let mut initial = DevelopSettings::default();
    initial.orientation = Some(Orientation::MirrorHorizontal);
    initial.crop = Some(Crop {
        x: 0.2,
        y: 0.1,
        width: 0.6,
        height: 0.7,
        angle: 3.,
    });
    let mut history = EditHistory::new(initial.clone());
    let mut edit = CropEdit::new(&mut history);
    edit.orient(&mut history, Orientation::Rotate90);
    assert_eq!(
        history.working().orientation,
        Some(Orientation::MirrorHorizontalRotate90)
    );
    assert_eq!(CropEdit::preview(history.working()).crop, None);
    edit.cancel(&mut history);
    assert_eq!(history.working(), &initial);
}

#[test]
fn straighten_slider_uses_initial_extent_and_preserves_undo() {
    let mut history = EditHistory::default();
    let mut edit = CropEdit::new(&mut history);
    edit.angle(&mut history, 20., 4. / 3.);
    assert!(crop::fits_rotated(&CropEdit::crop(&history), 4. / 3.));
    edit.angle(&mut history, 0., 4. / 3.);
    edit.finish_angle(&mut history);
    assert_eq!(history.working().crop, None);
    assert!(!history.can_undo());
}

#[test]
fn ruler_levels_a_tilted_horizontal_or_vertical_edge() {
    let mut history = EditHistory::default();
    let mut edit = CropEdit::new(&mut history);
    edit.ruler = true;
    edit.pointer(&mut history, frame(), start(pos2(100., 100.)));
    edit.pointer(&mut history, frame(), movement(pos2(300., 120.)));
    assert!(edit.ruler_line().is_some());
    edit.pointer(&mut history, frame(), end(pos2(300., 120.)));
    assert!((CropEdit::crop(&history).angle + 5.710593).abs() < 1e-4);
    assert!(crop::fits_rotated(&CropEdit::crop(&history), 4. / 3.));
    assert!(!edit.ruler);
    assert!(history.undo());
    assert_eq!(history.working().crop, None);
}

#[test]
fn locked_ratio_and_flip_use_source_pixel_aspect() {
    let mut history = EditHistory::default();
    let mut edit = CropEdit::new(&mut history);
    edit.set_ratio(&mut history, Some(AspectRatio::Ratio(4, 3)), 4. / 3.);
    let original = CropEdit::crop(&history);
    let rect = screen_rect(frame(), original);
    edit.pointer(&mut history, frame(), start(rect.right_bottom()));
    edit.pointer(
        &mut history,
        frame(),
        end(rect.right_bottom() - vec2(80., 60.)),
    );
    let resized = CropEdit::crop(&history);
    assert!(resized.width < original.width);
    assert!((resized.width / resized.height - 1.).abs() < 1e-5);
    edit.flip_ratio(&mut history, 4. / 3.);
    let portrait = CropEdit::crop(&history);
    assert!((portrait.width / portrait.height * (4. / 3.) - (3. / 4.)).abs() < 1e-5);
    assert!(crop::fits_rotated(&portrait, 4. / 3.));
}

#[test]
fn applied_crop_and_cancel_revert_survive_catalog_reopen() {
    use std::rc::Rc;
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("crop.dng");
    std::fs::write(
        &original,
        rpe_core::test_support::mosaic_dng(32, 16, &vec![8000; 512]),
    )
    .unwrap();
    let path = directory.path().join("catalog.rpedb");
    let catalog = Rc::new(rpe_catalog::Catalog::open(&path).unwrap());
    let id =
        rpe_catalog::import::import_files(&catalog, &[original], rpe_catalog::RollPolicy::First)
            .unwrap()
            .imported[0];
    let asset = catalog.get(id).unwrap().unwrap();
    let mut history = EditHistory::from_catalog(catalog.clone(), &asset).unwrap();
    let mut edit = CropEdit::new(&mut history);
    edit.pointer(&mut history, frame(), start(frame().right_bottom()));
    edit.pointer(&mut history, frame(), end(pos2(310., 260.)));
    edit.orient(&mut history, Orientation::Rotate90);
    edit.finish_drag(&mut history);
    let applied = history.working().clone();
    let mut next = CropEdit::new(&mut history);
    next.reset(&mut history);
    next.cancel(&mut history);
    assert_eq!(history.working(), &applied);
    drop(history);
    drop(catalog);
    let catalog = Rc::new(rpe_catalog::Catalog::open(path).unwrap());
    let asset = catalog.get(id).unwrap().unwrap();
    assert_eq!(asset.develop, applied);
    let mut history = EditHistory::from_catalog(catalog, &asset).unwrap();
    assert!(history.undo());
    assert_eq!(history.working().crop, None);
    assert!(history.redo());
    assert_eq!(history.working(), &applied);
}
