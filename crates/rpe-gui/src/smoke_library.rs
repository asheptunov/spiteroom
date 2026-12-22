use super::smoke_helpers::*;
use super::*;
use rpe_catalog::Module;

#[test]
fn library_grid_requests_only_a_viewport_of_thumbnails() {
    // N far above what one viewport holds. The old version of this test used
    // 20 assets and asserted only `attempted < 20`, which passed on the
    // 4-per-frame *budget* rather than on the visibility gate — and the budget
    // is gone now (#345). The bound here is an explicit viewport count.
    let (app, ids) = app_with_photos(300);
    let mut harness = thumb_gate_harness(app, Module::Library, |app, ui| {
        let ctx = ui.ctx().clone();
        app.library_view(ui, &ctx);
    });
    harness.step();

    let requested = harness.state().thumbs.requested_keys();
    assert!(
        requested > 0,
        "the visible grid must start loading thumbnails"
    );
    // 1100x720 at a 210x200 cell is ~5 columns x ~4 rows. Allow generous slack
    // for partially-visible edge rows while staying far below `ids.len()`.
    assert!(
        requested <= LIBRARY_VIEWPORT_CELLS,
        "a frame must request a viewport's worth, not the catalog: \
         requested={requested} viewport<={LIBRARY_VIEWPORT_CELLS} total={}",
        ids.len()
    );
}

#[test]
fn filmstrip_requests_only_a_viewport_of_thumbnails() {
    // The filmstrip had neither a budget nor a gate: it called `thumb` for
    // every item in the filtered set on one frame, so entering Develop against
    // a large filter was a hard freeze (#345). This is that regression test.
    let (app, ids) = app_with_photos(300);
    let mut harness = filmstrip_harness(app);
    harness.step();

    let requested = harness.state().thumbs.requested_keys();
    assert!(requested > 0, "the strip must start loading thumbnails");
    // A 640pt-wide strip of ~300pt cells holds a handful, not 300.
    assert!(
        requested <= FILMSTRIP_VIEWPORT_CELLS,
        "entering Develop must not request the whole filtered set: \
         requested={requested} viewport<={FILMSTRIP_VIEWPORT_CELLS} total={}",
        ids.len()
    );
}

#[test]
fn grid_single_click_selects_and_double_click_opens_develop() {
    use egui::Modifiers;
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(3);
    app.session.enter_module(Module::Library);
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
        },
        app,
    );
    // Wider than the other Library harnesses: this test locates cells by
    // position (`nth`), so the grid needs enough width past the folder
    // and tag-metadata side panels to keep 3 cells on one row.
    harness.set_size(egui::vec2(1400.0, 720.0));
    harness.run();
    // Decode is off-thread now (#345), so a cell reads "…" until the pool
    // answers; this test locates cells by their "(no preview)" label.
    settle_thumbs(&mut harness);

    // A single click on the second cell (fake paths have no preview, so
    // cells render as "(no preview)" buttons) selects it — and stays in
    // the Library, the point of #191.
    harness
        .get_all_by_label_contains(", no preview")
        .nth(1)
        .unwrap()
        .click();
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[1]));
    assert_eq!(harness.state().session.module(), Module::Library);

    // A double-click selects and opens Develop. Both press/release pairs
    // go into a single frame's raw input: kittest's queue dispatches one
    // event per 0.25s step, which egui's 0.3s double-click window can
    // never span. (A different cell than above, so the single click
    // can't pair with these.)
    let pos = harness
        .get_all_by_label_contains(", no preview")
        .nth(2)
        .unwrap()
        .rect()
        .center();
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(pos));
    for _ in 0..2 {
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::default(),
            });
        }
    }
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[2]));
    assert_eq!(harness.state().session.module(), Module::Develop);
}

/// The Library grid shows the same compact `×N` version-count indicator
/// as the filmstrip (#276), and stays exactly one item per photo — a
/// two-version photo is still a single grid cell, just with the count
/// visible on it.
#[test]
fn library_grid_shows_version_count_indicator() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.create_version();
    app.reload_assets();

    let harness = library_harness(app);
    assert!(
        harness.query_by_label("×2").is_some(),
        "the two-version photo shows a ×2 indicator in the Library grid"
    );
    assert!(
        harness.query_by_label("×1").is_none(),
        "a single-version photo shows no version-count indicator at all"
    );
    // Still exactly 2 grid cells (one per photo), not 3 for the extra version.
    assert_eq!(harness.get_all_by_label_contains(", no preview").count(), 2);
}

