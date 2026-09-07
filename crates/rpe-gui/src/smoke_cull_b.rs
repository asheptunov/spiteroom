use super::smoke_helpers::*;
use super::*;
use crate::library_filter::RatingOp;
use rpe_catalog::Module;

#[test]
fn rename_tag_wrapper_refreshes_memory() {
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("wip");
    app.session.select_single(ids[0]);

    app.rename_tag_globally("wip", "final").unwrap();

    assert_eq!(
        app.asset(ids[0]).unwrap().cull.tags,
        vec!["final".to_string()],
        "in-memory tags must reflect the rename without a reload"
    );
    assert_eq!(
        app.asset(ids[1]).unwrap().cull.tags,
        vec!["final".to_string()]
    );
    assert_eq!(app.distinct_tags(), vec!["final".to_string()]);

    // Group/filter-by-tag also see the new name immediately.
    app.set_cull_filter(CullFilter {
        tag: Some("final".to_string()),
        ..Default::default()
    });
    let mut visible = app.visible_asset_ids();
    visible.sort();
    let mut expected = vec![ids[0], ids[1]];
    expected.sort();
    assert_eq!(visible, expected);
}

#[test]
fn rename_tag_wrapper_into_existing_merges_in_memory() {
    let (mut app, ids) = app_with_photos(2);
    app.session.select_single(ids[0]);
    app.add_tag_to_targets("old");
    app.session.select_single(ids[1]);
    app.add_tag_to_targets("target");

    app.rename_tag_globally("old", "target").unwrap();

    assert_eq!(
        app.asset(ids[0]).unwrap().cull.tags,
        vec!["target".to_string()]
    );
    assert_eq!(app.distinct_tags(), vec!["target".to_string()]);
}

#[test]
fn delete_tag_wrapper_refreshes_memory() {
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("temp");
    app.session.select_single(ids[0]);
    app.add_tag_to_targets("keep");

    app.delete_tag_globally("temp").unwrap();

    assert!(app
        .asset(ids[0])
        .unwrap()
        .cull
        .tags
        .contains(&"keep".to_string()));
    assert!(!app
        .asset(ids[0])
        .unwrap()
        .cull
        .tags
        .contains(&"temp".to_string()));
    assert!(app.asset(ids[1]).unwrap().cull.tags.is_empty());
    assert!(!app.distinct_tags().contains(&"temp".to_string()));
}

#[test]
fn manage_tags_overlay_lists_tags_with_counts() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("beach");
    app.session.select_single(ids[0]);
    app.add_tag_to_targets("sunset");
    app.open_manage_tags_overlay();

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.manage_tags_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(500.0, 400.0));
    harness.run();

    assert!(harness.query_by_label("beach (2 photos)").is_some());
    assert!(harness.query_by_label("sunset (1 photo)").is_some());
}

#[test]
fn manage_tags_overlay_rename_merges_and_refreshes_list() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.select_single(ids[0]);
    app.add_tag_to_targets("old");
    app.session.select_single(ids[1]);
    app.add_tag_to_targets("target");
    app.open_manage_tags_overlay();

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.manage_tags_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(500.0, 400.0));
    harness.run();

    // Rows are sorted by name ("old" < "target"), so the first Rename
    // button belongs to "old".
    let rename_buttons: Vec<_> = harness.get_all_by_label("Rename").collect();
    assert_eq!(rename_buttons.len(), 2);
    rename_buttons[0].click();
    harness.run();

    // The field starts pre-filled with "old" (the row's current name);
    // drive the edit through the actual widget rather than injecting
    // state, so this exercises the real Save-click commit path.
    harness
        .state_mut()
        .overlays
        .manage_tags
        .as_mut()
        .unwrap()
        .renaming
        .as_mut()
        .unwrap()
        .1
        .clear();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("target");
    harness.run();
    harness.get_by_label("Save").click();
    harness.run();

    assert_eq!(
        harness.state().asset(ids[0]).unwrap().cull.tags,
        vec!["target".to_string()],
        "rename-into-existing must merge, not error"
    );
    assert!(harness.query_by_label("old (1 photo)").is_none());
    assert!(harness.query_by_label("target (2 photos)").is_some());
}

