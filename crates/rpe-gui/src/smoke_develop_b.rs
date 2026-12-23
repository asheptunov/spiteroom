use super::smoke_helpers::*;
use super::*;
use rpe_catalog::{Catalog, Module};
use rpe_core::{DevelopSettings, Orientation};

/// A version action (create/select/delete) must refresh the in-memory
/// asset cache (`self.assets`) for its own asset immediately, not leave it
/// to whatever unrelated action next calls `reload_assets` - otherwise
/// `export_settings_for` for that photo (once it's no longer the active
/// one) and the Library/filmstrip's `×N` version-count indicator would
/// read stale pre-mutation data (#276).
#[test]
fn version_actions_refresh_the_asset_cache_for_their_own_photo() {
    let (mut app, id) = app_in_develop();
    assert_eq!(app.asset(id).unwrap().versions.version_count, 1);

    app.create_version();
    app.develop.working_mut().exposure = 0.9;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    assert_eq!(
        app.asset(id).unwrap().versions.version_count,
        2,
        "the asset cache reflects the new version count immediately after create, \
         with no separate reload_assets() call needed"
    );
    assert_eq!(
        app.asset(id).unwrap().develop.exposure,
        0.9,
        "the asset cache's develop settings reflect the new active version's edits"
    );

    // Now switch the session to a different photo entirely (as a batch
    // export that doesn't include `id` would see it) and confirm the
    // stale-until-active-photo-changes risk doesn't apply either: `id`'s
    // cached row must already be fresh, independent of which photo is
    // active when a later read (e.g. an export) happens.
    let other_id = app.session.catalog.insert_asset(&fake_asset_n(99)).unwrap();
    app.reload_assets();
    app.session.set_active(other_id);
    app.sync_working();

    assert_eq!(
        app.export_settings_for(id).unwrap().exposure,
        0.9,
        "a batch export reading this photo after the session moved on still sees the version's own edits"
    );
    assert_eq!(app.asset(id).unwrap().versions.version_count, 2);
}

/// A rename collision must be visible in the UI via the returned
/// (deterministically suffixed) name, surfaced through the status line
/// when it differs from what the user typed (#276).
#[test]
fn rename_version_surfaces_collision_suffix_in_status() {
    let (mut app, _id) = app_in_develop();
    app.create_version(); // "Version 2" (or similar) alongside Primary
    let alt_id = app.develop.working_version.unwrap();

    app.develop.version_rename.begin(alt_id, "Primary");
    app.rename_version(alt_id);

    let renamed = app
        .develop
        .develop_versions
        .iter()
        .find(|v| v.id == alt_id)
        .unwrap();
    assert_ne!(
        renamed.name, "Primary",
        "a colliding name gets a deterministic suffix rather than clashing"
    );
    assert!(
        app.status.contains(&renamed.name) && app.status.contains("Primary"),
        "status surfaces the actual (suffixed) name when it differs from the request: {}",
        app.status
    );
}

/// A rename that doesn't collide is applied as-is with a plain
/// confirmation, and Primary can be renamed too (only its role is fixed).
#[test]
fn rename_version_applies_cleanly_when_no_collision() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    app.develop
        .version_rename
        .begin(primary_id, "My Primary Edit");
    app.rename_version(primary_id);

    assert_eq!(app.develop.develop_versions[0].name, "My Primary Edit");
    assert!(
        app.develop.develop_versions[0].is_primary,
        "role is unaffected by rename"
    );
    assert_eq!(app.status, "Develop version renamed.");
}

/// A case-only (or whitespace-only) rename request that resolves to the
/// version's own current name must NOT be reported as a collision with
/// "was already in use" - the catalog's no-op path returns the version's
/// existing name unchanged, which is not a naming collision with anyone,
/// let alone a different version (#276). Mirrors the equivalent snapshot
/// rename no-op test.
#[test]
fn rename_version_to_its_own_key_reports_no_change_not_a_collision() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    // "Primary" already is this version's name - a case-only request
    // must be a no-op, not a report of colliding with itself.
    app.develop.version_rename.begin(primary_id, " primary ");
    app.rename_version(primary_id);

    assert_eq!(
        app.develop.develop_versions[0].name, "Primary",
        "case/whitespace-only rename is a no-op"
    );
    assert_eq!(app.status, "Develop version name unchanged.");
}