#[test]
fn library_offers_relink_for_an_absent_unflagged_original() {
    use egui_kittest::kittest::Queryable as _;
    let dir = tempfile::tempdir().unwrap();
    let missing_path = dir.path().join("moved/original.arw");
    let (app, id) = app_with_asset_path(&missing_path);
    assert!(!missing_path.exists());
    assert!(!app.asset(id).unwrap().missing);

    let mut harness = library_harness(app);
    let tile_center = harness
        .get_by_label_contains(", no preview")
        .rect()
        .center();
    secondary_click(&mut harness, tile_center);

    assert!(harness.query_by_label("Find missing photo...").is_some());
    assert!(harness.query_by_label("Find missing folder...").is_some());
}

#[test]
fn library_does_not_treat_a_present_preview_failure_as_missing() {
    use egui_kittest::kittest::Queryable as _;
    let dir = tempfile::tempdir().unwrap();
    let present_path = dir.path().join("corrupt.arw");
    std::fs::write(&present_path, b"not a decodable raw").unwrap();
    let (app, id) = app_with_asset_path(&present_path);
    assert!(present_path.exists());
    assert!(!effective_missing(app.asset(id).unwrap()));

    let mut harness = library_harness(app);
    let tile_center = harness
        .get_by_label_contains(", no preview")
        .rect()
        .center();
    secondary_click(&mut harness, tile_center);

    assert!(harness.query_by_label("Find missing photo...").is_none());
    assert!(harness.query_by_label("Find missing folder...").is_none());
}