#[test]
fn manage_tags_overlay_delete_requires_confirmation() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("temp");
    app.open_manage_tags_overlay();

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.manage_tags_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(500.0, 400.0));
    harness.run();

    harness.get_by_label("Delete").click();
    harness.run();

    // Clicking Delete only opens the confirmation - the tag must still
    // be present until the confirm dialog's own Delete is clicked.
    assert!(
        harness
            .state()
            .asset(ids[0])
            .unwrap()
            .cull
            .tags
            .contains(&"temp".to_string()),
        "tag must survive the first click; only the confirm commits the delete"
    );
    assert!(harness
        .query_by_label("Delete the tag \"temp\" from every photo that has it?")
        .is_some());

    let delete_buttons: Vec<_> = harness.get_all_by_label("Delete").collect();
    assert_eq!(
        delete_buttons.len(),
        2,
        "row Delete + confirm dialog Delete"
    );
    delete_buttons[1].click();
    harness.run();

    assert!(harness.state().asset(ids[0]).unwrap().cull.tags.is_empty());
    assert!(harness.query_by_label("temp (1 photo)").is_none());
}

#[test]
fn manage_tags_overlay_escape_cancels_rename_without_closing_window() {
    // Esc while a row is mid-rename must cancel just that edit, not the
    // whole window - otherwise it's a surprising way to lose the dialog
    // when the user only meant to back out of the inline edit (the row's
    // own Cancel button implies that's the expected Esc scope).
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(1);
    app.add_tag_to_targets("wip");
    app.open_manage_tags_overlay();

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.manage_tags_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(500.0, 400.0));
    harness.run();

    harness.get_by_label("Rename").click();
    harness.run();
    assert!(harness
        .state()
        .overlays
        .manage_tags
        .as_ref()
        .unwrap()
        .renaming
        .is_some());

    harness.key_press(egui::Key::Escape);
    harness.run();

    assert!(
        harness.state().overlays.manage_tags.is_some(),
        "Esc must not close the whole window while a rename is in progress"
    );
    assert!(
        harness
            .state()
            .overlays
            .manage_tags
            .as_ref()
            .unwrap()
            .renaming
            .is_none(),
        "Esc must cancel the in-progress rename"
    );

    // A second Esc, with no rename in progress, does close the window.
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().overlays.manage_tags.is_none());
}

#[test]
fn focus_tag_field_key_press_focuses_the_add_field() {
    // End-to-end: pressing the default T binding must flow through
    // handle_keys (App-context dispatch) into tag_editor's
    // focus-request consumption, actually moving keyboard focus.
    use egui_kittest::kittest::Queryable;
    let (app, ids) = app_with_photos(1);

    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.handle_keys(&ctx);
            app.tag_editor(ui, ids[0]);
        },
        app,
    );
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    assert!(
        !harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .is_focused(),
        "the field must start unfocused"
    );

    harness.key_press(egui::Key::T);
    harness.run();

    assert!(
        harness
            .get_by_role(egui::accesskit::Role::TextInput)
            .is_focused(),
        "the default T binding must focus the tag add field"
    );
    assert!(
        !harness.state().tag_input.focus_requested(),
        "the one-shot flag must be consumed after focusing"
    );
}

