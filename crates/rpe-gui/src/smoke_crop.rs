//! Crop-canvas gesture smoke tests: the drag zones and the pan hold, driven
//! through `crop_interact_and_paint` with real pointer and key input (#417).

use super::smoke_helpers::*;
use super::*;

/// Center of the default (full-frame) crop rect, well clear of every edge
/// and corner hit band.
fn interior() -> egui::Pos2 {
    CROP_CANVAS_IMG.center()
}

/// Dragging anywhere inside the crop moves the rect — the whole interior is
/// the move gesture now, not a central nub.
#[test]
fn interior_drag_moves_the_crop_not_the_view() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    // Start from a full-frame crop shrunk enough that it has room to move.
    harness.state_mut().crop_edit_mut().unwrap().crop = Crop {
        x: 0.2,
        y: 0.2,
        width: 0.4,
        height: 0.4,
        angle: 0.0,
    };
    harness.run();
    let before = harness.state().crop_edit().unwrap().crop;
    let center = harness.state().preview_state.zoom().center();

    let from = interior();
    drag_pointer(&mut harness, from, from + egui::vec2(40.0, 20.0));

    let after = harness.state().crop_edit().unwrap().crop;
    assert!(
        after.x > before.x && after.y > before.y,
        "interior drag must move the crop rect: {before:?} -> {after:?}"
    );
    assert_eq!(
        (after.width, after.height),
        (before.width, before.height),
        "a move must not resize the crop"
    );
    assert_eq!(
        harness.state().preview_state.zoom().center(),
        center,
        "a move must not pan the view"
    );
}

/// A full-frame crop — the default on entering crop mode — cannot move: its
/// footprint fills the image, so the clamp pins it. Dragging its interior is
/// therefore inert: the interior always drags the crop, and here there is
/// nowhere for the crop to go. Space+drag is how you pan (#422).
#[test]
fn full_frame_crop_interior_drag_is_inert() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    let before = harness.state().crop_edit().unwrap().crop;
    assert!(before.is_full_frame(), "crop mode opens on the full frame");
    let center = harness.state().preview_state.zoom().center();

    let from = interior();
    drag_pointer(&mut harness, from, from + egui::vec2(40.0, 20.0));

    assert_eq!(
        harness.state().crop_edit().unwrap().crop,
        before,
        "a full-frame crop has no room to move"
    );
    assert_eq!(
        harness.state().preview_state.zoom().center(),
        center,
        "and the interior no longer falls through to a view pan"
    );
}

/// Every press outside the crop that the resize handles don't claim rotates —
/// including out in the gutter beyond the image itself. There is no longer a
/// band to hunt for, and no drag-the-margin-to-pan fallback to compete with.
#[test]
fn a_gutter_press_rotates_the_crop() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    harness.state_mut().crop_edit_mut().unwrap().crop = Crop {
        x: 0.2,
        y: 0.2,
        width: 0.4,
        height: 0.4,
        angle: 0.0,
    };
    harness.run();
    let center = harness.state().preview_state.zoom().center();

    // Well outside the image rect, not merely outside the crop.
    let from = egui::pos2(CROP_CANVAS_IMG.left() - 60.0, CROP_CANVAS_IMG.center().y);
    drag_pointer(&mut harness, from, from + egui::vec2(0.0, 60.0));

    let after = harness.state().crop_edit().unwrap().crop;
    assert_ne!(after.angle, 0.0, "a gutter drag must straighten the crop");
    assert_eq!(
        harness.state().preview_state.zoom().center(),
        center,
        "and must not pan the view"
    );
}

/// The resize handles still own the band they grab in, just outside the rect —
/// rotating everywhere outside must not steal a press meant for a handle.
#[test]
fn a_press_on_the_resize_margin_resizes_rather_than_rotating() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    harness.state_mut().crop_edit_mut().unwrap().crop = Crop {
        x: 0.2,
        y: 0.2,
        width: 0.4,
        height: 0.4,
        angle: 0.0,
    };
    harness.run();
    let before = harness.state().crop_edit().unwrap().crop;

    // Just outside the left edge, inside the handle's outward reach.
    let edge = crop::to_screen(CROP_CANVAS_IMG, before.x, before.y + before.height / 2.0);
    let from = edge - egui::vec2(crop::HANDLE_HIT_RADIUS - 4.0, 0.0);
    drag_pointer(&mut harness, from, from + egui::vec2(-30.0, 0.0));

    let after = harness.state().crop_edit().unwrap().crop;
    assert_eq!(after.angle, 0.0, "the resize margin must not rotate");
    assert!(
        after.width > before.width,
        "it must resize instead: {before:?} -> {after:?}"
    );
}

