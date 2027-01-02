use super::smoke_helpers::*;
use super::*;

#[test]
fn the_ai_select_menu_offers_every_target_in_the_new_mask_row() {
    // The menu is the only way to reach an AI selection now that the
    // Subject/Background buttons are gone (#236), so pin that opening it
    // really lists all eight entries. Deliberately does not *click* one: a
    // click starts the real worker, which would fetch a 187 MB model before
    // it could fail on the fake asset's path.
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.masking_controls(ui), app);
    harness.set_size(egui::vec2(400.0, 700.0));
    harness.run();

    // The entries live in a popup, so the menu must be opened first.
    harness.get_by_label("AI Select ⏷").click();
    harness.run();

    for ai in subject_select::AiTarget::ALL {
        harness.get_by_label(ai.label());
    }
    assert!(
        !harness.state().subject.is_busy(),
        "opening the menu must not start a job"
    );
}

#[test]
fn a_labeled_raster_shows_its_target_in_the_mask_list() {
    // The mask list used to hardcode "Subject" for every raster; now it
    // names the selection that baked it, and still says "Subject" for
    // pre-#236 catalogs that carry no source.
    let cov = [1.0f32, 0.0];
    assert_eq!(
        geometry_label(&MaskGeometry::raster_from_coverage_with_source(
            2,
            1,
            &cov,
            Some(rpe_core::RasterSource::Sky),
        )),
        "Sky"
    );
    assert_eq!(
        geometry_label(&MaskGeometry::raster_from_coverage_with_source(
            2,
            1,
            &cov,
            Some(rpe_core::RasterSource::Building),
        )),
        "Building"
    );
    assert_eq!(
        geometry_label(&MaskGeometry::raster_from_coverage(2, 1, &cov)),
        "Subject",
        "a sourceless raster predates targets and was a Subject selection"
    );
}

#[test]
fn img_uv_inverts_the_image_rect() {
    // Screen point -> normalized frame coord, the inverse of the image
    // rect the preview paints under (any) zoom/pan.
    let r = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
    assert_eq!(img_uv(r, egui::pos2(10.0, 20.0)), [0.0, 0.0]);
    assert_eq!(img_uv(r, egui::pos2(210.0, 120.0)), [1.0, 1.0]);
    assert_eq!(img_uv(r, egui::pos2(110.0, 70.0)), [0.5, 0.5]);
    // Off-image is allowed (a stroke may spill past the frame edge).
    let uv = img_uv(r, egui::pos2(0.0, 0.0));
    assert!(uv[0] < 0.0 && uv[1] < 0.0);
}

#[test]
fn oriented_from_view_inverts_the_view_crop() {
    // #270: `view.final_dims(ow, oh)` must recover the displayed `full`
    // size `oriented_from_view` was derived from — the self-consistency
    // the mask-anchor mapping relies on.
    let view = Crop {
        x: 0.1,
        y: 0.2,
        width: 0.5,
        height: 0.3,
        angle: 0.0,
    };
    let full = egui::vec2(320.0, 240.0);
    let (ow, oh) = oriented_from_view(full, view);
    let recovered = view.final_dims(ow, oh);
    assert!(
        (recovered.0 - full.x).abs() < 1e-3 && (recovered.1 - full.y).abs() < 1e-3,
        "recovered {recovered:?}, expected {full:?}"
    );
}

#[test]
fn new_components_are_anchored_to_the_current_crop() {
    // #270: every authoring site anchors a fresh component to the crop
    // active right now, so a mask created and re-cropped in the same
    // session (before any save) is fixed too, not just a loaded catalog.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    let crop = Crop {
        x: 0.1,
        y: 0.05,
        width: 0.7,
        height: 0.6,
        angle: 3.0,
    };
    app.develop.working_mut().crop = Some(crop);

    app.add_geometry_mask(default_linear_geometry());
    assert_eq!(
        app.develop.working_mut().masks[0].components[0].anchor,
        Some(crop),
        "add_geometry_mask must anchor to the current crop"
    );

    app.add_component(default_radial_geometry(), CombineOp::Add);
    let ci = app.develop.working_mut().masks[0].components.len() - 1;
    assert_eq!(
        app.develop.working_mut().masks[0].components[ci].anchor,
        Some(crop),
        "add_component must anchor to the current crop"
    );
}

