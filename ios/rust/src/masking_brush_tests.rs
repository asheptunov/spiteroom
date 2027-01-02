use super::*;
use eframe::egui::{pos2, vec2};

fn image() -> Rect {
    Rect::from_min_size(pos2(100.0, 200.0), vec2(400.0, 200.0))
}

fn started(position: Pos2, force: Option<f32>) -> ToolPointer {
    ToolPointer::Start { position, force }
}

fn moved(position: Pos2, force: Option<f32>) -> ToolPointer {
    ToolPointer::Move { position, force }
}

fn ended(position: Pos2, force: Option<f32>) -> ToolPointer {
    ToolPointer::End { position, force }
}

fn state() -> Masking {
    Masking {
        brush_target: Some(BrushTarget::New),
        ..Default::default()
    }
}

fn strokes(history: &EditHistory) -> &[BrushStroke] {
    let MaskGeometry::Brush { strokes } = &history.working().masks[0].components[0].geometry else {
        panic!("brush expected")
    };
    strokes
}

#[test]
fn brush_creates_on_release_and_undoes_the_entire_stroke() {
    let mut state = state();
    let mut history = EditHistory::default();
    let a = image().center();
    let b = a + vec2(40.0, 10.0);
    assert!(!state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![started(a, None), moved(a, None), moved(b, Some(0.6))]
    ));
    assert!(!history.can_undo());
    assert!(history.working().masks.is_empty());
    assert!(state.brush_events(&mut history, image(), (400, 200), vec![ended(b, Some(0.0))]));
    assert_eq!(strokes(&history).len(), 1);
    assert_eq!(strokes(&history)[0].points.len(), 2);
    assert_eq!(
        strokes(&history)[0].points[0],
        StrokePoint {
            pos: [0.5, 0.5],
            pressure: 1.0
        }
    );
    assert_eq!(strokes(&history)[0].points[1].pressure, 0.6);
    assert!(history.undo());
    assert!(history.working().masks.is_empty());
    assert!(!history.undo());
    assert!(history.redo());
    assert_eq!(strokes(&history)[0].points.len(), 2);
}

#[test]
fn cancel_and_off_photo_starts_leave_no_mask_or_history() {
    let mut state = state();
    let mut history = EditHistory::default();
    let a = image().center();
    assert!(!state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![
            started(a, None),
            moved(a + vec2(20.0, 0.0), None),
            ToolPointer::Cancel,
            ended(a, None)
        ]
    ));
    assert!(state.draft.is_none());
    assert!(!history.can_undo());
    assert!(!state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![
            started(pos2(0.0, 0.0), None),
            moved(a, None),
            ended(a, None)
        ]
    ));
    assert!(history.working().masks.is_empty());
    assert!(!history.can_undo());
}

#[test]
fn erase_reuses_brush_and_changes_coverage_in_one_step() {
    let mut state = state();
    let mut history = EditHistory::default();
    state.brush.flow = 100.0;
    state.brush.feather = 0.0;
    let center = image().center();
    assert!(state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![started(center, None), ended(center, None)]
    ));
    let coverage = |history: &EditHistory| {
        rpe_core::coverage_for_edit(
            &history.working().masks[0],
            100,
            50,
            (400, 200),
            history.working(),
        )[25 * 100 + 50]
    };
    assert_eq!(coverage(&history), 1.0);
    state.brush.erase = true;
    assert!(state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![started(center, None), ended(center, None)]
    ));
    assert!(strokes(&history)[1].erase);
    assert_eq!(coverage(&history), 0.0);
    assert!(history.undo());
    assert_eq!(coverage(&history), 1.0);
    assert_eq!(strokes(&history).len(), 1);
}

#[test]
fn brush_uses_original_component_anchor_after_recrop() {
    let mut state = state();
    let mut history = EditHistory::default();
    let center = image().center();
    assert!(state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![started(center, None), ended(center, None)]
    ));
    let crop = Crop {
        x: 0.25,
        y: 0.25,
        width: 0.5,
        height: 0.5,
        ..Crop::default()
    };
    rpe_core::orientation_edit::set_recipe_crop(history.working_mut(), Some(crop));
    history.commit();
    let position = image().left_top() + vec2(40.0, 20.0);
    assert!(state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![started(position, None), ended(position, None)]
    ));
    let stroke = &strokes(&history)[1];
    assert!((stroke.points[0].pos[0] - 0.3).abs() < 1e-5);
    assert!((stroke.points[0].pos[1] - 0.3).abs() < 1e-5);
    assert!((stroke.size - 0.06).abs() < 1e-5);
}