#[test]
fn develop_offers_immediate_recovery_for_an_absent_unflagged_original() {
    use egui_kittest::kittest::Queryable as _;
    let dir = tempfile::tempdir().unwrap();
    let missing_path = dir.path().join("moved/original.arw");
    let (mut app, id) = app_with_asset_path(&missing_path);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    assert!(!app.asset(id).unwrap().missing);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.develop_view(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();

    assert!(harness.query_by_label("Original file not found").is_some());
    let path_label = missing_path.display().to_string();
    assert!(harness.query_by_label(&path_label).is_some());
    assert!(harness.query_by_label("Find missing photo...").is_some());
    assert!(harness.query_by_label("Find missing folder...").is_some());
    assert!(
        !harness.state().preview_state.preview().is_rendering(),
        "known-absent originals should not start background rendering"
    );
}

#[test]
fn absent_folder_row_exposes_folder_recovery_before_rescan() {
    use egui_kittest::kittest::Queryable as _;
    let dir = tempfile::tempdir().unwrap();
    let missing_path = dir.path().join("moved-folder/original.arw");
    let (app, _id) = app_with_asset_path(&missing_path);

    let mut harness = library_harness(app);
    let row_center = harness.get_by_label("moved-folder (1) !").rect().center();
    secondary_click(&mut harness, row_center);

    assert!(harness.query_by_label("Find missing folder...").is_some());
    assert!(harness.query_by_label("Find missing photo...").is_none());
}

/// Issue #231, full click-through: a folder's right-click "Remove from
/// catalog..." hides its photos (grid + sidebar), the confirmation
/// discloses the non-destructive behavior, "Hidden" lists it with a
/// Restore action, and Restore brings it back exactly.
#[test]
fn removing_a_folder_hides_it_and_restore_brings_it_back() {
    use egui_kittest::kittest::Queryable as _;
    let cfg = tempfile::tempdir().unwrap();
    let settings_path = cfg.path().join("settings.json");
    let app = app_with_folder_paths(
        &[
            "/photos/tripA/a.arw",
            "/photos/tripA/b.arw",
            "/photos/tripB/c.arw",
        ],
        settings_path,
    );
    // `library_view` alone doesn't render the hide-folder confirmation —
    // like every modal overlay (delete, settings, import), it's rendered
    // at the top level alongside the active module — so this harness
    // renders both in one frame, matching `RpeApp::ui`'s real order.
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
            app.hide_folder_overlay_ui(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();
    assert_eq!(harness.state().assets.len(), 3);
    assert!(
        harness.query_by_label("Hidden").is_none(),
        "nothing hidden yet"
    );

    let row_center = harness.get_by_label("tripA (2) !").rect().center();
    secondary_click(&mut harness, row_center);
    assert!(harness.query_by_label("Remove from catalog...").is_some());
    harness.get_by_label("Remove from catalog...").click();
    harness.run();

    // The confirmation names the count and discloses non-destructive
    // behavior before anything is actually hidden.
    assert!(harness
        .query_by_label("Remove “tripA” (2 photos) from the catalog?")
        .is_some());
    assert_eq!(harness.state().assets.len(), 3, "not yet hidden");
    harness.get_by_label("Remove from Catalog").click();
    harness.run();

    // tripA's photos are gone from the grid and its sidebar row, but the
    // rows and their develop state are intact (not deleted).
    assert!(harness.query_by_label("tripA (2) !").is_none());
    assert_eq!(
        harness.state().assets.len(),
        1,
        "tripA's 2 photos are hidden"
    );
    let hidden_ids: Vec<_> = harness.state().hidden_assets.iter().map(|a| a.id).collect();
    assert_eq!(hidden_ids.len(), 2);
    for id in &hidden_ids {
        let hidden = harness.state().session.catalog.get(*id).unwrap().unwrap();
        assert!(hidden.hidden);
        assert!(
            hidden.develop.is_identity(),
            "row and develop state are intact, just not listed"
        );
    }

    // Restorable from the Hidden section. "photos" (the recursive parent
    // bucket) and "tripA" (the leaf) both get a Restore button here since
    // tripA is the only hidden folder — sorted parent-before-child, so
    // the leaf's is the second; either restores the same 2 photos.
    assert!(harness.query_by_label("Hidden").is_some());
    assert!(harness.query_by_label("tripA (2)").is_some());
    harness.get_all_by_label("Restore").nth(1).unwrap().click();
    // Restore runs `reload_assets`, which drops the texture map and re-requests
    // the visible cells, so a bare `run()` here can race the pool (#345).
    run_and_settle(&mut harness);

    assert!(harness.query_by_label("tripA (2) !").is_some());
    assert_eq!(harness.state().assets.len(), 3);
    assert!(harness.state().hidden_assets.is_empty());
    assert!(harness.query_by_label("Hidden").is_none());
}

// Synthetic assets point at paths that don't exist on disk, so every folder
// row carries the "!" missing-folder recovery marker (see
// `folder_recovery_available`). That's orthogonal to collapse; these labels
// just spell out the exact rendered text the harness queries.
#[test]
fn folder_tree_triangle_collapses_descendants_and_persists() {
    use egui_kittest::kittest::Queryable as _;
    let cfg = tempfile::tempdir().unwrap();
    let settings_path = cfg.path().join("settings.json");
    // Two photos in the same subfolder → "photos" is the only parent
    // (the sole triangle); "2024" is a leaf. Hermetic config dir means the
    // app starts with nothing collapsed regardless of the dev's profile.
    let app = app_with_folder_paths(
        &["/photos/2024/a.arw", "/photos/2024/b.arw"],
        settings_path.clone(),
    );
    let mut harness = library_harness(app);
    assert!(harness
        .state()
        .settings_flow
        .settings
        .collapsed_folders
        .is_empty());

    // Both the parent and its descendant render initially.
    assert!(harness.query_by_label("photos (2) !").is_some());
    assert!(harness.query_by_label("2024 (2) !").is_some());

    // Clicking the collapse triangle hides the descendant and records the
    // collapse (keyed by the parent's own path) — without filtering.
    harness.get_by_label("⏷").click();
    harness.run();
    assert!(
        harness
            .state()
            .settings_flow
            .settings
            .collapsed_folders
            .contains(&PathBuf::from("/photos")),
        "collapsing records the folder's own path"
    );
    assert!(
        harness.state().browse.library_filter().is_none(),
        "triangle must not filter"
    );
    assert!(
        harness.query_by_label("2024 (2) !").is_none(),
        "descendant row is hidden while the parent is collapsed"
    );
    assert!(harness.query_by_label("photos (2) !").is_some());

    // The collapse persisted to the hermetic settings.json, so a fresh
    // load sees it — this is what survives a restart (#230).
    let reloaded = Settings::load_from(&settings_path);
    assert!(reloaded
        .collapsed_folders
        .contains(&PathBuf::from("/photos")));

    // Expanding restores the descendant.
    harness.get_by_label("⏵").click();
    harness.run();
    assert!(harness
        .state()
        .settings_flow
        .settings
        .collapsed_folders
        .is_empty());
    assert!(harness.query_by_label("2024 (2) !").is_some());
}

#[test]
fn folder_label_click_filters_without_collapsing() {
    use egui_kittest::kittest::Queryable as _;
    let cfg = tempfile::tempdir().unwrap();
    let settings_path = cfg.path().join("settings.json");
    let app = app_with_folder_paths(&["/photos/2024/a.arw", "/photos/2024/b.arw"], settings_path);
    let mut harness = library_harness(app);

    // Clicking the label (not the triangle) filters the library and
    // leaves the collapse state untouched.
    harness.get_by_label("photos (2) !").click();
    harness.run();
    assert_eq!(
        harness.state().browse.library_filter(),
        Some(&LibraryFilter::Folder(rpe_catalog::FolderFilter::Known(
            PathBuf::from("/photos")
        )))
    );
    assert!(
        harness
            .state()
            .settings_flow
            .settings
            .collapsed_folders
            .is_empty(),
        "selecting a folder must not collapse it"
    );
    assert!(harness.query_by_label("2024 (2) !").is_some());
}

/// Collapsing a folder must hide *all* descendants, including ones that sort
/// after a same-parent sibling whose name orders before the path separator
/// ('-' < '/'), which would break a naive adjacency-based hide.
#[test]
fn collapsing_hides_non_adjacent_descendants() {
    use egui_kittest::kittest::Queryable as _;
    let cfg = tempfile::tempdir().unwrap();
    let settings_path = cfg.path().join("settings.json");
    // Sorted by path: "/trip", "/trip-notes", "/trip/raw" — the sibling
    // "/trip-notes" sorts between "/trip" and its child "/trip/raw".
    let app = app_with_folder_paths(
        &["/trip/raw/a.arw", "/trip-notes/b.arw", "/trip/c.arw"],
        settings_path,
    );
    let mut harness = library_harness(app);
    assert!(harness.query_by_label("raw (1) !").is_some());

    harness
        .state_mut()
        .settings_flow
        .settings
        .collapsed_folders
        .insert(PathBuf::from("/trip"));
    harness.run();
    assert!(
        harness.query_by_label("raw (1) !").is_none(),
        "the non-adjacent child of a collapsed folder must still hide"
    );
    assert!(
        harness.query_by_label("trip-notes (1) !").is_some(),
        "an unrelated sibling stays visible"
    );
}

#[test]
fn filmstrip_panel_drag_resizes_within_bounds_and_survives_view_changes() {
    // Drive the real resizable `egui::Panel::bottom("filmstrip")` from
    // `develop_view`, including pointer input on its top separator. This
    // is the outermost headlessly drivable #323 surface: it proves the
    // user gesture, live thumbnail sizing, bounds, photo switches, and
    // fullscreen round-trip together.
    use egui::{Event, PointerButton};
    use egui_kittest::kittest::Queryable;

    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    // Set the viewport on the builder so the panel's persistent egui state
    // is initialized at the real test size, rather than at Harness's small
    // default and then carried over after `set_size`.
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1400.0, 900.0))
        .build_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                app.develop_view(ui, &ctx);
            },
            app,
        );
    harness.run();

    let initial = harness.state().preview_state.filmstrip().height();
    assert_eq!(
        initial, FILMSTRIP_DEFAULT_HEIGHT,
        "the first frame must preserve the pre-#323 default height"
    );
    // The fallback thumbnail is an accessibility Button labelled with the
    // filename. Its top is one standard egui panel margin below the
    // separator hit target.
    let photo_rect = harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "0.arw")
        .rect();
    let separator = egui::pos2(700.0, photo_rect.top() - 8.0);
    harness.event(Event::PointerMoved(separator));
    harness.step();
    harness.event(Event::PointerButton {
        pos: separator,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.event(Event::PointerMoved(separator - egui::vec2(0.0, 80.0)));
    harness.step();
    harness.event(Event::PointerButton {
        pos: separator - egui::vec2(0.0, 80.0),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();

    let resized = harness.state().preview_state.filmstrip().height();
    assert!(
        resized > initial + 50.0,
        "dragging the top edge upward must make the filmstrip taller: {initial} -> {resized}; photo={photo_rect:?}, separator={separator:?}"
    );
    assert!(
        (FILMSTRIP_MIN_HEIGHT..=FILMSTRIP_MAX_HEIGHT).contains(&resized),
        "the dragged height must remain bounded, got {resized}"
    );
    assert_eq!(
        harness.state().filmstrip_thumb_height(),
        resized - FILMSTRIP_METADATA_ROW_HEIGHT,
        "thumbnail cell height must derive from the live panel height"
    );

    // Switching photos does not rebuild the layout state.
    harness.state_mut().session.set_active(ids[1]);
    harness.run();
    assert_eq!(
        harness.state().preview_state.filmstrip().height(),
        resized,
        "photo switches must preserve the chosen height"
    );

    // Fullscreen temporarily omits the panel but must not reset it.
    harness
        .state_mut()
        .preview_state
        .filmstrip_mut()
        .set_fullscreen(true);
    harness.run();
    assert_eq!(
        harness.state().preview_state.filmstrip().height(),
        resized,
        "fullscreen must retain the session-only height while the strip is hidden"
    );
    harness
        .state_mut()
        .preview_state
        .filmstrip_mut()
        .set_fullscreen(false);
    harness.run();
    assert_eq!(
        harness.state().preview_state.filmstrip().height(),
        resized,
        "leaving fullscreen must restore the chosen height"
    );
}

#[test]
fn filmstrip_panel_clamps_out_of_range_session_heights() {
    // Fresh panel state for each probe proves the `size_range` wiring
    // itself. The interaction test above proves a real separator drag;
    // these extremes pin the bounds without relying on egui accepting
    // several synthetic drags in one pointer session.
    for input in [
        FILMSTRIP_MIN_HEIGHT - 1_000.0,
        FILMSTRIP_MAX_HEIGHT + 1_000.0,
    ] {
        let (mut app, ids) = app_with_photos(1);
        app.session.set_active(ids[0]);
        app.preview_state.filmstrip_mut().set_height(input);
        let harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1400.0, 900.0))
            .build_ui_state(
                |ui, app: &mut RpeApp| {
                    let ctx = ui.ctx().clone();
                    app.develop_view(ui, &ctx);
                },
                app,
            );
        let clamped = harness.state().preview_state.filmstrip().height();
        assert!(
            (FILMSTRIP_MIN_HEIGHT..=FILMSTRIP_MAX_HEIGHT).contains(&clamped),
            "the panel must clamp an out-of-range session height, got {clamped}"
        );
        if input < FILMSTRIP_MIN_HEIGHT {
            assert!(clamped <= FILMSTRIP_DEFAULT_HEIGHT);
        } else {
            assert!(clamped >= FILMSTRIP_DEFAULT_HEIGHT);
        }
    }
}

#[test]
fn filmstrip_click_and_arrows_switch_photos_but_not_while_typing() {
    use egui_kittest::kittest::Queryable;
    let (app, ids) = app_with_photos(3);
    let mut harness = filmstrip_harness(app);

    // Click the third photo's cell. (Fake paths have no embedded preview,
    // so cells render as buttons labelled with the filename.)
    harness.get_by_label("2.arw").click();
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[2]));

    // Arrow keys step through the strip.
    harness.key_press(egui::Key::ArrowLeft);
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[1]));
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert_eq!(harness.state().session.active_id(), Some(ids[2]));

    // While a text box has focus, plain-key shortcuts must not fire:
    // arrows stay in the text box and digits don't rate the photo.
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness.key_press(egui::Key::ArrowLeft);
    harness.run();
    harness.key_press(egui::Key::Num3);
    harness.run();
    assert_eq!(
        harness.state().session.active_id(),
        Some(ids[2]),
        "typing must not navigate"
    );
    assert_eq!(
        harness.state().asset(ids[2]).unwrap().cull.rating,
        0,
        "typing must not rate"
    );
}

