use super::smoke_helpers::*;
use super::*;

#[test]
fn select_subject_result_lands_as_a_new_mask_and_one_undo_step() {
    let (mut app, ids) = app_with_photos(1);
    app.enter_mask_mode();

    // Hand-driven worker: the test injects the outcome, no thread/model.
    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::NewMask,
    ));
    app.subject = selector;
    tx.send(subject_select::SubjectMsg::Done(subject_raster()))
        .unwrap();
    app.pump_subject_select();

    assert_eq!(
        app.develop.working().masks.len(),
        1,
        "the raster landed as a mask"
    );
    assert!(matches!(
        app.develop.working_mut().masks[0].components[0].geometry,
        MaskGeometry::Raster { .. }
    ));
    assert_eq!(
        app.mask_edit().unwrap().active,
        Some(0),
        "the new mask is selected"
    );
    app.commit_edit();
    assert_eq!(app.develop.history.undo.len(), 1, "one undo step");
    app.undo();
    assert!(
        app.develop.working().masks.is_empty(),
        "undo removes the subject mask"
    );
}

#[test]
fn select_subject_attaches_to_the_target_mask_even_when_not_active() {
    let (mut app, ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_brush_mask(); // mask 0 — the subject target
    app.add_brush_mask(); // mask 1 — becomes active
    assert_eq!(app.mask_edit().unwrap().active, Some(1));

    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::AddToMask(0),
    ));
    app.subject = selector;
    tx.send(subject_select::SubjectMsg::Done(subject_raster()))
        .unwrap();
    app.pump_subject_select();

    assert_eq!(
        app.develop.working_mut().masks[0].components.len(),
        2,
        "the raster joined mask 0"
    );
    assert!(matches!(
        app.develop.working_mut().masks[0].components[1].geometry,
        MaskGeometry::Raster { .. }
    ));
    assert_eq!(
        app.develop.working_mut().masks[1].components.len(),
        1,
        "mask 1 untouched"
    );
    assert_eq!(
        app.mask_edit().unwrap().active,
        Some(1),
        "selection stays where the user is"
    );
}

#[test]
fn select_subject_for_a_left_photo_is_discarded() {
    let (mut app, ids) = app_with_photos(2);
    app.enter_mask_mode();

    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::NewMask,
    ));
    app.subject = selector;
    // The user moves to another photo while inference runs.
    app.session.set_active(ids[1]);
    app.sync_working();

    tx.send(subject_select::SubjectMsg::Done(subject_raster()))
        .unwrap();
    app.pump_subject_select();

    assert!(
        app.develop.working().masks.is_empty(),
        "a stale result must not attach to the wrong photo"
    );
    assert!(app.status.contains("discarded"), "the drop is surfaced");
}

#[test]
fn select_subject_falls_back_to_a_new_mask_when_the_target_mask_is_gone() {
    let (mut app, ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_brush_mask();

    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::AddToMask(0),
    ));
    app.subject = selector;
    app.delete_active_mask(); // target vanishes mid-flight

    tx.send(subject_select::SubjectMsg::Done(subject_raster()))
        .unwrap();
    app.pump_subject_select();

    assert_eq!(
        app.develop.working().masks.len(),
        1,
        "the result lands as a fresh mask instead of being dropped"
    );
    assert!(matches!(
        app.develop.working_mut().masks[0].components[0].geometry,
        MaskGeometry::Raster { .. }
    ));
}

#[test]
fn select_subject_failure_surfaces_in_the_panel() {
    let (mut app, ids) = app_with_photos(1);
    let (selector, tx) = subject_select::hand_driven(subject_target(
        ids[0],
        subject_select::SubjectTargetKind::NewMask,
    ));
    app.subject = selector;
    tx.send(subject_select::SubjectMsg::Failed("download failed".into()))
        .unwrap();
    app.pump_subject_select();
    assert_eq!(app.subject_error.as_deref(), Some("download failed"));
    assert!(app.develop.working().masks.is_empty());
}

