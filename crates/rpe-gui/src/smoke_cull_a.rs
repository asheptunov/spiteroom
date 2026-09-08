use super::smoke_helpers::*;
use super::*;
use crate::library_filter::RatingOp;
use rpe_catalog::{Catalog, FolderFilter, GroupBy, Module};

#[test]
fn cull_filter_narrows_by_stars_flag_and_composes_with_the_sidebar() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut bird = fake_asset_n(0);
    bird.path = "/library/birds/0.arw".into();
    let bird = cat.insert_asset(&bird).unwrap();
    let mut mammal = fake_asset_n(1);
    mammal.path = "/library/mammals/1.arw".into();
    let mammal = cat.insert_asset(&mammal).unwrap();
    let mut bird2 = fake_asset_n(2);
    bird2.path = "/library/birds/2.arw".into();
    let bird2 = cat.insert_asset(&bird2).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_rating(bird, 2);
    app.set_rating(mammal, 4);
    app.set_flag(bird2, Flag::Reject);

    // A star click defaults to "at least N" (Lightroom's ≥).
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(2)),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird, mammal]);

    // The = comparator keeps only that exact star count, ≤ the ceiling.
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Exactly(2)),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird]);
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtMost(2)),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird, bird2]);

    // Unrated is exactly zero stars, not "≥ 0" (which would match all).
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Unrated),
        flag: None,
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird2]);

    // The flag filter matches the exact state, Unflagged included.
    app.set_cull_filter(CullFilter {
        rating: None,
        flag: Some(Flag::Reject),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird2]);
    app.set_cull_filter(CullFilter {
        rating: None,
        flag: Some(Flag::Unflagged),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![bird, mammal]);

    // Stars AND flag AND the sidebar folder selection all compose.
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(1)),
        flag: Some(Flag::Unflagged),
        ..Default::default()
    });
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/birds",
    ))));
    assert_eq!(app.visible_asset_ids(), vec![bird]);
}

#[test]
fn rating_op_cycles_like_lightroom_and_maps_to_the_filter() {
    // Default and cycle order mirror Lightroom's comparator: ≥ → = → ≤.
    assert_eq!(RatingOp::default(), RatingOp::AtLeast);
    assert_eq!(RatingOp::AtLeast.cycle(), RatingOp::Exactly);
    assert_eq!(RatingOp::Exactly.cycle(), RatingOp::AtMost);
    assert_eq!(RatingOp::AtMost.cycle(), RatingOp::AtLeast);

    assert_eq!(RatingOp::AtLeast.apply(3), RatingFilter::AtLeast(3));
    assert_eq!(RatingOp::Exactly.apply(3), RatingFilter::Exactly(3));
    assert_eq!(RatingOp::AtMost.apply(3), RatingFilter::AtMost(3));

    assert_eq!(RatingOp::AtLeast.symbol(), "≥");
    assert_eq!(RatingOp::Exactly.symbol(), "=");
    assert_eq!(RatingOp::AtMost.symbol(), "≤");
}

#[test]
fn label_selection_sets_switches_and_toggles_off() {
    let (mut app, ids) = app_with_photos(3);
    let active = app.session.active_id().unwrap();
    assert_eq!(active, ids[0]);

    // A label the photo doesn't have: applied.
    assert_eq!(app.label_selection(ColorLabel::Red), ColorLabel::Red);
    assert_eq!(app.asset(ids[0]).unwrap().cull.label, ColorLabel::Red);

    // A *different* label: switches outright, never clears (#411).
    assert_eq!(app.label_selection(ColorLabel::Green), ColorLabel::Green);
    assert_eq!(app.asset(ids[0]).unwrap().cull.label, ColorLabel::Green);

    // The label it already carries: cleared.
    assert_eq!(app.label_selection(ColorLabel::Green), ColorLabel::None);
    assert_eq!(app.asset(ids[0]).unwrap().cull.label, ColorLabel::None);
}