/// Deleting the active alternative version returns the selection to
/// Primary (the catalog's own contract) and the app must re-sync to it;
/// deleting a non-active alternative leaves the current selection
/// untouched but still refreshes the version list/count (#276).
#[test]
fn delete_version_resyncs_when_active_else_only_refreshes_list() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    app.create_version();
    let alt_id = app.develop.working_version.unwrap();
    app.develop.working_mut().exposure = 0.5;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    assert_eq!(app.develop.develop_versions.len(), 2);

    // Delete the active (alt) version: must re-sync back to Primary.
    app.delete_version(alt_id);
    assert_eq!(
        app.develop.working_version,
        Some(primary_id),
        "deleting the active version returns to Primary"
    );
    assert_eq!(app.develop.develop_versions.len(), 1);
    assert!(app.develop.develop_versions[0].is_primary);

    // Create a fresh alternative, then delete it while a *different*
    // version (Primary) is active - selection must stay put.
    app.create_version();
    let alt2_id = app.develop.working_version.unwrap();
    app.select_version(primary_id);
    assert_eq!(app.develop.working_version, Some(primary_id));
    app.delete_version(alt2_id);
    assert_eq!(
        app.develop.working_version,
        Some(primary_id),
        "deleting a non-active version doesn't disturb the current selection"
    );
    assert_eq!(
        app.develop.develop_versions.len(),
        1,
        "the version list refreshes even without a re-sync"
    );
}

/// Primary can never be deleted: the app rejects the action locally
/// before it would reach the catalog, with a clear status message rather
/// than a raw propagated error (#276).
#[test]
fn delete_version_rejects_primary_without_a_raw_error() {
    let (mut app, _id) = app_in_develop();
    let primary_id = app.develop.working_version.unwrap();

    app.delete_version(primary_id);

    assert_eq!(
        app.develop.develop_versions.len(),
        1,
        "Primary is still present"
    );
    assert_eq!(
        app.develop.working_version,
        Some(primary_id),
        "the active version is unchanged"
    );
    assert_eq!(app.status, "The Primary Develop version can't be deleted.");
}