#[test]
fn entering_crop_cancels_masking() {
    // Locks the exclusivity of crop and masking. This is now structural —
    // `CanvasMode::Crop` has nowhere to keep a `MaskEdit` — but the test stays
    // as a behavioral guard on the entry path.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    app.enter_crop_mode();
    assert!(app.mask_edit().is_none(), "entering crop leaves masking");
    assert!(app.crop_edit().is_some());
}

#[test]
fn switching_to_before_after_cancels_masking() {
    // Any comparison that leaves the plain after-view exits masking: the
    // Single "show before" toggle and the Wipe/Split shells.
    let (mut app, _ids) = app_with_photos(1);

    // Single-shell "show before" toggle.
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    app.toggle_before();
    assert!(app.mask_edit().is_none(), "showing before exits masking");
    assert!(app.preview_state.before_after().toggled_before);
    // Toggling back to after does not re-enter masking.
    app.toggle_before();
    assert!(
        app.mask_edit().is_none(),
        "toggling after stays out of masking"
    );

    // Wipe shell.
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    app.set_comparison_shell(ComparisonShell::Wipe);
    assert!(app.mask_edit().is_none(), "wipe exits masking");
    assert_eq!(
        app.preview_state.before_after().shell,
        ComparisonShell::Wipe
    );

    // Split shell.
    app.set_comparison_shell(ComparisonShell::Single);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    app.set_comparison_shell(ComparisonShell::Split);
    assert!(app.mask_edit().is_none(), "split exits masking");
}

#[test]
fn entering_masking_resets_the_comparison_to_after() {
    // The inverse exclusivity: entering masking from any compare state snaps
    // back to the plain edited view, so the mask overlay isn't drawn over a
    // before/compare image.
    let (mut app, _ids) = app_with_photos(1);

    app.preview_state
        .before_after_mut()
        .set_shell(ComparisonShell::Wipe);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    assert_eq!(
        app.preview_state.before_after().shell,
        ComparisonShell::Single,
        "masking resets to Single shell"
    );

    app.exit_mask_mode();
    app.preview_state.before_after_mut().toggled_before = true;
    app.enter_mask_mode();
    assert!(
        !app.preview_state.before_after().toggled_before,
        "masking resets to the after-view"
    );
}

#[test]
fn toggle_before_is_a_noop_outside_the_single_shell() {
    // Wipe/Split have no "show before" toggle; the keymap action must not
    // flip a hidden toggled_before while a compare shell is active.
    let (mut app, _ids) = app_with_photos(1);
    app.preview_state
        .before_after_mut()
        .set_shell(ComparisonShell::Wipe);
    app.toggle_before();
    assert!(
        !app.preview_state.before_after().toggled_before,
        "no toggle outside Single"
    );
    assert_eq!(
        app.preview_state.before_after().shell,
        ComparisonShell::Wipe
    );
}

#[test]
fn brush_extend_skips_near_duplicate_samples() {
    // A held-still pointer must not bloat the stroke: samples closer than
    // MIN_STROKE_STEP to the last one are dropped.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 1000.0));
    app.brush_begin(r, egui::pos2(500.0, 500.0));
    app.brush_extend(r, egui::pos2(500.5, 500.0)); // 0.0005 normalized: dropped
    assert_eq!(
        brush_strokes(&app, 0)[0].points.len(),
        1,
        "duplicate dropped"
    );
    app.brush_extend(r, egui::pos2(560.0, 500.0)); // 0.06 normalized: kept
    assert_eq!(brush_strokes(&app, 0)[0].points.len(), 2, "real move kept");
}