#[test]
fn handle_drag_lands_on_content_for_a_component_anchored_under_an_older_crop() {
    // #270: a component authored under crop A must still take a handle
    // drag onto the correct *content* position after the current crop
    // moves to B — the drag's display-space uv maps through the anchor,
    // not straight into the geometry.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_linear_geometry());
    let anchor = app.develop.working_mut().masks[0].components[0]
        .anchor
        .expect("just-authored component is anchored");
    assert_eq!(anchor, Crop::default(), "authored at the full-frame crop");

    // Re-crop after authoring: tighter and aspect-changed vs. the anchor.
    let view = Crop {
        x: 0.25,
        y: 0.0,
        width: 0.5,
        height: 0.5,
        angle: 0.0,
    };
    app.develop.working_mut().crop = Some(view);

    let full = egui::vec2(400.0, 300.0);
    let display_uv = [0.5, 0.5]; // the point the user actually clicked
    let anchor_uv = app.to_anchor_uv(display_uv, full);
    app.drag_mask_handle(MaskHandle::LinearStart, anchor_uv);

    let MaskGeometry::Linear { start, .. } =
        app.develop.working_mut().masks[0].components[0].geometry
    else {
        panic!("expected Linear geometry");
    };
    assert_eq!(start, anchor_uv, "drag writes the anchor-space coordinate");

    // That anchor-space coordinate must map back to the exact content
    // point the user clicked, through the current view.
    let (ow, oh) = oriented_from_view(full, view);
    let back_to_display = anchor.remap_uv(&view, start, ow, oh);
    assert!(
        (back_to_display[0] - display_uv[0]).abs() < 1e-4
            && (back_to_display[1] - display_uv[1]).abs() < 1e-4,
        "handle must land on the clicked content point: {back_to_display:?}"
    );
}

#[test]
fn overlay_cache_invalidates_when_the_crop_changes() {
    // #270: the overlay's coverage now depends on the view crop, so a
    // crop change alone — the mask value itself unchanged — must still
    // invalidate the cached texture rather than serving a stale one.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry());
    let id = app.session.active_id().expect("active test asset");
    let path = app.asset(id).expect("test asset").path.clone();
    let version = app
        .develop
        .working_version
        .expect("sync_working loaded a version");
    app.preview_state.preview_mut().seed_mask_coverage_for_test(
        id,
        version,
        &path,
        0,
        RenderedMaskCoverage {
            width: 2,
            height: 2,
            coverage: vec![1.0; 4],
        },
    );

    let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 150.0));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.mask_interact_and_paint(ui, &ctx, rect, rect, None);
        },
        app,
    );
    harness.step();

    let view_a = harness
        .state()
        .mask_edit()
        .and_then(|e| e.overlay.as_ref())
        .map(|o| o.view)
        .expect("overlay must build on the first frame");
    assert_eq!(view_a, Crop::default(), "starts at the identity crop");

    // Change the crop; the mask itself is untouched.
    let new_crop = Crop {
        x: 0.1,
        y: 0.1,
        width: 0.6,
        height: 0.5,
        angle: 0.0,
    };
    harness.state_mut().develop.working_mut().crop = Some(new_crop);
    harness.step();

    let view_b = harness
        .state()
        .mask_edit()
        .and_then(|e| e.overlay.as_ref())
        .map(|o| o.view)
        .expect("overlay must still exist");
    assert_eq!(
        view_b, new_crop,
        "overlay cache must rebuild against the new view crop"
    );
}

#[test]
fn middle_drag_delta_pans_only_with_middle_down_over_the_preview() {
    let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 150.0));
    let inside = egui::pos2(100.0, 75.0);
    let outside = egui::pos2(400.0, 75.0);
    let delta = egui::vec2(12.0, -8.0);

    // Middle held, pointer over the preview -> pans by the frame delta.
    assert_eq!(
        middle_drag_delta(true, Some(inside), area, delta),
        delta,
        "middle-drag over the preview pans"
    );
    // No middle button -> no pan (so a primary paint drag never pans).
    assert_eq!(
        middle_drag_delta(false, Some(inside), area, delta),
        egui::Vec2::ZERO,
        "primary/no-button drag does not pan"
    );
    // Pointer off the preview -> no pan.
    assert_eq!(
        middle_drag_delta(true, Some(outside), area, delta),
        egui::Vec2::ZERO,
        "middle-drag off the preview does not pan"
    );
    // No pointer position -> no pan.
    assert_eq!(middle_drag_delta(true, None, area, delta), egui::Vec2::ZERO);
}