#[test]
fn labels_and_star_ratings_are_independent() {
    // The two keystroke families write different fields; neither disturbs the
    // other, so a labelled photo keeps its stars and vice versa (#411).
    let (mut app, ids) = app_with_photos(2);

    app.rate_selection(3);
    app.label_selection(ColorLabel::Blue);
    assert_eq!(app.asset(ids[0]).unwrap().cull.rating, 3);
    assert_eq!(app.asset(ids[0]).unwrap().cull.label, ColorLabel::Blue);

    // Clearing the label leaves the rating alone.
    app.label_selection(ColorLabel::Blue);
    assert_eq!(app.asset(ids[0]).unwrap().cull.label, ColorLabel::None);
    assert_eq!(app.asset(ids[0]).unwrap().cull.rating, 3, "stars survive");

    // Clearing the rating leaves the label alone.
    app.label_selection(ColorLabel::Red);
    app.rate_selection(3);
    assert_eq!(app.asset(ids[0]).unwrap().cull.rating, 0);
    assert_eq!(
        app.asset(ids[0]).unwrap().cull.label,
        ColorLabel::Red,
        "label survives"
    );
}

#[test]
fn label_selection_batches_over_the_selection() {
    let (mut app, ids) = app_with_photos(3);
    let order = app.visible_asset_ids();
    app.session.select_all(&order);

    app.label_selection(ColorLabel::Yellow);
    for &id in &ids {
        assert_eq!(app.asset(id).unwrap().cull.label, ColorLabel::Yellow);
    }

    // Direction is decided by the active photo, like `rate_selection`.
    app.label_selection(ColorLabel::Yellow);
    for &id in &ids {
        assert_eq!(app.asset(id).unwrap().cull.label, ColorLabel::None);
    }
}