/// #322 acceptance: a filmstrip right-click exposes the same Copy /
/// Reveal / Export / Delete rows as the Library grid, end to end through
/// real pointer input (not just the underlying resolver functions).
#[test]
fn filmstrip_right_click_exposes_copy_export_and_delete() {
    use egui_kittest::kittest::Queryable as _;
    let (app, _ids) = app_with_photos(3);
    let mut harness = filmstrip_harness(app);

    let tile_center = harness.get_by_label("0.arw").rect().center();
    secondary_click(&mut harness, tile_center);

    assert!(harness.query_by_label("Copy to folder...").is_some());
    assert!(harness.query_by_label("Reveal in file browser").is_some());
    assert!(harness.query_by_label("Export...").is_some());
    assert!(harness.query_by_label("Delete...").is_some());
}

/// #322: right-clicking a filmstrip photo that's *not* part of the
/// current selection acts only on that photo and leaves the existing
/// selection alone — same semantics `context_menu_targets` already gives
/// the Library grid.
#[test]
fn filmstrip_right_click_on_unselected_photo_targets_only_it() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, ids) = app_with_photos(3);
    app.session.select(vec![ids[0], ids[1]]);
    let mut harness = filmstrip_harness(app);

    // Right-click the third photo, which isn't part of the selection.
    let tile_center = harness.get_by_label("2.arw").rect().center();
    secondary_click(&mut harness, tile_center);
    harness.get_by_label("Delete...").click();
    harness.run();

    assert_eq!(
        harness
            .state()
            .overlays
            .delete_prompt
            .as_ref()
            .map(|p| p.ids.clone()),
        Some(vec![ids[2]]),
        "acts on only the clicked photo"
    );
    assert_eq!(
        harness.state().session.selection(),
        &[ids[0], ids[1]],
        "the existing selection must survive an unselected right-click"
    );
}