#[test]
fn painting_after_zoom_and_pan_maps_to_the_panned_frame() {
    // The AC's core: with the view zoomed in and then panned (as a middle
    // drag does), a brush press at a fixed screen point must map to the
    // normalized frame coord under the *panned* image rect — and panning
    // must actually move that mapping.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
    let full = egui::vec2(400.0, 300.0);
    let ppp = 1.0;
    let screen = egui::pos2(200.0, 150.0); // viewport center

    // Fit first (caches the frame so zoom_by/pan have geometry to work with),
    // then zoom to 200%.
    app.preview_state.zoom_mut().image_rect(viewport, full, ppp);
    app.preview_state.zoom_mut().zoom_by(2.0, None);
    let zoomed_rect = app.preview_state.zoom_mut().image_rect(viewport, full, ppp);
    assert!(!app.preview_state.zoom().is_fit(), "zoomed in");
    let before_center = app.preview_state.zoom().center();
    let uv_before = img_uv(zoomed_rect, screen);

    // Pan right/down by (40, 30) points — the same call the middle-drag makes.
    app.preview_state.zoom_mut().pan(egui::vec2(40.0, 30.0));
    let panned_rect = app.preview_state.zoom_mut().image_rect(viewport, full, ppp);

    // The pan shifted the pinned center and moved the image rect on screen.
    assert_ne!(
        app.preview_state.zoom().center(),
        before_center,
        "pan moved the view"
    );
    assert!(
        (panned_rect.left() - zoomed_rect.left() - 40.0).abs() < 0.5
            && (panned_rect.top() - zoomed_rect.top() - 30.0).abs() < 0.5,
        "image rect tracked the pan delta"
    );

    // A brush press at the same screen point now lands at a different, and
    // correct, normalized coord — proving painting tracks the pan.
    app.brush_begin(panned_rect, screen);
    let landed = brush_strokes(&app, 0)[0].points[0].pos;
    assert_eq!(landed, img_uv(panned_rect, screen));
    assert_ne!(
        landed, uv_before,
        "the same screen point maps differently after panning"
    );
}

#[test]
fn a_brush_stroke_creates_the_mask_and_lands_as_one_undo_step() {
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some());
    assert!(
        app.develop.working().masks.is_empty(),
        "no mask until the first stroke"
    );

    // A press+drag over a 100x100 image, then release.
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    app.brush_begin(r, egui::pos2(50.0, 50.0));
    app.brush_extend(r, egui::pos2(60.0, 50.0));
    app.brush_extend(r, egui::pos2(70.0, 50.0));

    // One mask, one stroke, three samples mapped to normalized coords.
    assert_eq!(
        app.develop.working().masks.len(),
        1,
        "the first stroke created a mask"
    );
    assert_eq!(app.mask_edit().unwrap().active, Some(0));
    let strokes = brush_strokes(&app, 0);
    assert_eq!(strokes.len(), 1, "one stroke");
    assert_eq!(strokes[0].points.len(), 3, "three samples");
    assert_eq!(strokes[0].points[0].pos, [0.5, 0.5]);
    assert_eq!(strokes[0].points[2].pos, [0.7, 0.5]);
    // Brush params were captured onto the stroke.
    assert_eq!(strokes[0].size, BrushParams::default().size);

    // Releasing the pointer commits the whole stroke as a single undo step.
    app.commit_edit();
    assert_eq!(
        app.develop.history.undo.len(),
        1,
        "the stroke is one undo step"
    );

    // Undo removes the stroke (and the mask created with it); the session
    // re-points to "no active mask".
    app.undo();
    assert!(
        app.develop.working().masks.is_empty(),
        "undo removed the stroke+mask"
    );
    assert_eq!(app.mask_edit().unwrap().active, None);

    // A local-adjustment edit on a mask is its own undo step.
    app.redo();
    assert_eq!(app.develop.working().masks.len(), 1);
    app.develop.working_mut().masks[0].adjustments.exposure = 1.0;
    app.commit_edit();
    assert_eq!(
        app.develop.history.undo.len(),
        2,
        "the slider edit is a second step"
    );
}