#[test]
fn the_cull_toast_paints_under_the_image_and_then_disappears() {
    use egui_kittest::kittest::Queryable as _;
    use std::time::Instant;

    let (mut app, _ids) = app_with_photos(2);
    app.session.enter_module(Module::Develop);
    app.sync_working();

    // Raised the way the keymap dispatch raises it, at a time we control.
    let shown_at = Instant::now();
    app.cull_toast
        .show(crate::cull_toast::label_message(ColorLabel::Red), shown_at);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.develop_view(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();
    let toast = harness.get_by_label("Red").rect();

    // It belongs over the image, not over the filmstrip along the bottom edge
    // or the controls sidebar — an Area anchored to the context rather than to
    // the central panel would land on both.
    let filmstrip_top = harness.state().preview_state.filmstrip().height();
    let window = egui::vec2(1100.0, 720.0);
    assert!(
        toast.max.y < window.y - filmstrip_top,
        "toast at {toast:?} overlaps the {filmstrip_top}px filmstrip"
    );
    assert!(
        toast.min.x > 0.0 && toast.max.x < window.x,
        "toast at {toast:?} must sit within the window"
    );

    // The name must fit on one line. Constraining the Area to the image rect
    // under a CENTER_BOTTOM pivot clamped the layout width to a few pixels and
    // wrapped "Purple" to one or two characters per line — legible only as a
    // vertical column of letters.
    let wide = crate::cull_toast::label_message(ColorLabel::Purple);
    harness.state_mut().cull_toast.show(wide, Instant::now());
    harness.run();
    let purple = harness.get_by_label("Purple").rect();
    assert!(
        purple.width() > purple.height(),
        "'Purple' wrapped into a column: {purple:?}"
    );

    // Backdate the deadline past the dwell rather than sleeping through it.
    // `checked_sub` because `Instant` subtraction panics on underflow, and on
    // Windows the clock is measured from boot.
    let expired = shown_at
        .checked_sub(crate::cull_toast::TOAST_DWELL)
        .expect("clock is at least one dwell past its origin");
    harness
        .state_mut()
        .cull_toast
        .show(crate::cull_toast::label_message(ColorLabel::Red), expired);
    harness.run();
    assert!(
        harness.query_by_label("Red").is_none(),
        "the toast clears itself once the dwell has elapsed"
    );
}

#[test]
fn cull_filter_label_matches_exact() {
    let (mut app, ids) = app_with_photos(3);
    app.set_label(ids[0], ColorLabel::Red);
    app.set_label(ids[1], ColorLabel::Blue);
    // ids[2] stays ColorLabel::None (unlabeled).

    app.set_cull_filter(CullFilter {
        label: Some(ColorLabel::Red),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[0]]);

    app.set_cull_filter(CullFilter {
        label: Some(ColorLabel::Blue),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[1]]);
}

#[test]
fn cull_filter_unlabeled_only() {
    // ColorLabel::None is a real, selectable filter value: "show only
    // unlabeled photos" (mirrors the existing "Unrated" rating chip).
    let (mut app, ids) = app_with_photos(3);
    app.set_label(ids[0], ColorLabel::Red);
    app.set_label(ids[1], ColorLabel::Blue);

    app.set_cull_filter(CullFilter {
        label: Some(ColorLabel::None),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[2]]);
}

#[test]
fn cull_filter_tag_matches_case_insensitively() {
    let (mut app, ids) = app_with_photos(2);
    app.session.catalog.add_tag(ids[0], "Portrait").unwrap();
    app.reload_assets();

    app.set_cull_filter(CullFilter {
        tag: Some("portrait".to_string()),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[0]]);
}

#[test]
fn canonical_tag_trims_and_reuses_existing_case_variant() {
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("Portrait");

    // A differently-cased, differently-spaced retype resolves to the
    // spelling already stored, not the newly typed casing.
    assert_eq!(
        app.canonical_tag("  portrait  "),
        Some("Portrait".to_string())
    );
    assert_eq!(app.canonical_tag("PORTRAIT"), Some("Portrait".to_string()));
    // A genuinely new tag keeps its typed spelling (first-seen case).
    assert_eq!(app.canonical_tag("Beach"), Some("Beach".to_string()));
    assert_eq!(app.canonical_tag("   "), None);
    assert_eq!(app.canonical_tag(""), None);
    let _ = ids;
}

#[test]
fn add_tag_persists_and_updates_memory() {
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("portrait");

    assert_eq!(
        app.session.catalog.tags_for(ids[0]).unwrap(),
        vec!["portrait".to_string()]
    );
    assert_eq!(app.asset(ids[0]).unwrap().cull.tags, vec!["portrait"]);
}

#[test]
fn remove_tag_persists_and_updates_memory() {
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("portrait");
    app.remove_tag_from_targets("portrait");

    assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
    assert!(app.asset(ids[0]).unwrap().cull.tags.is_empty());
}

#[test]
fn add_tag_reuses_existing_case_variant() {
    // The anti-dupe hazard: adding "portrait" after "Portrait" already
    // exists must not create a second `tags` row — the stored/in-memory
    // tag must stay "Portrait" with exactly one entry.
    let (mut app, ids) = app_with_photos(2);
    app.add_tag_to_targets("Portrait");
    app.session.set_active(ids[1]);
    app.add_tag_to_targets("PORTRAIT");

    assert_eq!(
        app.session.catalog.tags_for(ids[1]).unwrap(),
        vec!["Portrait".to_string()],
        "the existing spelling is reused, not the newly typed casing"
    );
    assert_eq!(app.asset(ids[1]).unwrap().cull.tags, vec!["Portrait"]);
    assert_eq!(
        app.distinct_tags(),
        vec!["Portrait".to_string()],
        "exactly one distinct tag across the catalog"
    );
}

#[test]
fn add_empty_tag_is_noop() {
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("   ");

    assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
    assert!(app.asset(ids[0]).unwrap().cull.tags.is_empty());
}

#[test]
fn add_tag_applies_to_whole_selection() {
    let (mut app, ids) = app_with_photos(3);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("beach");

    assert_eq!(
        app.session.catalog.tags_for(ids[0]).unwrap(),
        vec!["beach".to_string()]
    );
    assert_eq!(
        app.session.catalog.tags_for(ids[1]).unwrap(),
        vec!["beach".to_string()]
    );
    assert!(
        app.session.catalog.tags_for(ids[2]).unwrap().is_empty(),
        "photo outside the selection is untouched"
    );

    // With only the active photo selected, the tag applies to it alone.
    app.session.select_single(ids[2]);
    app.add_tag_to_targets("solo");
    assert_eq!(
        app.session.catalog.tags_for(ids[2]).unwrap(),
        vec!["solo".to_string()]
    );
    assert!(app.session.catalog.tags_for(ids[0]).unwrap().len() == 1);
}

#[test]
fn remove_tag_applies_to_whole_selection() {
    let (mut app, ids) = app_with_photos(2);
    app.session.select([ids[0], ids[1]]);
    app.add_tag_to_targets("beach");
    app.remove_tag_from_targets("beach");

    assert!(app.session.catalog.tags_for(ids[0]).unwrap().is_empty());
    assert!(app.session.catalog.tags_for(ids[1]).unwrap().is_empty());
}

#[test]
fn assigned_tag_appears_in_group_and_filter_without_reload() {
    let (mut app, ids) = app_with_photos(2);
    app.add_tag_to_targets("portrait");

    // Group-by-tag sees the new tag immediately (no `reload_assets` call).
    app.set_group_by(Some(GroupBy::Tag));
    let sections = visible_sections(&app);
    assert!(
        sections
            .iter()
            .any(|(k, ids_in)| k == "portrait" && ids_in.contains(&ids[0])),
        "tag section should include the just-tagged photo"
    );
    app.set_group_by(None);

    // Filter-by-tag also sees it immediately.
    app.set_cull_filter(CullFilter {
        tag: Some("portrait".to_string()),
        ..Default::default()
    });
    assert_eq!(app.visible_asset_ids(), vec![ids[0]]);
}

#[test]
fn tag_editor_renders_chips_and_removes_via_x_click() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("portrait");

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.tag_editor(ui, ids[0]), app);
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    assert!(harness.query_by_label("portrait").is_some());

    harness.get_by_label("x").click();
    harness.run();

    assert!(harness.state().asset(ids[0]).unwrap().cull.tags.is_empty());
    assert!(harness.query_by_label("portrait").is_none());
}