/// #322: the complementary selected-group path, driven through the actual
/// filmstrip menu rather than only the target resolver.
#[test]
fn filmstrip_right_click_on_selected_photo_targets_the_selection() {
    use egui_kittest::kittest::Queryable as _;
    let (mut app, ids) = app_with_photos(3);
    app.session.select(vec![ids[0], ids[1]]);
    let mut harness = filmstrip_harness(app);

    let tile_center = harness.get_by_label("0.arw").rect().center();
    secondary_click(&mut harness, tile_center);
    harness.get_by_label("Delete...").click();
    harness.run();

    assert_eq!(
        harness
            .state()
            .overlays
            .delete_prompt
            .as_ref()
            .map(|prompt| prompt.ids.clone()),
        Some(vec![ids[0], ids[1]]),
        "a selected tile targets the whole selection"
    );
    assert_eq!(
        harness.state().session.selection(),
        &[ids[0], ids[1]],
        "right-clicking must not disturb the selection"
    );
}

#[test]
fn batch_cull_targets_the_selection_and_collapses_on_clear() {
    let (mut app, ids) = app_with_photos(4);

    // Select every visible photo, then rate — all four get three stars.
    let order = app.visible_asset_ids();
    app.session.select_all(&order);
    assert_eq!(app.session.selection_len(), 4);
    app.rate_selection(3);
    for &id in &ids {
        assert_eq!(app.asset(id).unwrap().cull.rating, 3, "batch rate up");
    }

    // Pressing the same value toggles the whole selection back to zero,
    // with the direction decided by the active (primary) photo.
    app.rate_selection(3);
    for &id in &ids {
        assert_eq!(
            app.asset(id).unwrap().cull.rating,
            0,
            "batch rate toggles off"
        );
    }

    // Flagging is batched the same way.
    app.flag_selection(Flag::Pick);
    for &id in &ids {
        assert_eq!(app.asset(id).unwrap().cull.flag, Flag::Pick, "batch flag");
    }

    // Esc collapses to just the active photo; a rating then touches only it.
    app.session.clear_selection();
    assert_eq!(app.session.selection_len(), 1);
    let active = app.session.active_id().unwrap();
    app.rate_selection(5);
    assert_eq!(app.asset(active).unwrap().cull.rating, 5);
    for &id in &ids {
        if id != active {
            assert_eq!(
                app.asset(id).unwrap().cull.rating,
                0,
                "only active re-rated"
            );
        }
    }
}