#[test]
fn mask_color_and_effects_sliders_are_present() {
    // The masking panel must expose Lightroom's mask Color group and
    // Dehaze, not just tone. `slider_description_is_complete` separately
    // guarantees each of them carries a tooltip.
    use egui_kittest::kittest::{NodeT, Queryable};
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    // The adjustments block only renders once a mask exists.
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    app.brush_begin(r, egui::pos2(50.0, 50.0));
    app.brush_extend(r, egui::pos2(55.0, 50.0));

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.masking_controls(ui), app);
    harness.set_size(egui::vec2(400.0, 1200.0));
    harness.run();
    let labels: Vec<String> = harness
        .query_all_by_role(egui::accesskit::Role::Slider)
        .filter_map(|n| n.accesskit_node().label())
        .collect();
    for want in ["Temp", "Tint", "Hue", "Dehaze"] {
        assert!(
            labels.iter().any(|l| l == want),
            "masking panel is missing the {want} slider; found {labels:?}"
        );
    }
}

#[test]
fn mask_color_slider_edit_is_one_undo_step() {
    // Same settle-per-step contract the tone sliders already have: the
    // panel's shared `changed` flag routes every new slider through one
    // `stage_working(DevelopAction::Mask)`.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    app.brush_begin(r, egui::pos2(50.0, 50.0));
    app.brush_extend(r, egui::pos2(55.0, 50.0));
    app.commit_edit();
    let before = app.develop.history.undo.len();

    app.develop.working_mut().masks[0].adjustments.dehaze = 40.0;
    app.develop.working_mut().masks[0].adjustments.temp = -25.0;
    app.commit_edit();
    assert_eq!(
        app.develop.history.undo.len(),
        before + 1,
        "one settle of the color/effects sliders is one undo step"
    );
}

#[test]
fn auto_mask_checkbox_applies_to_subsequent_strokes_only() {
    // AC4: ticking "Auto Mask" mid-session must not retroactively re-gate
    // strokes already painted — only strokes painted after the click carry
    // it.
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();

    // First stroke, painted with the brush's default (Auto Mask off)
    // params, directly — `masking_controls` only shows the brush block
    // once a brush component exists, so this must come before the
    // harness renders it.
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    app.brush_begin(r, egui::pos2(50.0, 50.0));
    app.brush_extend(r, egui::pos2(55.0, 50.0));

    // Drive the real checkbox through kittest.
    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.masking_controls(ui), app);
    harness.set_size(egui::vec2(400.0, 600.0));
    harness.run();
    harness.get_by_label("Auto Mask").click();
    harness.run();
    assert!(
        harness.state().mask_edit().unwrap().brush.auto_mask,
        "the checkbox click must flip the session-remembered brush param"
    );

    // Second stroke, painted after the click, through the harness's owned
    // app state.
    harness.state_mut().brush_begin(r, egui::pos2(70.0, 50.0));
    harness.state_mut().brush_extend(r, egui::pos2(75.0, 50.0));

    let strokes = brush_strokes(harness.state(), 0);
    assert_eq!(strokes.len(), 2, "two strokes painted");
    assert!(
        !strokes[0].auto_mask,
        "the first stroke predates the checkbox click"
    );
    assert!(
        strokes[1].auto_mask,
        "the second stroke was painted after ticking Auto Mask"
    );
}

#[test]
fn one_click_starts_a_linear_mask_without_a_brush_detour() {
    // From a cold develop panel (no mask session), the Linear entry enters
    // masking and arms gradient placement — no Brush click.
    let (mut app, _ids) = app_with_photos(1);
    assert!(app.mask_edit().is_none(), "cold panel: not masking");
    assert!(app.develop.working().masks.is_empty());

    app.start_geometry_mask(default_linear_geometry());

    assert!(app.develop.working().masks.is_empty());
    assert!(matches!(
        app.mask_edit()
            .unwrap()
            .placement
            .as_ref()
            .unwrap()
            .geometry,
        MaskGeometry::Linear { .. }
    ));
}

#[test]
fn one_click_starts_a_radial_mask_without_a_brush_detour() {
    let (mut app, _ids) = app_with_photos(1);
    app.start_geometry_mask(default_radial_geometry());
    assert!(app.develop.working().masks.is_empty());
    assert!(matches!(
        app.mask_edit()
            .unwrap()
            .placement
            .as_ref()
            .unwrap()
            .geometry,
        MaskGeometry::Radial { .. }
    ));
}