/// Mid-resize, the latched gesture keeps its own cursor. A resize that clamps
/// at the minimum width leaves the pointer far outside the crop, where a press
/// *would* rotate — but the pointer must not vanish and sprout a rotate glyph
/// while the user is actively dragging a handle.
#[test]
fn a_clamped_resize_does_not_switch_to_the_rotate_cursor() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    harness.state_mut().crop_edit_mut().unwrap().crop = Crop {
        x: 0.4,
        y: 0.4,
        width: 0.2,
        height: 0.2,
        angle: 0.0,
    };
    harness.run();
    let crop_before = harness.state().crop_edit().unwrap().crop;

    // Press the left edge, then drag far right so the rect clamps at MIN_CROP
    // and the pointer ends up well outside it.
    let edge = crop::to_screen(
        CROP_CANVAS_IMG,
        crop_before.x,
        crop_before.y + crop_before.height / 2.0,
    );
    harness.input_mut().events.extend([
        egui::Event::PointerMoved(edge),
        egui::Event::PointerButton {
            pos: edge,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        },
    ]);
    harness.run();
    for dx in [40.0, 200.0] {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(edge + egui::vec2(dx, 0.0)));
        harness.run();
    }

    let after = harness.state().crop_edit().unwrap().crop;
    assert!(
        after.width <= crop::MIN_CROP + 1e-4,
        "the drag should have clamped the crop to its minimum: {after:?}"
    );
    assert_eq!(
        harness.output().platform_output.cursor_icon,
        egui::CursorIcon::ResizeHorizontal,
        "a latched resize keeps the resize cursor even once the pointer          leaves the clamped rect"
    );
}

/// Space+drag pans the view and leaves the crop alone — the gesture that
/// replaces the interior falling through to a pan.
#[test]
fn space_drag_pans_the_view_without_changing_the_crop() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    harness.state_mut().crop_edit_mut().unwrap().crop = Crop {
        x: 0.2,
        y: 0.2,
        width: 0.4,
        height: 0.4,
        angle: 0.0,
    };
    harness.run();
    let before = harness.state().crop_edit().unwrap().crop;
    let center = harness.state().preview_state.zoom().center();

    with_key_held(&mut harness, egui::Key::Space, |harness| {
        let from = interior();
        drag_pointer(harness, from, from + egui::vec2(40.0, 20.0));
    });

    assert_eq!(
        harness.state().crop_edit().unwrap().crop,
        before,
        "the pan hold must leave the crop rect untouched"
    );
    assert_ne!(
        harness.state().preview_state.zoom().center(),
        center,
        "Space+drag must pan the view"
    );
}

/// Space is the pan hold in crop mode, so it must not also toggle zoom
/// there — pressing it leaves fit/zoom state alone.
#[test]
fn space_does_not_toggle_zoom_in_crop_mode() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    let fit = harness.state().preview_state.zoom().is_fit();

    with_key_held(&mut harness, egui::Key::Space, |_| {});

    assert_eq!(
        harness.state().preview_state.zoom().is_fit(),
        fit,
        "Space in crop mode is the pan hold, not toggle-zoom"
    );
}

/// A crop with room to grow in every direction, so a corner drag is never
/// clamped by the frame and the assertions read the gesture, not the bound.
fn seeded_crop(harness: &mut egui_kittest::Harness<'static, RpeApp>) -> Crop {
    let crop = Crop {
        x: 0.2,
        y: 0.2,
        width: 0.4,
        height: 0.2,
        angle: 0.0,
    };
    harness.state_mut().crop_edit_mut().unwrap().crop = crop;
    harness.run();
    crop
}

/// Screen position of `crop`'s bottom-right corner handle.
fn bottom_right(crop: &Crop) -> egui::Pos2 {
    crop::to_screen(CROP_CANVAS_IMG, crop.x + crop.width, crop.y + crop.height)
}

fn shift() -> egui::Modifiers {
    egui::Modifiers {
        shift: true,
        ..Default::default()
    }
}

fn ratio(c: &Crop) -> f32 {
    c.width / c.height
}