/// A photo switch restores each photo's own previously-selected Develop
/// version - not always Primary (#276) - and the same holds after a
/// simulated file-backed catalog reopen, since selection is a plain
/// persisted read (`active_develop_version`), not session-local state.
#[test]
fn photo_switch_and_file_backed_reopen_restore_selected_version_per_photo() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("versions.sqlite");
    let (first_id, second_id, first_alt_id);
    {
        let catalog = Catalog::open(&db).unwrap();
        first_id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
        second_id = catalog.insert_asset(&fake_asset_n(1)).unwrap();
        let mut app = RpeApp::new(catalog);

        // Photo 0: create and select an alternative.
        app.session.set_active(first_id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.create_version();
        first_alt_id = app.develop.working_version.unwrap();

        // Photo 1: stays on Primary.
        app.session.set_active(second_id);
        app.sync_working();
        let second_primary_id = app.develop.working_version.unwrap();

        // Switching back to photo 0 restores its alternative, not Primary.
        app.session.set_active(first_id);
        app.sync_working();
        assert_eq!(
            app.develop.working_version,
            Some(first_alt_id),
            "photo switch restores this photo's own selected version"
        );

        app.session.set_active(second_id);
        app.sync_working();
        assert_eq!(app.develop.working_version, Some(second_primary_id));
    }

    // Reopen the same catalog file entirely fresh and confirm the
    // per-photo selection survived (a plain persisted read, per
    // `active_develop_version`'s contract).
    {
        let catalog = Catalog::open(&db).unwrap();
        let mut app = RpeApp::new(catalog);
        app.session.set_active(first_id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        assert_eq!(
            app.develop.working_version,
            Some(first_alt_id),
            "the selected alternative survives a file-backed reopen"
        );
        assert!(!app
            .develop
            .develop_versions
            .iter()
            .any(|v| v.id == first_alt_id && v.is_primary));
    }
}

#[test]
fn v2_manual_noise_controls_have_tooltips_and_undoable_reset() {
    use egui_kittest::kittest::Queryable;
    let (app, id) = app_in_develop();
    let mut h = detail_harness(app, id);
    let role = egui::accesskit::Role::Slider;
    let labels = [
        "Color Detail",
        "Color Smoothness",
        "Luminance Detail",
        "Luminance Contrast",
    ];
    for label in labels {
        assert!(h.query_by_role_and_label(role, label).is_none());
    }
    let edit = h.state_mut().develop.working_mut();
    // Model a V2 edit saved before the manual filter revisions.
    edit.process_version = rpe_core::ProcessVersion::V2;
    edit.luma_nr = 60.;
    edit.luma_detail = 83.;
    edit.color_detail = 17.;
    edit.color_smoothness = 66.;
    edit.luma_contrast = 44.;
    h.state_mut().commit_edit();
    h.run();
    let before = h.state().develop.working().clone();
    for label in labels {
        assert!(slider_description(label).is_some());
        let rail = h.get_by_role_and_label(role, label).rect();
        primary_clicks(&mut h, rail.center(), 2);
        let signed = h.state().develop.working().signed_luminance;
        assert_eq!(signed, label.starts_with("Luminance"));
    }
    let saved = h.state().session.catalog.get(id).unwrap().unwrap().develop;
    assert_eq!((saved.luma_detail, saved.luma_contrast), (50., 0.));
    assert_eq!((saved.color_detail, saved.color_smoothness), (50., 50.));
    assert!(saved.protect_color_fringes);
    assert!(saved.preserve_point_colors);
    assert!(saved.signed_color_guide);
    assert!(saved.align_xtrans_color);
    assert!(saved.smooth_mottling);
    assert!(saved.smooth_bayer_shadows);
    assert!(saved.signed_luminance);
    assert!(saved.match_xtrans_preview);
    for _ in labels {
        h.state_mut().undo();
    }
    assert_eq!(h.state().develop.working(), &before);
}

#[test]
fn v2_manual_noise_controls_require_color_and_accept_keyboard_input() {
    use egui_kittest::kittest::Queryable;
    let (mut app, id) = app_in_develop();
    let edit = app.develop.working_mut();
    edit.upgrade_process();
    edit.color_nr = 0.;
    app.commit_edit();
    let mut h = detail_harness(app, id);
    let role = egui::accesskit::Role::Slider;
    let labels = ["Color Detail", "Color Smoothness"];
    for label in labels {
        let rect = h.get_by_role_and_label(role, label).rect();
        primary_clicks(&mut h, rect.right_center() - egui::vec2(8., 0.), 1);
    }
    let edit = h.state().develop.working();
    assert_eq!((edit.color_detail, edit.color_smoothness), (50., 50.));
    h.state_mut().develop.working_mut().color_nr = 25.;
    h.run();
    for label in labels {
        h.get_by_role_and_label(role, label).focus();
        h.run();
        h.key_press(egui::Key::ArrowRight);
        h.run();
    }
    let edit = h.state().develop.working();
    assert!(edit.color_detail > 50. && edit.color_smoothness > 50.);
}

#[test]
fn detail_nr_controls_have_tooltips_and_double_click_defaults() {
    use egui_kittest::kittest::Queryable;
    let (mut app, id) = app_in_develop();
    app.develop.working_mut().color_nr = 80.0;
    app.develop.working_mut().luma_nr = 70.0;
    app.stage_working(DevelopAction::Auto);
    let mut harness = detail_harness(app, id);

    let color = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Color")
        .rect();
    let luma = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Luminance")
        .rect();

    harness.event(egui::Event::PointerMoved(color.center()));
    for _ in 0..4 {
        harness.step();
    }
    assert!(harness
        .query_by_label(
            "Reduces colored speckle; 25 matches the automatic default. Best judged at 100% zoom."
        )
        .is_some());

    harness.event(egui::Event::PointerMoved(luma.center()));
    for _ in 0..4 {
        harness.step();
    }
    assert!(harness
        .query_by_label(
            "Smooths brightness grain; 0 preserves original detail. Best judged at 100% zoom."
        )
        .is_some());

    primary_clicks(&mut harness, color.center(), 2);
    assert_eq!(harness.state().develop.working().color_nr, 25.0);
    primary_clicks(&mut harness, luma.center(), 2);
    assert_eq!(harness.state().develop.working().luma_nr, 0.0);
}

#[test]
fn settled_color_nr_drag_is_exactly_one_undo_step() {
    use egui_kittest::kittest::Queryable;
    let (app, id) = app_in_develop();
    let mut harness = detail_harness(app, id);
    let initial_rows = harness.state().develop.develop_history.len();
    let rail = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Color")
        .rect();
    let start = egui::pos2(rail.left() + rail.width() * 0.25, rail.center().y);
    let end = egui::pos2(rail.left() + rail.width() * 0.8, rail.center().y);
    harness.event(egui::Event::PointerMoved(start));
    harness.step();
    harness.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    });
    harness.step();
    assert_eq!(harness.state().develop.develop_history.len(), initial_rows);
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        harness.event(egui::Event::PointerMoved(start.lerp(end, t)));
        harness.step();
        assert_eq!(harness.state().develop.develop_history.len(), initial_rows);
    }
    harness.event(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    harness.step();

    assert_ne!(harness.state().develop.working().color_nr, 25.0);
    assert_eq!(harness.state().develop.history.undo.len(), 1);
    assert_eq!(
        harness.state().develop.develop_history.len(),
        initial_rows + 1
    );
    assert_eq!(
        harness.state().develop.develop_history[0].action_key,
        "color_noise_reduction"
    );
    harness.state_mut().undo();
    assert_eq!(harness.state().develop.working().color_nr, 25.0);
}