#[test]
fn a_pointer_drag_over_the_preview_paints_the_active_mask() {
    // Drive real egui pointer events through the actual masking-mode
    // interaction (screen -> uv, drag_started/extend wiring), the outermost
    // headlessly drivable surface for the brush.
    use egui::{Event, PointerButton};
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect, None);
        },
        app,
    );

    // Press and hold, then drag across, then release — one event group per
    // frame so the button-down state persists across steps (egui remembers
    // it until the release), exercising begin -> extend -> stop.
    let press = |pressed, p: egui::Pos2| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    harness.event(press(true, egui::pos2(40.0, 100.0)));
    harness.step();
    harness.event(Event::PointerMoved(egui::pos2(90.0, 100.0)));
    harness.step();
    harness.event(Event::PointerMoved(egui::pos2(140.0, 100.0)));
    harness.step();
    harness.event(press(false, egui::pos2(140.0, 100.0)));
    harness.step();

    let app = harness.state();
    assert_eq!(
        app.develop.working().masks.len(),
        1,
        "the drag created a mask"
    );
    let strokes = brush_strokes(app, 0);
    assert_eq!(strokes.len(), 1, "one stroke for the drag");
    assert!(
        strokes[0].points.len() >= 2,
        "begin + at least one extend, got {}",
        strokes[0].points.len()
    );
    // First sample maps (40,100) on the 200x200 rect to (0.2, 0.5).
    assert!((strokes[0].points[0].pos[0] - 0.2).abs() < 1e-4);
    assert!((strokes[0].points[0].pos[1] - 0.5).abs() < 1e-4);
    // The pointer is up again, so painting stopped.
    assert!(!app.mask_edit().unwrap().painting);
}

#[test]
fn gradient_handle_drags_move_the_geometry() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    // Linear: dragging an endpoint moves only it (the new mask is active).
    app.add_geometry_mask(default_linear_geometry());
    app.drag_mask_handle(MaskHandle::LinearEnd, [0.8, 0.9]);
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Linear { start, end } => {
            assert_eq!(*start, [0.5, 0.35], "start untouched");
            assert_eq!(*end, [0.8, 0.9], "end followed the handle");
        }
        _ => panic!("expected a linear component"),
    }

    // Radial: center translates; an edge handle resizes that axis' radius.
    app.add_geometry_mask(default_radial_geometry());
    app.drag_mask_handle(MaskHandle::RadialCenter, [0.3, 0.4]);
    app.drag_mask_handle(MaskHandle::RadialEdgeX, [0.55, 0.4]);
    match &app.develop.working_mut().masks[1].components[0].geometry {
        MaskGeometry::Radial { center, radius, .. } => {
            assert_eq!(*center, [0.3, 0.4]);
            assert!((radius[0] - 0.25).abs() < 1e-6, "rx = |0.55-0.30|");
            assert!((radius[1] - 0.3).abs() < 1e-6, "ry untouched");
        }
        _ => panic!("expected a radial component"),
    }

    // Combine: add a subtract component to mask 1 and confirm it lands with
    // the op preset (issue #267).
    app.add_component(empty_brush_geometry(), CombineOp::Subtract);
    assert_eq!(app.develop.working_mut().masks[1].components.len(), 2);
    assert_eq!(app.mask_edit().unwrap().active_component, 1);
    assert_eq!(
        app.develop.working_mut().masks[1].components[1].op,
        CombineOp::Subtract,
        "the tool row's op preset lands on the component"
    );
}

#[test]
fn linear_move_handle_translates_both_endpoints() {
    // The midpoint pin (issue: better "move entire mask" for gradients):
    // dragging it shifts start and end by the same delta, so the
    // gradient's direction and length are unchanged.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry()); // start [0.5,0.35], end [0.5,0.65]

    let handles = mask_handles(&app.develop.working_mut().masks[0].components[0].geometry);
    let mid = handles
        .iter()
        .find(|(h, _)| *h == MaskHandle::LinearMove)
        .map(|(_, uv)| *uv)
        .expect("linear gradient exposes a move handle");
    assert_eq!(mid, [0.5, 0.5], "move handle starts at the midpoint");

    // Drag the move handle by (0.2, -0.1): both endpoints follow by the
    // same delta.
    app.drag_mask_handle(MaskHandle::LinearMove, [mid[0] + 0.2, mid[1] - 0.1]);
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Linear { start, end } => {
            assert!((start[0] - 0.7).abs() < 1e-6 && (start[1] - 0.25).abs() < 1e-6);
            assert!((end[0] - 0.7).abs() < 1e-6 && (end[1] - 0.55).abs() < 1e-6);
            // The vector between them (direction + length) is unchanged.
            assert!((end[0] - start[0]).abs() < 1e-6);
            assert!((end[1] - start[1] - 0.3).abs() < 1e-6);
        }
        _ => panic!("expected a linear component"),
    }
}