/// Holding the constrain modifier during a free corner drag freezes the
/// crop's proportions: an off-ratio drag that would otherwise reshape the
/// rect grows it instead (#416).
#[test]
fn shift_holds_the_aspect_ratio_during_a_free_drag() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    let before = seeded_crop(&mut harness);
    assert!(
        !harness.state().crop_edit().unwrap().locked,
        "the constraint is a freeform-only gesture"
    );

    // Drag the corner down far more than right: freeform this would squash
    // the ratio toward 1, so holding it is a visible difference.
    let from = bottom_right(&before);
    let to = from + egui::vec2(20.0, 60.0);
    drag_pointer_with_modifiers(
        &mut harness,
        from,
        &[(from.lerp(to, 0.5), shift()), (to, shift())],
    );

    let after = harness.state().crop_edit().unwrap().crop;
    assert!(
        (ratio(&after) - ratio(&before)).abs() < 1e-3,
        "ratio held: {} -> {}",
        ratio(&before),
        ratio(&after)
    );
    assert!(
        after.height > before.height,
        "the drag still resized the crop: {before:?} -> {after:?}"
    );
}

/// The same drag without the modifier reshapes freely — the control that
/// proves the test above is measuring the constraint and not a no-op.
#[test]
fn the_same_drag_without_the_modifier_reshapes_freely() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    let before = seeded_crop(&mut harness);

    let from = bottom_right(&before);
    drag_pointer(&mut harness, from, from + egui::vec2(20.0, 60.0));

    let after = harness.state().crop_edit().unwrap().crop;
    assert!(
        (ratio(&after) - ratio(&before)).abs() > 1e-2,
        "freeform must change the ratio: {} -> {}",
        ratio(&before),
        ratio(&after)
    );
}

/// Releasing the modifier returns to freeform from the constrained rect,
/// without the rect jumping.
#[test]
fn releasing_the_modifier_resumes_freeform_without_a_jump() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    let before = seeded_crop(&mut harness);

    // Leg one, Shift held: an off-ratio drag that must hold the proportions.
    let from = bottom_right(&before);
    let mid = from + egui::vec2(20.0, 40.0);
    drag_pointer_with_modifiers(&mut harness, from, &[(mid, shift()), (mid, shift())]);
    let held = harness.state().crop_edit().unwrap().crop;
    assert!(
        (ratio(&held) - ratio(&before)).abs() < 1e-3,
        "leg one holds the ratio: {} -> {}",
        ratio(&before),
        ratio(&held)
    );

    // Leg two, released: freeform resumes *from the constrained rect* — no
    // jump back to where an unconstrained drag would have put it, and the
    // ratio is free to move again.
    let from = bottom_right(&held);
    let to = from + egui::vec2(0.0, 40.0);
    drag_pointer_with_modifiers(
        &mut harness,
        from,
        &[
            (from.lerp(to, 0.5), egui::Modifiers::default()),
            (to, egui::Modifiers::default()),
        ],
    );

    let after = harness.state().crop_edit().unwrap().crop;
    assert!(
        (after.width - held.width).abs() < 1e-3,
        "no jump on release: the freeform leg continues from the constrained \
         rect, so a vertical drag leaves the width alone ({} -> {})",
        held.width,
        after.width
    );
    assert!(
        (ratio(&after) - ratio(&held)).abs() > 1e-2,
        "the freeform leg must be free to change the ratio again: {} -> {}",
        ratio(&held),
        ratio(&after)
    );
}

/// A drag whose modifier goes down and comes back up within the one gesture
/// is a single undo entry — the modal-undo parity rule in `AGENTS.md`.
#[test]
fn a_modifier_modulated_drag_is_one_undo_entry() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    let before = seeded_crop(&mut harness);
    // Settle the seeded rect as its own step, so the drag below is the only
    // thing a single undo can peel off.
    harness.state_mut().write_through_crop();
    harness.state_mut().commit_edit();
    harness.run();

    // One continuous gesture: Shift down for the middle of it, up by the end.
    let from = bottom_right(&before);
    let a = from + egui::vec2(20.0, 20.0);
    let b = a + egui::vec2(20.0, 20.0);
    let c = b + egui::vec2(20.0, 20.0);
    drag_pointer_with_modifiers(
        &mut harness,
        from,
        &[
            (a, egui::Modifiers::default()),
            (b, shift()),
            (c, egui::Modifiers::default()),
        ],
    );
    let after = harness.state().crop_edit().unwrap().crop;
    assert!(
        (after.width - before.width).abs() > 1e-3,
        "the gesture must have actually changed the crop"
    );

    harness.state_mut().write_through_crop();
    harness.state_mut().commit_edit();
    harness.state_mut().undo();
    harness.run();
    let undone = harness.state().crop_edit().unwrap().crop;
    assert!(
        (undone.width - before.width).abs() < 1e-4 && (undone.height - before.height).abs() < 1e-4,
        "one undo peels off the whole drag, not just the leg after the \
         modifier was released: expected {before:?}, got {undone:?}"
    );
}