#[test]
fn settled_grade_hue_drag_is_exactly_one_undo_step() {
    use egui_kittest::kittest::Queryable;
    let (app, id) = app_in_develop();
    let mut harness = detail_harness(app, id);
    let initial_rows = harness.state().develop.develop_history.len();
    let rail = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Grade Hue")
        .rect();
    let start = egui::pos2(rail.left() + rail.width() * 0.1, rail.center().y);
    let end = egui::pos2(rail.left() + rail.width() * 0.65, rail.center().y);
    harness.event(egui::Event::PointerMoved(start));
    harness.step();
    harness.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    });
    harness.step();
    for i in 1..=8 {
        let t = i as f32 / 8.0;
        harness.event(egui::Event::PointerMoved(start.lerp(end, t)));
        harness.step();
        assert_eq!(harness.state().develop.develop_history.len(), initial_rows);
    }
    harness.event(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    harness.step();

    assert!(harness.state().develop.working().color_grade.shadows.hue > 0.0);
    assert_eq!(harness.state().develop.history.undo.len(), 1);
    assert_eq!(
        harness.state().develop.develop_history.len(),
        initial_rows + 1
    );
    assert_eq!(
        harness.state().develop.develop_history[0].action_key,
        "grade_shadows_hue"
    );
    harness.state_mut().undo();
    assert_eq!(
        harness.state().develop.working().color_grade.shadows.hue,
        0.0
    );
}

#[test]
fn develop_tool_transition_keeps_exactly_one_canvas_session() {
    let (mut app, _) = app_in_develop();
    for target in [
        DevelopToolMode::Edit,
        DevelopToolMode::Crop,
        DevelopToolMode::Mask,
        DevelopToolMode::Edit,
    ] {
        app.set_develop_tool_mode(target);
        // The payload now lives inside the variant, so "exactly one session"
        // is a type-level fact rather than something to assert. What is still
        // worth checking is that the transition lands on the mode asked for.
        assert_eq!(app.tool_mode(), target);
        assert_eq!(app.crop_edit().is_some(), target == DevelopToolMode::Crop);
        assert_eq!(app.mask_edit().is_some(), target == DevelopToolMode::Mask);
    }
}