#[test]
fn command_a_selects_all_and_a_rating_key_rates_the_whole_selection() {
    let (app, ids) = app_with_photos(4);
    let mut harness = filmstrip_harness(app);

    // Cmd/Ctrl+A selects every visible photo (App-context binding).
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.run();
    assert_eq!(harness.state().session.selection_len(), 4);

    // One rating keystroke now rates the entire selection.
    harness.key_press(egui::Key::Num3);
    harness.run();
    for &id in &ids {
        assert_eq!(
            harness.state().asset(id).unwrap().cull.rating,
            3,
            "Cmd+A then a digit rates the whole selection"
        );
    }
}

#[test]
fn import_chord_opens_overlay_except_while_typing() {
    use egui_kittest::kittest::Queryable;
    let (app, _ids) = app_with_photos(1);
    let mut harness = filmstrip_harness(app);
    let import_chord = egui::Modifiers {
        shift: true,
        command: true,
        ..Default::default()
    };

    harness.key_press_modifiers(import_chord, egui::Key::I);
    harness.run();
    assert!(
        harness.state().import_flow.overlay.is_some(),
        "Ctrl/Cmd+Shift+I should open the import overlay"
    );

    // Close it, then focus the text box: the same chord must not reopen
    // it while typing (the typing guard covers App-context actions too).
    harness.state_mut().import_flow.overlay = None;
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness.key_press_modifiers(import_chord, egui::Key::I);
    harness.run();
    assert!(
        harness.state().import_flow.overlay.is_none(),
        "typing must suppress the import chord"
    );
}