#[test]
fn focus_tag_field_key_press_is_a_noop_when_no_tag_editor_will_render() {
    // If the focus request were armed unconditionally whenever T fires,
    // it would sit stale until some later frame's tag_editor finally
    // consumes it - stealing focus with no corresponding keypress, on
    // whatever photo happens to be active by then. Guard: Library with no
    // active photo (library_metadata_panel never calls tag_editor) must
    // not set the flag at all.
    let (mut app, _ids) = app_with_photos(1);
    app.session.enter_module(Module::Library);
    app.session.select(std::iter::empty());
    assert_eq!(app.session.active_id(), None);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.handle_keys(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness.key_press(egui::Key::T);
    harness.run();

    assert!(
        !harness.state().tag_input.focus_requested(),
        "no tag editor will render this frame, so the flag must not be set"
    );
}

#[test]
fn focus_tag_field_key_press_is_a_noop_in_develop_fullscreen() {
    // Same hazard as the Library case, but for Develop: the develop_panel
    // hosting tag_editor is skipped entirely while fullscreen, so T must
    // not arm a focus request that would otherwise fire later - possibly
    // on a different photo - after the user exits fullscreen or navigates.
    let (mut app, _ids) = app_with_photos(1);
    app.preview_state.filmstrip_mut().set_fullscreen(true);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.handle_keys(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness.key_press(egui::Key::T);
    harness.run();

    assert!(
        !harness.state().tag_input.focus_requested(),
        "the develop panel (and its tag_editor) is hidden in fullscreen, \
         so the flag must not be set"
    );
}

#[test]
fn cull_filter_label_and_tag_and_with_rating() {
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 4);
    app.set_label(ids[0], ColorLabel::Red);
    app.session.catalog.add_tag(ids[0], "portrait").unwrap();

    app.set_rating(ids[1], 4);
    app.set_label(ids[1], ColorLabel::Red);
    // ids[1] has no "portrait" tag, so it must drop out below.

    app.set_rating(ids[2], 4);
    app.session.catalog.add_tag(ids[2], "portrait").unwrap();
    // ids[2] has no Red label, so it must drop out below.
    app.reload_assets();

    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(4)),
        label: Some(ColorLabel::Red),
        tag: Some("portrait".to_string()),
        ..Default::default()
    });
    assert_eq!(
        app.visible_asset_ids(),
        vec![ids[0]],
        "only the photo matching rating AND label AND tag is visible"
    );
}

#[test]
fn cull_filter_is_active_includes_label_and_tag() {
    assert!(CullFilter {
        label: Some(ColorLabel::Red),
        ..Default::default()
    }
    .is_active());
    assert!(CullFilter {
        tag: Some("portrait".to_string()),
        ..Default::default()
    }
    .is_active());
    assert!(!CullFilter::default().is_active());
}

#[test]
fn clear_resets_label_and_tag() {
    let (mut app, ids) = app_with_photos(1);
    app.set_label(ids[0], ColorLabel::Red);
    app.session.catalog.add_tag(ids[0], "portrait").unwrap();
    app.reload_assets();

    app.set_cull_filter(CullFilter {
        label: Some(ColorLabel::Red),
        tag: Some("portrait".to_string()),
        ..Default::default()
    });
    assert!(app.browse.cull_filter().is_active());

    app.set_cull_filter(CullFilter::default());
    assert_eq!(*app.browse.cull_filter(), CullFilter::default());
}

#[test]
fn cull_filter_repoints_selection_and_clears_it_when_nothing_matches() {
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[2], 5);
    app.session.set_active(ids[0]);

    // The active photo drops out of the filter: selection re-anchors to
    // the first visible one, same as a sidebar folder/import switch.
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(5)),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.session.active_id(), Some(ids[2]));

    // Nothing matches: the selection clears rather than pointing at a
    // hidden photo.
    app.set_cull_filter(CullFilter {
        rating: None,
        flag: Some(Flag::Pick),
        ..Default::default()
    });
    assert!(app.visible_asset_ids().is_empty());
    assert!(app.session.selection().is_empty());
}