#[test]
fn crop_to_mask_confirms_crop_and_mask_to_edit_clears_session() {
    let (mut app, _) = app_in_develop();
    app.set_develop_tool_mode(DevelopToolMode::Crop);
    app.crop_edit_mut().unwrap().crop.width = 0.5;
    app.set_develop_tool_mode(DevelopToolMode::Mask);
    assert_eq!(app.develop.working().crop.unwrap().width, 0.5);
    assert!(app.mask_edit().is_some());
    app.set_develop_tool_mode(DevelopToolMode::Edit);
    assert!(app.mask_edit().is_none());
}

#[test]
fn crop_mode_edits_are_undoable_live() {
    let (mut app, _id) = app_in_develop();
    app.enter_crop_mode();

    // A settled crop gesture writes through and lands one undo step.
    app.crop_edit_mut().unwrap().crop = Crop {
        x: 0.1,
        y: 0.1,
        width: 0.5,
        height: 0.5,
        angle: 0.0,
    };
    app.write_through_crop();
    app.commit_edit();
    assert_eq!(app.develop.working().crop.unwrap().width, 0.5);

    // A straighten gesture on top: a second step.
    let c = app.crop_edit().unwrap().crop;
    app.crop_edit_mut().unwrap().crop = crop::fit_angle(c, 5.0, 1.5);
    app.write_through_crop();
    app.commit_edit();
    assert_eq!(app.develop.working().crop.unwrap().angle, 5.0);

    // Undo inside crop mode peels the straighten off, and the overlay
    // rect follows the undone state.
    app.undo();
    assert_eq!(app.develop.working().crop.unwrap().angle, 0.0);
    assert_eq!(app.crop_edit().unwrap().crop.angle, 0.0);
    // …and again back to no crop at all (full-frame overlay).
    app.undo();
    assert_eq!(app.develop.working().crop, None);
    assert!(app.crop_edit().unwrap().crop.is_full_frame());

    // Redo replays and the overlay follows forward too.
    app.redo();
    assert_eq!(app.crop_edit().unwrap().crop.width, 0.5);

    // Esc reverts to the crop from entry (none), as a real edit.
    app.cancel_crop();
    assert_eq!(app.develop.working().crop, None);
}

#[test]
fn rotate_composes_and_normalizes_to_none_after_a_full_turn() {
    let (mut app, _id) = app_in_develop();

    app.apply_orientation_delta(Orientation::Rotate90);
    app.apply_orientation_delta(Orientation::Rotate90);
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate180)
    );

    app.apply_orientation_delta(Orientation::Rotate90);
    app.apply_orientation_delta(Orientation::Rotate90);
    assert_eq!(app.develop.working().orientation, None);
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

    app.undo();
    assert_eq!(app.develop.working().orientation, None);
    assert_eq!(app.develop.working().crop.unwrap().width, 0.5);

    app.redo();
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate90)
    );
    assert_eq!(app.develop.working().crop.unwrap().width, 1.0);
}

#[test]
fn rotate_remaps_the_crop_left_half_to_top_half() {
    let (mut app, _id) = app_in_develop();
    app.develop.working_mut().crop = Some(Crop {
        x: 0.0,
        y: 0.0,
        width: 0.5,
        height: 1.0,
        angle: 0.0,
    });
    app.stage_working(DevelopAction::Auto);

    app.apply_orientation_delta(Orientation::Rotate90);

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
}