#[test]
fn brush_entry_still_starts_an_empty_paintable_session() {
    // Brush entry keeps its old behavior: enter masking, but create no mask
    // until the first stroke.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_mask_mode();
    assert!(app.mask_edit().is_some(), "entered masking");
    assert!(
        app.develop.working().masks.is_empty(),
        "no mask until the first brush stroke"
    );
}

#[test]
fn one_click_gradient_entry_is_a_noop_while_cropping() {
    // Crop owns the pointer and is mutually exclusive with masking, so the
    // gradient entry must not open masking or create a mask mid-crop.
    let (mut app, _ids) = app_with_photos(1);
    app.enter_crop_mode();
    assert!(app.crop_edit().is_some());
    app.start_geometry_mask(default_linear_geometry());
    assert!(app.mask_edit().is_none(), "still cropping, not masking");
    assert!(
        app.develop.working().masks.is_empty(),
        "no mask created mid-crop"
    );
}

#[test]
fn brush_size_shortcuts_resize_without_adding_a_mask() {
    for preview in [false, true] {
        let (mut app, _) = app_in_develop();
        app.start_geometry_mask(crate::mask_geometry::empty_brush_geometry());
        let mut h = crate::a11y_harness::launch(app, preview);
        let initial = h.state().mask_edit().unwrap().brush.size;
        h.key_press(egui::Key::CloseBracket);
        crate::a11y_harness::settle(&mut h);
        assert!(h.state().mask_edit().unwrap().brush.size > initial);
        h.key_press(egui::Key::OpenBracket);
        crate::a11y_harness::settle(&mut h);
        assert!((h.state().mask_edit().unwrap().brush.size - initial).abs() < 1e-6);
        assert!(h.state().develop.working().masks.is_empty());
    }
}

#[test]
fn duplicate_composite_mask_is_independent_and_undoable() {
    let (mut app, _) = crate::smoke_helpers::app_in_develop();
    let ctx = egui::Context::default();
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry());
    app.add_component(default_linear_geometry(), CombineOp::Subtract);
    let original = &mut app.develop.working_mut().masks[0];
    original.name = Some("Foreground".into());
    original.adjustments.exposure = 0.75;
    original.components[1].invert = true;
    app.stage_working(DevelopAction::Mask);
    app.record_history(&ctx);
    let original = app.develop.working().masks[0].clone();

    app.duplicate_mask(0);
    app.record_history(&ctx);
    assert_eq!(app.develop.working().masks, vec![original.clone(); 2]);
    assert_eq!(app.mask_edit().unwrap().active, Some(1));
    app.undo();
    assert_eq!(app.develop.working().masks, vec![original.clone()]);
    app.redo();

    let copy = &mut app.develop.working_mut().masks[1];
    copy.adjustments.exposure = 0.;
    copy.components.remove(1);
    assert_eq!(app.develop.working().masks[0], original);
}

#[test]
fn duplicate_component_preserves_selection_geometry_and_uses_neutral_mask() {
    let (mut app, _) = crate::smoke_helpers::app_in_develop();
    let ctx = egui::Context::default();
    app.enter_mask_mode();
    app.add_geometry_mask(default_radial_geometry());
    app.add_component(default_linear_geometry(), CombineOp::Subtract);
    let parent = &mut app.develop.working_mut().masks[0];
    parent.adjustments.exposure = 0.75;
    parent.opacity = 0.45;
    parent.invert = true;
    let child = &mut parent.components[1];
    child.name = Some("Refinement".into());
    child.anchor = Some(Crop {
        x: 0.1,
        width: 0.7,
        ..Crop::default()
    });
    child.invert = true;
    child.range = Some(rpe_core::RangeMask {
        low: 0.2,
        high: 0.8,
        ..Default::default()
    });
    app.stage_working(DevelopAction::Mask);
    app.record_history(&ctx);
    let parent = app.develop.working().masks[0].clone();
    let mut expected = parent.components[1].clone();
    expected.op = CombineOp::Add;

    app.duplicate_mask_component(0, 1);
    app.record_history(&ctx);
    let masks = &app.develop.working().masks;
    assert_eq!(masks[0], parent);
    assert_eq!(masks[1].components, vec![expected]);
    assert!(masks[1].adjustments.is_identity());
    assert_eq!(masks[1].opacity, 1.0);
    assert!(!masks[1].invert);
    assert_eq!(app.active_mask_component(), Some((1, 0)));
    app.undo();
    assert_eq!(app.develop.working().masks, vec![parent]);
}