#[test]
fn tag_editor_add_field_and_button_add_a_tag() {
    use egui_kittest::kittest::Queryable;
    let (app, ids) = app_with_photos(1);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.tag_editor(ui, ids[0]), app);
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("sunset");
    harness.run();
    harness.get_by_label("Add").click();
    harness.run();

    assert_eq!(
        harness.state().asset(ids[0]).unwrap().cull.tags,
        vec!["sunset".to_string()]
    );
    assert_eq!(
        harness.state().tag_input.peek(),
        "",
        "the add field clears after adding"
    );
}

#[test]
fn tag_editor_suggests_and_adds_from_distinct_tags() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.add_tag_to_targets("portrait");
    app.session.set_active(ids[1]);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.tag_editor(ui, ids[1]), app);
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("port");
    harness.run();

    // The suggestion for the catalog-wide "portrait" tag appears and can
    // be clicked directly, adding it without typing the rest.
    harness.get_by_label("portrait").click();
    harness.run();

    assert_eq!(
        harness.state().asset(ids[1]).unwrap().cull.tags,
        vec!["portrait".to_string()]
    );
}

#[test]
fn tag_editor_arrow_down_highlights_a_suggestion_and_enter_picks_it() {
    // `TextEdit` claims Up/Down itself for cursor movement, so reaching
    // the suggestion list by arrow key needs the editor's own highlight
    // index (Tab/Shift+Tab separately reach it via egui's normal focus
    // order, covered by `tag_editor_suggests_and_adds_from_distinct_tags`
    // clicking a suggestion directly).
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.add_tag_to_targets("beach");
    app.session.set_active(ids[1]);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.tag_editor(ui, ids[1]), app);
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("bea");
    harness.run();

    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(harness.state().tag_input.suggestion_index(), Some(0));

    harness.key_press(egui::Key::Enter);
    harness.run();

    assert_eq!(
        harness.state().asset(ids[1]).unwrap().cull.tags,
        vec!["beach".to_string()],
        "Enter should add the arrow-highlighted suggestion, not the raw typed text"
    );
    assert_eq!(harness.state().tag_input.peek(), "");
    assert_eq!(harness.state().tag_input.suggestion_index(), None);
}