#[test]
fn completed_stroke_reopens_from_catalog_and_undo_restores_empty_mask_list() {
    use std::rc::Rc;
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("fixture.dng");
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
    let mut history =
        EditHistory::from_catalog(catalog.clone(), &catalog.get(id).unwrap().unwrap()).unwrap();
    let mut state = state();
    state.brush.auto_mask = true;
    let a = image().center();
    assert!(state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![
            started(a, None),
            moved(a + vec2(20.0, 0.0), None),
            ended(a + vec2(30.0, 0.0), None)
        ]
    ));
    assert!(strokes(&history)[0].auto_mask);
    let expected = history.working().masks.clone();
    drop(history);
    drop(catalog);
    let catalog = Rc::new(rpe_catalog::Catalog::open(path).unwrap());
    let mut history =
        EditHistory::from_catalog(catalog.clone(), &catalog.get(id).unwrap().unwrap()).unwrap();
    assert_eq!(history.working().masks, expected);
    assert!(history.undo());
    assert!(history.working().masks.is_empty());
    assert!(history.redo());
    assert_eq!(history.working().masks, expected);
}

#[test]
fn sparse_fast_samples_still_deposit_continuous_coverage() {
    let mut state = state();
    let mut history = EditHistory::default();
    state.brush.size = 4.0;
    state.brush.feather = 0.0;
    state.brush.flow = 100.0;
    let start = image().left_top() + vec2(20.0, 100.0);
    let end = image().right_bottom() - vec2(20.0, 100.0);
    assert!(state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![started(start, None), ended(end, None)]
    ));
    assert_eq!(strokes(&history)[0].points.len(), 2);
    let coverage = rpe_core::coverage_for_edit(
        &history.working().masks[0],
        400,
        200,
        (400, 200),
        history.working(),
    );
    for x in 20..380 {
        assert!(coverage[100 * 400 + x] > 0.95, "gap at x={x}");
    }
}

#[test]
fn changed_image_rect_cancels_draft_before_release() {
    let mut state = state();
    let mut history = EditHistory::default();
    let center = image().center();
    assert!(!state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![started(center, None)]
    ));
    assert!(!state.brush_events(
        &mut history,
        image().translate(vec2(3.0, 0.0)),
        (400, 200),
        vec![]
    ));
    assert!(state.draft.is_none());
    assert!(!state.brush_events(&mut history, image(), (400, 200), vec![ended(center, None)]));
    assert!(!history.can_undo());
}

#[test]
fn fractional_rotated_crop_uses_exact_oriented_pixels() {
    let mut state = state();
    let mut history = EditHistory::default();
    let size = (4031, 2017);
    let center = image().center();
    assert!(state.brush_events(
        &mut history,
        image(),
        size,
        vec![started(center, None), ended(center, None)]
    ));
    let crop = Crop {
        x: 0.13,
        y: 0.21,
        width: 0.611,
        height: 0.473,
        angle: 17.0,
        ..Crop::default()
    };
    rpe_core::orientation_edit::set_recipe_crop(history.working_mut(), Some(crop));
    history.commit();
    let uv = [0.22, 0.81];
    let position = image().min + vec2(image().width() * uv[0], image().height() * uv[1]);
    assert!(state.brush_events(
        &mut history,
        image(),
        size,
        vec![started(position, None), ended(position, None)]
    ));
    let expected = crop.remap_uv(&Crop::default(), uv, size.0 as f32, size.1 as f32);
    let stroke = &strokes(&history)[1];
    assert!((stroke.points[0].pos[0] - expected[0]).abs() < 1e-6);
    assert!((stroke.points[0].pos[1] - expected[1]).abs() < 1e-6);
    assert!(
        (stroke.size - crop.remap_size(&Crop::default(), 0.12, size.0 as f32, size.1 as f32)).abs()
            < 1e-6
    );
}