#[test]
fn radial_feather_handle_sets_feather_from_drop_position() {
    // The feather handle (issue: draggable feathering like Lightroom):
    // dropping it at the center maxes feather out, dropping it past the
    // outer edge zeroes it, and a mid-ring drop lands in between —
    // regardless of where on the handle you actually grabbed.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3], feather 0.5

    app.drag_mask_handle(MaskHandle::RadialFeather, [0.5, 0.5]);
    let feather = |app: &RpeApp| match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Radial { feather, .. } => *feather,
        _ => panic!("expected a radial component"),
    };
    assert!(
        (feather(&app) - 1.0).abs() < 1e-6,
        "dropped at center: full feather"
    );

    app.drag_mask_handle(MaskHandle::RadialFeather, [0.8, 0.5]); // exactly on the outer edge (d=1)
    assert!(
        feather(&app).abs() < 1e-6,
        "dropped on the outer edge: no feather"
    );

    app.drag_mask_handle(MaskHandle::RadialFeather, [0.65, 0.5]); // halfway to the edge (d=0.5)
    assert!(
        (feather(&app) - 0.5).abs() < 1e-3,
        "dropped halfway: feather ~0.5, got {}",
        feather(&app)
    );
}

#[test]
fn dragging_inside_a_radial_body_moves_the_whole_mask() {
    // Grabbing anywhere inside the ellipse — not just the tiny center
    // dot — moves the whole mask (issue: better "move entire mask"),
    // and it translates by the exact pointer delta rather than
    // recentering under wherever was first clicked.
    use egui::{Event, PointerButton};
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3]

    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect, None);
        },
        app,
    );
    let press = |pressed, p: egui::Pos2| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    // Grab off-center at uv (0.6, 0.5) = screen (120, 100) — inside the
    // ellipse (center (100,100), rx=ry=60px) but nowhere near any named
    // handle — and drag by (20, 10) px = uv (0.1, 0.05).
    harness.event(press(true, egui::pos2(120.0, 100.0)));
    harness.step();
    harness.event(Event::PointerMoved(egui::pos2(140.0, 110.0)));
    harness.step();
    harness.event(press(false, egui::pos2(140.0, 110.0)));
    harness.step();

    let app = harness.state();
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Radial { center, .. } => {
            assert!(
                (center[0] - 0.6).abs() < 0.02 && (center[1] - 0.55).abs() < 0.02,
                "center translated by the drag delta (0.1, 0.05), got {center:?}"
            );
        }
        _ => panic!("expected a radial mask"),
    }
    assert!(
        app.mask_edit().unwrap().body_drag.is_none(),
        "body drag released"
    );
}

#[test]
fn rotating_the_radial_handle_tilts_the_ellipse_and_moves_its_handles() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry()); // center [0.5,0.5], r [0.3,0.3]

    // Drag the rotation handle straight right of center: that points the
    // handle (which starts straight up) 90° clockwise in normalized space.
    app.drag_mask_handle(MaskHandle::RadialRotate, [0.8, 0.5]);
    let angle = match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Radial { angle, .. } => *angle,
        _ => panic!("expected a radial component"),
    };
    assert!(
        (angle - 90.0).abs() < 1e-3,
        "cursor to the right ⇒ 90°, got {angle}"
    );

    // The edge/rotate handles track the tilt: RadialEdgeX (unrotated at
    // [cx+rx, cy]) rotates to [cx, cy+rx] once the ellipse turns 90°.
    let handles = mask_handles(&app.develop.working_mut().masks[0].components[0].geometry);
    let edge_x = handles
        .iter()
        .find(|(h, _)| *h == MaskHandle::RadialEdgeX)
        .map(|(_, uv)| *uv)
        .expect("radial has an X edge handle");
    assert!(
        (edge_x[0] - 0.5).abs() < 1e-3 && (edge_x[1] - 0.8).abs() < 1e-3,
        "rotated X edge handle sits at [0.5, 0.8], got {edge_x:?}"
    );

    // Resizing still works at a tilt: dragging the (now vertical) X edge
    // handle sets rx from the projection onto the rotated x-axis.
    app.drag_mask_handle(MaskHandle::RadialEdgeX, [0.5, 0.9]);
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Radial { radius, .. } => {
            assert!(
                (radius[0] - 0.4).abs() < 1e-3,
                "rx = |0.9-0.5| along tilted axis"
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn components_add_select_and_delete() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry()); // mask 0, component 0
    app.add_component(default_radial_geometry(), CombineOp::Add); // component 1 (active)
    app.add_component(empty_brush_geometry(), CombineOp::Add); // component 2 (active)
    assert_eq!(app.develop.working_mut().masks[0].components.len(), 3);
    assert_eq!(app.mask_edit().unwrap().active_component, 2);
    assert_eq!(app.active_mask_component(), Some((0, 2)));

    // Deleting the active component falls back to the previous one.
    app.delete_active_component();
    assert_eq!(app.develop.working_mut().masks[0].components.len(), 2);
    assert_eq!(app.mask_edit().unwrap().active_component, 1);

    // A mask always keeps at least one component.
    app.delete_active_component();
    app.delete_active_component();
    assert_eq!(app.develop.working_mut().masks[0].components.len(), 1);
}