#[test]
fn rotate_during_crop_mode_remaps_live_without_write_through_clobber() {
    let (mut app, _id) = app_in_develop();
    // A crop already exists when crop mode is entered, so `entered` (the
    // Esc target) captures a real pre-rotate rect rather than `None`.
    // Asymmetric (x != y, w != h) and binary-exact so the remap is exact
    // in f32, not just approximate.
    let pre_mode_crop = Crop {
        x: 0.125,
        y: 0.25,
        width: 0.25,
        height: 0.5,
        angle: 0.0,
    };
    app.develop.working_mut().crop = Some(pre_mode_crop);
    app.stage_working(DevelopAction::Auto);
    app.enter_crop_mode();
    assert_eq!(app.crop_edit().unwrap().entered, Some(pre_mode_crop));

    app.crop_edit_mut().unwrap().crop = Crop {
        x: 0.0,
        y: 0.0,
        width: 0.5,
        height: 1.0,
        angle: 0.0,
    };
    app.crop_edit_mut().unwrap().ratio = crop::AspectRatio::Ratio(4, 3);
    app.crop_edit_mut().unwrap().locked = true;
    app.write_through_crop();
    app.commit_edit();

    app.apply_orientation_delta(Orientation::Rotate90);

    let edit = app.crop_edit().unwrap();
    assert_eq!(
        edit.crop,
        Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 0.5,
            angle: 0.0,
        }
    );
    assert_eq!(edit.ratio, crop::AspectRatio::Ratio(3, 4));
    assert!(edit.active.is_none());

    // The end-of-frame write-through must be a no-op: working.crop and
    // edit.crop were remapped identically, so nothing clobbers.
    let before = app.develop.working().crop;
    app.write_through_crop();
    assert_eq!(app.develop.working().crop, before);
    assert_eq!(
        app.develop.working().crop,
        settings_crop(app.crop_edit().unwrap().crop)
    );

    // Cancel restores the remapped entry rect, not the stale pre-rotate one.
    app.cancel_crop();
    assert_eq!(
        app.develop.working().crop,
        Some(Crop {
            x: 0.25,
            y: 0.125,
            width: 0.5,
            height: 0.25,
            angle: 0.0,
        })
    );
}

#[test]
fn mirror_flips_the_straighten_angle_sign() {
    let (mut app, _id) = app_in_develop();
    app.develop.working_mut().crop = Some(Crop {
        x: 0.1,
        y: 0.1,
        width: 0.5,
        height: 0.5,
        angle: 5.0,
    });
    app.stage_working(DevelopAction::Auto);

    app.apply_orientation_delta(Orientation::MirrorHorizontal);

    assert_eq!(app.develop.working().crop.unwrap().angle, -5.0);
}

#[test]
fn before_after_state_models_hold_toggle_and_shells_separately() {
    let mut state = BeforeAfter::default();
    assert_eq!(state.display(), DisplayImage::After);
    assert!(!state.needs_before());

    state.holding_before = true;
    assert_eq!(state.display(), DisplayImage::Before);
    assert!(state.needs_before());

    state.holding_before = false;
    state.toggled_before = true;
    assert_eq!(state.display(), DisplayImage::Before);

    state.set_shell(ComparisonShell::Wipe);
    assert_eq!(state.display(), DisplayImage::After);
    assert!(state.needs_before());

    state.set_shell(ComparisonShell::Split);
    assert!(state.needs_before());
}

#[test]
fn process_upgrade_is_one_undoable_persisted_edit() {
    let (mut app, id) = app_in_develop();
    app.develop.working_mut().shadows = 71.0;
    app.commit_edit();
    let before = app.develop.working().clone();
    assert!(app.develop.working_mut().upgrade_process());
    app.commit_edit();
    let after = app.develop.working().clone();
    assert_eq!(after.process_version, rpe_core::ProcessVersion::V2);
    assert!(!app.develop.working_mut().upgrade_process());
    app.commit_edit();
    app.undo();
    assert_eq!(app.develop.working(), &before);
    assert_eq!(
        app.session.catalog.get(id).unwrap().unwrap().develop,
        before
    );
    app.redo();
    assert_eq!(app.develop.working(), &after);
    assert_eq!(app.session.catalog.get(id).unwrap().unwrap().develop, after);
}