#[test]
fn brush_can_subtract_from_existing_geometric_mask_in_one_step() {
    let mut history = EditHistory::default();
    history
        .working_mut()
        .masks
        .push(Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        }));
    assert!(history.commit());
    let original = history.working().masks[0].clone();
    let mut state = Masking {
        selected: Some(0),
        brush_target: Some(BrushTarget::Add(0, CombineOp::Subtract)),
        ..Default::default()
    };
    let center = image().center();
    assert!(state.brush_events(
        &mut history,
        image(),
        (400, 200),
        vec![started(center, None), ended(center, None)]
    ));
    let mask = &history.working().masks[0];
    assert_eq!(mask.components.len(), 2);
    assert_eq!(mask.components[0], original.components[0]);
    assert_eq!(mask.components[1].op, CombineOp::Subtract);
    let coverage = rpe_core::coverage_for_edit(mask, 400, 200, (400, 200), history.working());
    assert!(coverage[100 * 400 + 200] < 0.75);
    assert!(history.undo());
    assert_eq!(history.working().masks[0], original);
}

#[test]
fn auto_mask_is_a_per_stroke_option_with_independent_history_and_coverage() {
    let mut state = state();
    let mut history = EditHistory::default();
    let ctx = egui::Context::default();
    let center = image().center();
    let geometry = (400, 200);
    let source = [400, 200];
    assert!(state.brush_events(
        &mut history,
        image(),
        geometry,
        vec![started(center, None), ended(center, None)]
    ));
    assert!(!strokes(&history)[0].auto_mask);
    state.brush.auto_mask = true;
    assert!(!state.brush_events(&mut history, image(), geometry, vec![started(center, None)]));
    assert_eq!(strokes(&history).len(), 1);
    assert_eq!(
        state.overlay_status(history.working(), 1, 1),
        Some("Approximate mask")
    );
    assert!(state
        .texture(&ctx, history.working(), source, geometry, 1, 1)
        .is_some());
    // Options are captured at contact start, even if the caller changes them mid-stroke.
    state.brush.auto_mask = false;
    assert!(state.brush_events(&mut history, image(), geometry, vec![ended(center, None)]));
    assert!(strokes(&history)[1].auto_mask);
    assert_eq!(state.pixel_overlay_request(history.working()), Some(0));
    assert_eq!(
        state.overlay_status(history.working(), 1, 2),
        Some("Updating mask…")
    );
    assert!(state
        .texture(&ctx, history.working(), source, geometry, 1, 2)
        .is_none());
    state.accept_pixel_overlay(
        &ctx,
        2,
        Some((
            0,
            rpe_core::render::RenderedMaskCoverage {
                width: 2,
                height: 1,
                coverage: vec![1., 0.],
            },
        )),
    );
    assert!(state
        .texture(&ctx, history.working(), source, geometry, 1, 2)
        .is_none());
    assert!(state
        .texture(&ctx, history.working(), source, geometry, 2, 2)
        .is_some());
    assert_eq!(state.overlay_status(history.working(), 2, 2), None);
    state.brush.auto_mask = true;
    state.brush.erase = true;
    assert!(!state.brush_events(
        &mut history,
        image(),
        geometry,
        vec![started(center, None), ToolPointer::Cancel]
    ));
    assert_eq!(strokes(&history).len(), 2);
    assert!(state.brush_events(
        &mut history,
        image(),
        geometry,
        vec![started(center, None), ended(center, None)]
    ));
    assert!(strokes(&history)[2].auto_mask && strokes(&history)[2].erase);
    assert!(history.undo());
    assert_eq!(strokes(&history).len(), 2);
    assert!(history.undo());
    assert_eq!(strokes(&history).len(), 1);
    assert!(!strokes(&history)[0].auto_mask);
    assert_eq!(state.pixel_overlay_request(history.working()), None);
    assert!(history.redo());
    assert!(strokes(&history)[1].auto_mask);
    assert!(history.redo());
    assert!(strokes(&history)[2].auto_mask && strokes(&history)[2].erase);
}