#[test]
fn filter_bar_stars_flags_and_clear_drive_the_cull_filter() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[1], 3);
    app.set_flag(ids[2], Flag::Pick);
    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.filter_bar(ui), app);
    harness.set_size(egui::vec2(1100.0, 60.0));
    harness.run();

    // Click the third star: "3 stars or more" (the default ≥ comparator).
    harness.get_all_by_label("★").nth(2).unwrap().click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().rating,
        Some(RatingFilter::AtLeast(3))
    );
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);

    // The comparator toggle re-reads the active stars: ≥3 → =3 → ≤3.
    harness.get_by_label("≥").click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().rating,
        Some(RatingFilter::Exactly(3))
    );
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);
    harness.get_by_label("=").click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().rating,
        Some(RatingFilter::AtMost(3))
    );
    assert_eq!(harness.state().visible_asset_ids().len(), 3);

    // Clicking the active star again toggles the rating filter off; the
    // comparator choice itself sticks around for the next click.
    harness.get_all_by_label("★").nth(2).unwrap().click();
    harness.run();
    assert_eq!(*harness.state().browse.cull_filter(), CullFilter::default());
    assert_eq!(harness.state().browse.rating_op(), RatingOp::AtMost);

    // "Picked" narrows to the flagged photo; "Clear" resets the bar.
    harness.get_by_label("Picked").click();
    harness.run();
    assert_eq!(harness.state().browse.cull_filter().flag, Some(Flag::Pick));
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[2]]);
    harness.get_by_label("Clear").click();
    harness.run();
    assert!(!harness.state().browse.cull_filter().is_active());
    assert_eq!(harness.state().visible_asset_ids().len(), 3);
}

#[test]
fn filter_bar_label_chip_and_tag_combo_drive_the_cull_filter() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(3);
    app.set_label(ids[0], ColorLabel::Red);
    app.session.catalog.add_tag(ids[1], "portrait").unwrap();
    app.reload_assets();

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.filter_bar(ui), app);
    harness.set_size(egui::vec2(900.0, 60.0));
    harness.run();

    // Clicking the "Red" label chip narrows to the labeled photo.
    harness.get_by_label("Red").click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().label,
        Some(ColorLabel::Red)
    );
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[0]]);

    // Clicking the active chip again clears it (toggle semantics).
    harness.get_by_label("Red").click();
    harness.run();
    assert_eq!(harness.state().browse.cull_filter().label, None);
    assert_eq!(harness.state().visible_asset_ids().len(), 3);

    // The tag combo offers only tags that exist in the catalog; picking
    // one narrows to the tagged photo.
    harness.get_by_role(egui::accesskit::Role::ComboBox).click();
    harness.run();
    harness.get_by_label("portrait").click();
    harness.run();
    assert_eq!(
        harness.state().browse.cull_filter().tag.as_deref(),
        Some("portrait")
    );
    assert_eq!(harness.state().visible_asset_ids(), vec![ids[1]]);
}

#[test]
fn culling_zoomed_keeps_the_anchor_across_a_photo_switch() {
    // #406: zoom into a detail (an eye, checking focus) and step through the
    // take — the viewport must stay on that detail, which is the whole point
    // of culling zoomed. Before the fix the anchor reset to the frame center
    // on every advance while the zoom level survived.
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    app.sync_working();

    let viewport = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
    let full = egui::vec2(4000.0, 3000.0);
    let ppp = 1.0;

    // Fit (caches the geometry), then zoom in and pan off the center.
    app.preview_state.zoom_mut().image_rect(viewport, full, ppp);
    app.preview_state.zoom_mut().zoom_by(2.0, None);
    app.preview_state.zoom_mut().image_rect(viewport, full, ppp);
    app.preview_state.zoom_mut().pan(egui::vec2(-600.0, -450.0));
    app.preview_state.zoom_mut().image_rect(viewport, full, ppp);
    let anchor = app.preview_state.zoom().center();
    assert!(
        anchor != egui::Vec2::splat(0.5),
        "test needs a non-center anchor"
    );
    let percent = app.preview_state.zoom().percent().unwrap();

    // Advance to the next photo through the real photo-switch path.
    app.session.set_active(ids[1]);
    app.sync_working();
    app.preview_state.zoom_mut().image_rect(viewport, full, ppp);

    assert!(!app.preview_state.zoom().is_fit(), "still zoomed");
    assert!(
        (app.preview_state.zoom().percent().unwrap() - percent).abs() < 1e-3,
        "zoom level carries over"
    );
    assert_eq!(
        app.preview_state.zoom().center(),
        anchor,
        "same-size photo keeps the anchor exactly"
    );
}