#[test]
fn undo_redo_roundtrips_adjustments() {
    let (mut app, id) = app_in_develop();

    // Two settled edits (each a finished "drag").
    app.develop.working_mut().exposure = 1.0;
    app.commit_edit();
    app.develop.working_mut().contrast = 50.0;
    app.commit_edit();

    // Undo peels them back in order.
    app.undo();
    assert_eq!(app.develop.working().contrast, 0.0);
    assert_eq!(app.develop.working().exposure, 1.0);
    app.undo();
    assert_eq!(app.develop.working().exposure, 0.0);

    // Redo re-applies, and the result persists to the catalog.
    app.redo();
    app.redo();
    assert_eq!(app.develop.working().contrast, 50.0);
    assert_eq!(
        app.session
            .catalog
            .get(id)
            .unwrap()
            .unwrap()
            .develop
            .contrast,
        50.0
    );

    // A fresh edit after an undo discards the redo stack.
    app.undo();
    app.develop.working_mut().whites = 20.0;
    app.commit_edit();
    assert!(app.develop.history.redo.is_empty());
}

#[test]
fn drag_coalesces_into_one_undo_step() {
    let (mut app, _id) = app_in_develop();

    // Several mid-drag changes with no settle between them...
    app.develop.working_mut().exposure = 0.2;
    app.develop.working_mut().exposure = 0.5;
    app.develop.working_mut().exposure = 0.9;
    // ...then the drag is released.
    app.commit_edit();

    assert_eq!(
        app.develop.history.undo.len(),
        1,
        "one drag = one undo step"
    );
    app.undo();
    assert_eq!(app.develop.working().exposure, 0.0);
}

#[test]
fn explicit_develop_actions_each_append_one_truthful_event() {
    let (mut app, _) = app_in_develop();
    let baseline = app.develop.develop_history.len();

    app.develop.working_mut().crop = Some(Crop {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
        angle: 0.0,
    });
    app.stage_working(DevelopAction::Crop);
    app.commit_edit();
    app.apply_orientation_delta(Orientation::Rotate90);
    app.develop
        .working_mut()
        .masks
        .push(Mask::from_geometry(default_linear_geometry()));
    app.stage_working(DevelopAction::Mask);
    app.commit_edit();
    app.develop
        .replace_working(DevelopSettings::default(), &mut app.canvas);
    app.stage_working(DevelopAction::Reset);
    app.commit_edit();
    app.undo();
    app.redo();

    let keys: Vec<_> = app
        .develop
        .develop_history
        .iter()
        .take(6)
        .map(|entry| entry.action_key.as_str())
        .collect();
    assert_eq!(
        keys,
        ["redo", "undo", "reset", "mask", "rotate_right", "crop"]
    );
    assert_eq!(app.develop.develop_history.len(), baseline + 6);
    assert_eq!(app.develop.working(), &DevelopSettings::default());
    // This test never switches Develop versions, so Primary is still the
    // active version — asserting through `active_develop_version` (what
    // the real app now reads via `sync_working`/`persist_working`, #276)
    // rather than `primary_version` keeps this test honest about the
    // actual code path instead of a coincidentally-equal fallback.
    assert_eq!(
        app.session
            .catalog
            .active_develop_version(app.develop.working_id.unwrap())
            .unwrap()
            .develop,
        *app.develop.working()
    );
}

#[test]
fn history_survives_photo_switch_and_file_backed_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("history.sqlite");
    let first_id;
    {
        let catalog = Catalog::open(&db).unwrap();
        first_id = catalog.insert_asset(&fake_asset_n(0)).unwrap();
        let second_id = catalog.insert_asset(&fake_asset_n(1)).unwrap();
        let mut app = RpeApp::new(catalog);
        app.session.set_active(first_id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        app.develop.working_mut().exposure = 1.25;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        assert_eq!(app.develop.develop_history.len(), 2);

        app.session.set_active(second_id);
        app.sync_working();
        assert_eq!(app.develop.working().exposure, 0.0);
        app.session.set_active(first_id);
        app.sync_working();
        assert_eq!(app.develop.working().exposure, 1.25);
        assert_eq!(app.develop.develop_history.len(), 2);
    }

    let catalog = Catalog::open(&db).unwrap();
    let mut reopened = RpeApp::new(catalog);
    reopened.session.set_active(first_id);
    reopened.session.enter_module(Module::Develop);
    reopened.sync_working();
    assert_eq!(reopened.develop.working().exposure, 1.25);
    assert_eq!(reopened.develop.develop_history.len(), 2);
    assert_eq!(reopened.develop.develop_history[0].label, "Exposure +1.25");
    assert!(
        reopened.develop.history.undo.is_empty(),
        "redo is session-only"
    );
}