#[test]
fn intersect_rectangle_lands_as_an_intersect_component_and_its_corners_drag() {
    // The "Intersect with: Rectangle" workflow (#267): a rectangle lands as
    // an Intersect component in one step, and its two corner handles drag.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry()); // base component
    app.add_component(default_rect_geometry(), CombineOp::Intersect);

    let comp = &app.develop.working_mut().masks[0].components[1];
    assert_eq!(
        comp.op,
        CombineOp::Intersect,
        "op preset lands on the component"
    );
    assert!(
        matches!(comp.geometry, MaskGeometry::Rect { .. }),
        "the rectangle tool creates a Rect geometry"
    );

    // Dragging each corner moves only that corner (the rect component is
    // active after the add).
    app.drag_mask_handle(MaskHandle::RectMin, [0.1, 0.15]);
    app.drag_mask_handle(MaskHandle::RectMax, [0.9, 0.85]);
    match &app.develop.working_mut().masks[0].components[1].geometry {
        MaskGeometry::Rect { min, max, .. } => {
            assert_eq!(*min, [0.1, 0.15], "min corner followed its handle");
            assert_eq!(*max, [0.9, 0.85], "max corner followed its handle");
        }
        _ => panic!("expected a rect component"),
    }
    // Two corner handles, at the two corners.
    let handles = mask_handles(&app.develop.working_mut().masks[0].components[1].geometry);
    assert_eq!(handles.len(), 2, "rect exposes exactly two corner handles");
}

#[test]
fn a_pointer_drag_on_a_gradient_handle_moves_it() {
    // The gradient counterpart of the brush paint test: grab a linear
    // endpoint on the preview and drag it, through the real interaction.
    use egui::{Event, PointerButton};
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry()); // end at [0.5, 0.65]

    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 200.0));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect, None);
        },
        app,
    );
    let press = |pressed, p: egui::Pos2| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    // The end handle sits at (0.5, 0.65)·200 = (100, 130). Grab and drag it
    // to (150, 40) = uv (0.75, 0.2).
    harness.event(press(true, egui::pos2(100.0, 130.0)));
    harness.step();
    harness.event(Event::PointerMoved(egui::pos2(150.0, 40.0)));
    harness.step();
    harness.event(press(false, egui::pos2(150.0, 40.0)));
    harness.step();

    let app = harness.state();
    match &app.develop.working().masks[0].components[0].geometry {
        MaskGeometry::Linear { start, end } => {
            assert_eq!(*start, [0.5, 0.35], "start untouched");
            assert!(
                (end[0] - 0.75).abs() < 0.02 && (end[1] - 0.2).abs() < 0.02,
                "end dragged to ~(0.75, 0.2), got {end:?}"
            );
        }
        _ => panic!("expected a linear mask"),
    }
    assert!(
        app.mask_edit().unwrap().handle_drag.is_none(),
        "handle released"
    );
}