/// A padlocked ratio owns the drag outright, so the modifier is inert there.
#[test]
fn shift_does_nothing_when_a_ratio_is_already_locked() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    seeded_crop(&mut harness);
    harness
        .state_mut()
        .set_crop_ratio(crop::AspectRatio::Ratio(1, 1));
    harness.run();
    let before = harness.state().crop_edit().unwrap().crop;
    assert!(harness.state().crop_edit().unwrap().locked);

    let from = bottom_right(&before);
    let to = from + egui::vec2(40.0, 10.0);
    drag_pointer_with_modifiers(
        &mut harness,
        from,
        &[(from.lerp(to, 0.5), shift()), (to, shift())],
    );

    let after = harness.state().crop_edit().unwrap().crop;
    // Square in *pixel* terms, which is what the padlock holds.
    let px = |c: &Crop| (c.width * CROP_CANVAS_IMG.aspect_ratio()) / c.height;
    assert!(
        (px(&after) - 1.0).abs() < 1e-2,
        "the padlocked square survives the modifier, got {}",
        px(&after)
    );
}

/// Outside crop mode Space keeps its toggle-zoom meaning.
#[test]
fn space_still_toggles_zoom_outside_crop_mode() {
    let (app, _) = app_in_develop();
    let mut harness = crop_canvas_harness(app);
    // Leave crop mode; the harness's canvas painting is a no-op without a
    // session, so only the shared key handler runs.
    harness
        .state_mut()
        .set_develop_tool_mode(DevelopToolMode::Edit);
    harness.run();
    let fit = harness.state().preview_state.zoom().is_fit();

    with_key_held(&mut harness, egui::Key::Space, |_| {});

    assert_ne!(
        harness.state().preview_state.zoom().is_fit(),
        fit,
        "Space in Develop must still toggle zoom"
    );
}

#[test]
fn preview_flips_locked_ratio_when_crossing_diagonal() {
    let (app, _) = app_in_develop();
    let mut h = crop_canvas_harness(app);
    crate::v2::enable(&h.ctx, true);
    h.state_mut().set_crop_ratio(crop::AspectRatio::Ratio(3, 2));
    h.run_steps(3);
    let rect = crop::crop_screen_rect(CROP_CANVAS_IMG, &h.state().crop_edit().unwrap().crop);
    let to = rect.left_top() + egui::vec2(rect.width() * 0.18, rect.height() * 0.87);
    drag_pointer(&mut h, rect.right_bottom(), to);
    assert_eq!(
        h.state().crop_edit().unwrap().ratio,
        crop::AspectRatio::Ratio(2, 3)
    );
}

#[test]
fn rotate_is_one_undo_step_atomic_with_crop() {
    let (mut app, _id) = app_in_develop();
    app.develop.working_mut().crop = Some(Crop {
        x: 0.0,
        y: 0.0,
        width: 0.5,
        height: 1.0,
        angle: 0.0,
    });
    let anchor = app.develop.working().crop.unwrap();
    let raster = MaskGeometry::Raster {
        width: 3,
        height: 2,
        data: vec![0, 1, 2, 3, 4, 5],
        source: None,
        frame: None,
    };
    let mut mask = Mask::from_geometry(raster.clone());
    mask.components[0].anchor = Some(anchor);
    app.develop.working_mut().masks.push(mask);
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    let steps_before = app.develop.history.undo.len();

    app.apply_orientation_delta(Orientation::Rotate90);
    app.commit_edit();
    assert_eq!(
        app.develop.history.undo.len(),
        steps_before + 1,
        "one press = one undo step"
    );
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate90)
    );
    assert_eq!(
        app.develop.working().crop,
        Some(Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 0.5,
            angle: 0.0,
        })
    );

    let component = &app.develop.working().masks[0].components[0];
    assert_eq!(component.anchor, app.develop.working().crop);
    assert_eq!(
        component.geometry,
        MaskGeometry::Raster {
            width: 2,
            height: 3,
            data: vec![3, 0, 4, 1, 5, 2],
            source: None,
            frame: None
        }
    );

    app.undo();
    assert_eq!(
        app.develop.working().masks[0].components[0].geometry,
        raster
    );
    assert_eq!(
        app.develop.working().masks[0].components[0].anchor,
        Some(anchor)
    );
    assert_eq!(app.develop.working().orientation, None);
    assert_eq!(app.develop.working().crop.unwrap().width, 0.5);

    app.redo();
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate90)
    );
    assert_eq!(app.develop.working().crop.unwrap().width, 1.0);
}