#[test]
fn restoring_older_history_appends_and_restores_the_complete_state() {
    let (mut app, _) = app_in_develop();
    let crop = Crop {
        x: 0.125,
        y: 0.25,
        width: 0.5,
        height: 0.5,
        angle: 4.0,
    };
    app.develop.working_mut().crop = Some(crop);
    app.develop.working_mut().orientation = Some(Orientation::Rotate90);
    app.develop
        .working_mut()
        .masks
        .push(Mask::from_geometry(default_radial_geometry()));
    app.stage_working(DevelopAction::Mask);
    app.commit_edit();
    let source_id = app.develop.develop_history[0].id;

    app.develop
        .replace_working(DevelopSettings::default(), &mut app.canvas);
    app.stage_working(DevelopAction::Reset);
    app.commit_edit();
    let later_id = app.develop.develop_history[0].id;
    let before = app.develop.develop_history.len();

    app.restore_history_entry(source_id);
    assert_eq!(app.develop.develop_history.len(), before + 1);
    assert_eq!(app.develop.develop_history[0].action_key, "restore_history");
    let version = app.develop.working_version.unwrap();
    let saved = app.session.catalog.develop_history(version).unwrap();
    assert_eq!(saved[0].source_history_id, Some(source_id));
    assert!(app
        .develop
        .develop_history
        .iter()
        .any(|entry| entry.id == later_id));
    assert_eq!(app.develop.working().crop, Some(crop));
    assert_eq!(
        app.develop.working().orientation,
        Some(Orientation::Rotate90)
    );
    assert_eq!(app.develop.working().masks.len(), 1);
    assert_eq!(&app.develop.history.settled, app.develop.working());
}

/// Painting saves the whole mask at every stroke, so a photo opens with only the
/// names of its steps (#529). Restoring one must still bring back its contents.
#[test]
fn a_much_painted_photo_reopens_and_restores_an_early_stroke() {
    let (mut app, id) = app_in_develop();
    let mut early = None;
    for stroke in 1..=40 {
        let mut mask = Mask::from_geometry(default_radial_geometry());
        mask.adjustments.exposure = stroke as f32 / 40.0;
        app.develop.working_mut().masks = vec![mask];
        app.stage_working(DevelopAction::Mask);
        app.commit_edit();
        if stroke == 3 {
            early = Some((
                app.develop.develop_history[0].id,
                app.develop.working().clone(),
            ));
        }
    }
    let shown = app.develop.develop_history.clone();
    app.develop.working_id = None;
    app.sync_working();
    assert_eq!(app.develop.working_id, Some(id));
    assert_eq!(app.develop.develop_history, shown);

    let (step, expected) = early.unwrap();
    app.restore_history_entry(step);
    assert_eq!(app.develop.working().masks.len(), 1);
    assert_eq!(
        app.develop.working().masks[0].adjustments,
        expected.masks[0].adjustments
    );
    assert_eq!(app.develop.develop_history.len(), shown.len() + 1);
}

#[test]
fn catalog_error_is_visible_and_does_not_advance_settled_or_cache() {
    let (mut app, id) = app_in_develop();
    let settled = app.develop.history.settled.clone();
    let history_len = app.develop.develop_history.len();
    app.develop.working_mut().exposure = 2.0;
    app.stage_working(DevelopAction::Auto);
    assert_eq!(app.asset(id).unwrap().develop.exposure, 2.0);

    app.session.catalog.remove_asset(id).unwrap();
    app.commit_edit();

    assert_eq!(
        app.develop.working().exposure,
        2.0,
        "working remains retryable"
    );
    assert_eq!(app.develop.history.settled, settled);
    assert!(app.develop.history.undo.is_empty());
    assert_eq!(app.develop.develop_history.len(), history_len);
    assert_eq!(app.asset(id).unwrap().develop, settled);
    assert!(app.status.contains("Couldn't save Develop edit"));
    assert!(app.status.contains("retry"));
}