#[test]
fn tag_editor_clears_unsubmitted_text_when_the_photo_changes() {
    // Typing a tag for photo A, then switching to photo B without
    // submitting, must not carry the typed text over to B - otherwise a
    // later Enter/Add would tag the wrong photo.
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let id = app.session.active_id().unwrap();
            app.tag_editor(ui, id);
        },
        app,
    );
    harness.set_size(egui::vec2(400.0, 300.0));
    harness.run();

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("sunset");
    harness.run();
    assert_eq!(harness.state().tag_input.peek(), "sunset");

    harness.state_mut().session.set_active(ids[1]);
    harness.run();

    assert_eq!(
        harness.state().tag_input.peek(),
        "",
        "switching photos must clear unsubmitted tag text"
    );
    assert!(
        harness.state().asset(ids[1]).unwrap().cull.tags.is_empty(),
        "the abandoned text must not have been applied to the new photo"
    );
}

#[test]
fn library_metadata_panel_hosts_the_tag_editor() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(1);
    app.add_tag_to_targets("portrait");
    app.session.enter_module(Module::Library);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
        app,
    );
    harness.set_size(egui::vec2(320.0, 400.0));
    harness.run();

    assert!(harness.query_by_label("Tags").is_some());
    assert!(harness.query_by_label("portrait").is_some());
    let _ = ids;
}

#[test]
fn library_metadata_panel_shows_placeholder_with_no_active_photo() {
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(1);
    app.session.select(std::iter::empty());
    assert_eq!(app.session.active_id(), None);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
        app,
    );
    harness.set_size(egui::vec2(320.0, 400.0));
    harness.run();

    assert!(harness.query_by_label("Tags").is_none());
    assert!(harness
        .query_by_label("Select a photo to view and edit its tags.")
        .is_some());
}

#[test]
fn library_metadata_panel_shows_placeholder_for_a_stale_active_id() {
    // active_id() can point at an id no longer present in `self.assets`
    // (e.g. a removed/culled photo whose selection wasn't repointed) -
    // the panel must fall back to the placeholder rather than rendering
    // a tag editor for a nonexistent asset.
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(1);
    app.session.set_active(ids[0]);
    app.assets.clear();

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| app.library_metadata_panel(ui),
        app,
    );
    harness.set_size(egui::vec2(320.0, 400.0));
    harness.run();

    assert!(harness.query_by_label("Tags").is_none());
    assert!(harness
        .query_by_label("Select a photo to view and edit its tags.")
        .is_some());
}

#[test]
fn library_view_reserves_no_metadata_panel_width_with_nothing_selected() {
    // The right panel must not permanently cost the grid width when
    // there's no photo to show metadata for.
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(3);
    app.session.select(std::iter::empty());
    assert_eq!(app.session.active_id(), None);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();

    assert!(
        harness
            .query_by_label("Select a photo to view and edit its tags.")
            .is_none(),
        "the metadata panel should not render at all with no selection"
    );
}
