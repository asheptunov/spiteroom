use super::smoke_helpers::*;
use super::*;
use rpe_catalog::Catalog;

#[test]
fn managed_import_remembers_switches_and_populates_shoots() {
    let Some(files) = rpe_core::test_support::fixtures_or_skip(&["DSC00121.ARW", "DSC08132.ARW"])
    else {
        return;
    };
    let card = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    // Filename counters can restart across folders. A folder date is not
    // evidence of when a photo was taken.
    for (dir, fixture) in ["DCIM/100MSDCF", "custom/1999-01-01/stills"]
        .into_iter()
        .zip(files)
    {
        let parent = card.path().join(dir);
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::copy(fixture, parent.join("1.ARW")).unwrap();
    }
    let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
    let mut ov = scanned_overlay(&mut app, card.path());
    ov.organization = rpe_catalog::organization::Organization {
        managed: true,
        group: true,
        root: dest.path().into(),
    };
    app.import_checked(&egui::Context::default(), &ov);
    // This fixture needs two full reads in addition to metadata probing.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while app.import_flow.importer.is_busy() {
        app.pump_import();
        assert!(
            std::time::Instant::now() < deadline,
            "managed import stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.pump_import();
    assert_eq!(app.catalog_flow.albums.shoots.len(), 2, "{}", app.status);
    let assets = app.session.catalog.all_assets().unwrap();
    assert_eq!(assets.len(), 2);
    assert_ne!(assets[0].path, assets[1].path);
    for asset in &assets {
        let day = &asset.captured_at.as_ref().unwrap()[..10];
        assert!(asset
            .path
            .ends_with(std::path::Path::new(day).join("1.ARW")));
        assert!(asset.path.is_file());
    }
    app.open_import_overlay();
    let restored = app.import_flow.overlay.take().unwrap();
    assert_eq!(restored.organization, ov.organization);
    assert!(!restored.extract_frames);
    let saved = app.session.catalog.all_assets().unwrap()[0].path.clone();
    assert!(saved.starts_with(ov.organization.destination()));
    ov.organization.managed = false;
    ov.organization.save(&app.session.catalog).unwrap();
    app.open_import_overlay();
    let manual = app.import_flow.overlay.take().unwrap();
    assert!(!manual.organization.managed && manual.organization.group);
    assert!(saved.exists());
}
#[test]
fn import_dialog_scans_and_imports_only_the_checked_subset() {
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);

    let mut ov = scanned_overlay(&mut app, src.path());
    assert_eq!(ov.rows.len(), 2, "both supported files scanned");
    assert!(
        ov.rows
            .iter()
            .all(|(c, checked)| *checked && !c.already_imported),
        "new files scan in checked"
    );

    // Uncheck b.arw; only a.arw may be attempted (it fails probing —
    // that's the point: exactly one attempt).
    ov.rows[1].1 = false;
    app.import_checked(&egui::Context::default(), &ov);
    pump_import_until_done(&mut app);
    assert!(
        app.status.contains("1 failed"),
        "only the checked file was attempted: {}",
        app.status
    );
}

#[test]
fn already_imported_files_scan_in_unchecked() {
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    // Catalog an asset at a.arw's exact path (metadata is irrelevant).
    let mut fake = fake_asset();
    fake.path = src.path().join("a.arw");
    cat.insert_asset(&fake).unwrap();

    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    let flags: Vec<(bool, bool)> = ov
        .rows
        .iter()
        .map(|(c, checked)| (c.already_imported, *checked))
        .collect();
    assert_eq!(
        flags,
        [(true, false), (false, true)],
        "the catalogued file is grayed out, the new one is checked"
    );
}

#[test]
fn open_import_opens_a_blank_overlay_without_a_native_picker() {
    // Regression test for #75: opening import used to launch the native
    // folder picker (blocking, and unrunnable headless). It must now open
    // straight into a blank, unscanned overlay.
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    app.open_import_overlay();
    let ov = app
        .import_flow
        .overlay
        .as_ref()
        .expect("overlay should open");
    assert_eq!(ov.dir, "");
    assert!(!ov.scanned());
    assert!(ov.rows.is_empty());
}

#[test]
fn open_import_defaults_to_unpacking_and_extracting_burst_frames() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    app.open_import_overlay();
    let ov = app
        .import_flow
        .overlay
        .as_ref()
        .expect("overlay should open");
    assert_eq!(ov.rolls, rpe_catalog::RollPolicy::Unpack);
    assert!(
        ov.extract_frames,
        "extract-to-standalone-DNG should default on"
    );
}

#[test]
fn open_import_is_idempotent_while_overlay_is_open() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    app.import_flow.overlay = Some(ImportOverlay {
        gap: rpe_catalog::shoots::DEFAULT_GAP_MINUTES,
        gallery: Default::default(),
        move_files: false,
        shoots: Default::default(),
        organization: Default::default(),
        settings_message: None,
        dir: "sentinel".into(),
        recursive: true,
        rolls: rpe_catalog::RollPolicy::Unpack,
        copy: false,
        copy_dest: String::new(),
        dated: true,
        extract_frames: false,
        rows: Vec::new(),
        scan: crate::import_flow::ScanState::Done,
    });

    // Reopening (e.g. the keyboard chord fired again) must not reset the
    // in-progress scan/selection.
    app.open_import_overlay();
    let ov = app.import_flow.overlay.as_ref().unwrap();
    assert_eq!(ov.dir, "sentinel", "existing overlay state must survive");
    assert!(ov.scanned());
}

#[test]
fn import_dialog_ui_unchecks_and_imports_through_real_widgets() {
    use egui_kittest::kittest::Queryable;
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    app.import_flow.overlay = Some(ov);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.import_overlay_ui(&ctx);
            app.pump_import();
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.run();
    // The overlay pumps the thumbnail pool, so a decode landing mid-`run()`
    // counts as a fresh repaint and can push it past max_steps. Settle once up
    // front and every later `run()` in the test converges deterministically.
    settle_thumbs(&mut harness);

    // Uncheck b.arw via its checkbox, then press the Import button.
    harness
        .get_by_role_and_label(egui::accesskit::Role::CheckBox, "b.arw")
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    // The import runs on a worker thread now: step (don't `run`, which
    // panics past max_steps while repaints stream in) until it lands.
    for _ in 0..1000 {
        harness.step();
        if !harness.state().import_flow.importer.is_busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    assert!(
        harness.state().import_flow.overlay.is_none(),
        "dialog closes on import"
    );
    assert!(
        harness.state().status.contains("1 failed"),
        "only a.arw was attempted: {}",
        harness.state().status
    );
}

#[test]
fn import_button_is_disabled_while_an_import_runs() {
    use egui_kittest::kittest::Queryable;
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    app.import_flow.overlay = Some(ov);
    // A hand-driven in-flight import (the sender stays open → busy).
    let (importer, _tx, _cancel) = import::hand_driven(5);
    app.import_flow.importer = importer;

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.import_overlay_ui(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.step();

    // Everything is checked, but Import must stay disabled: clicking it
    // does nothing while another import is running.
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    harness.step();
    assert!(
        harness.state().import_flow.overlay.is_some(),
        "dialog stays open; the click was ignored"
    );
}

/// Copy mode end-to-end through the real background pipeline: the copy
/// lands under the destination, the catalog points at it (not the
/// source), and the choice is remembered for the next dialog.
#[test]
fn copy_mode_imports_copies_through_the_background_pipeline() {
    let Some(roll) =
        rpe_core::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"]).map(|mut v| v.remove(0))
    else {
        return;
    };
    let src = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    std::fs::copy(&roll, src.path().join("IMG_0001.CR3")).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let mut ov = scanned_overlay(&mut app, src.path());
    ov.rolls = rpe_catalog::RollPolicy::First;
    ov.copy = true;
    ov.copy_dest = dest.path().display().to_string();

    app.import_checked(&egui::Context::default(), &ov);
    pump_import_until_done(&mut app);

    assert!(
        app.status.contains("copied 1 file(s)"),
        "status reports the copy: {}",
        app.status
    );
    assert_eq!(app.assets.len(), 1);
    let path = &app.assets[0].path;
    assert!(
        path.starts_with(dest.path()) && path.is_file(),
        "catalog points at the landed copy: {}",
        path.display()
    );
    assert!(
        matches!(
            app.import_flow.file_handling,
            rpe_catalog::FileHandling::Copy { .. }
        ),
        "the choice is remembered for the next dialog"
    );
}

/// Choosing Copy without a destination disables Import; filling the
/// destination re-enables it.
#[test]
fn copy_mode_ui_requires_a_destination() {
    use egui_kittest::kittest::Queryable;
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let mut ov = scanned_overlay(&mut app, src.path());
    ov.copy = true;
    ov.copy_dest = String::new();
    app.import_flow.overlay = Some(ov);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.import_overlay_ui(&ctx);
            app.pump_import();
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.run();
    // The overlay pumps the thumbnail pool, so a decode landing mid-`run()`
    // counts as a fresh repaint and can push it past max_steps. Settle once up
    // front and every later `run()` in the test converges deterministically.
    settle_thumbs(&mut harness);

    // No destination: the Import click is ignored (button disabled).
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    harness.run();
    assert!(
        harness.state().import_flow.overlay.is_some(),
        "dialog stays open without a copy destination"
    );

    // With a destination the same click goes through.
    let dest = tempfile::tempdir().unwrap();
    harness
        .state_mut()
        .import_flow
        .overlay
        .as_mut()
        .unwrap()
        .copy_dest = dest.path().display().to_string();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    // Garbage files fail probing, but the import still runs and closes
    // the dialog — step until the worker finishes.
    for _ in 0..1000 {
        harness.step();
        if !harness.state().import_flow.importer.is_busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        harness.state().import_flow.overlay.is_none(),
        "dialog closes once a destination is set"
    );
    assert!(
        harness.state().status.contains("2 failed"),
        "garbage sources fail probing before any copy: {}",
        harness.state().status
    );
}

#[test]
fn import_dialog_ui_uncheck_all_disables_import() {
    use egui_kittest::kittest::Queryable;
    let src = import_source();
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    app.import_flow.overlay = Some(ov);

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.import_overlay_ui(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.run();
    // The overlay pumps the thumbnail pool, so a decode landing mid-`run()`
    // counts as a fresh repaint and can push it past max_steps. Settle once up
    // front and every later `run()` in the test converges deterministically.
    settle_thumbs(&mut harness);

    let button = harness.get_by_label("Uncheck all").rect();
    let start = button.center();
    let end = start + egui::vec2(8., 0.);
    assert!(button.contains(end));
    crate::a11y_harness::drag(&mut harness, &[start, end]);
    harness.run();
    // With nothing checked the Import button is disabled: clicking it
    // must not import or close the dialog.
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Import")
        .click();
    harness.run();
    assert!(
        harness.state().import_flow.overlay.is_some(),
        "dialog stays open; nothing was importable"
    );
    let checked = harness
        .state()
        .import_flow
        .overlay
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .filter(|(_, c)| *c)
        .count();
    assert_eq!(checked, 0);

    // Check all restores the selection.
    harness.get_by_label("Check all").click();
    harness.run();
    let checked = harness
        .state()
        .import_flow
        .overlay
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .filter(|(_, c)| *c)
        .count();
    assert_eq!(checked, 2);
}

#[test]
fn import_grid_requests_only_a_viewport_of_thumbnails() {
    // The symptom that motivated #345: the import grid had a per-frame decode
    // budget but no visibility gate, so a big card dump filled strictly in scan
    // order and the cells you scrolled to came last. N here is far more than
    // one viewport holds.
    let src = tempfile::tempdir().unwrap();
    for i in 0..400 {
        std::fs::write(src.path().join(format!("f{i:04}.arw")), b"garbage").unwrap();
    }
    let cat = Catalog::open_in_memory().unwrap();
    let mut app = RpeApp::new(cat);
    let ov = scanned_overlay(&mut app, src.path());
    assert_eq!(ov.rows.len(), 400, "all files scanned");
    app.import_flow.overlay = Some(ov);

    let mut harness = thumb_gate_harness(app, Module::Library, |app, ui| {
        let ctx = ui.ctx().clone();
        app.import_overlay_ui(&ctx);
    });
    harness.step();

    let requested = harness.state().thumbs.requested_keys();
    assert!(
        requested > 0,
        "the visible grid must start loading thumbnails"
    );
    assert!(
        requested <= IMPORT_VIEWPORT_CELLS,
        "one frame must request a viewport's worth, not the whole folder: \
         requested={requested} viewport<={IMPORT_VIEWPORT_CELLS} total=400"
    );
}

#[test]
fn a_second_launch_reads_the_cache_instead_of_decoding_again() {
    // Proves the disk cache actually spares the decode: assert on dispatch
    // counts, not wall time. `b.arw` has no recoverable preview, so this also
    // covers the negative marker — the case that would otherwise re-run the
    // ~25-50 ms render_preview fallback on every launch.
    let src = import_source();
    let cache_dir = tempfile::tempdir().unwrap();
    let cache = crate::thumb_cache::ThumbCache::new(cache_dir.path().join("thumbs"));
    let ctx = egui::Context::default();

    // First "launch": both files decode and cache their (negative) result.
    let mut first = ThumbStore::default();
    first.set_cache_for_test(cache.clone());
    for name in ["a.arw", "b.arw"] {
        first.lookup(ThumbKey::Path(src.path().join(name)), true);
    }
    settle_store(&mut first, &ctx);
    assert_eq!(first.dispatched(), 2, "both files decoded on a cold cache");
    assert_eq!(cache.misses(), 2, "a cold cache spares no decode");

    // Second "launch": a fresh store over the same cache dir. It still
    // dispatches (the cache read happens on the worker), but must resolve from
    // the cache rather than re-running the RAW decode.
    let mut second = ThumbStore::default();
    second.set_cache_for_test(cache.clone());
    for name in ["a.arw", "b.arw"] {
        second.lookup(ThumbKey::Path(src.path().join(name)), true);
    }
    settle_store(&mut second, &ctx);
    assert_eq!(
        cache.misses(),
        2,
        "the second launch must answer from the cache: no further misses, so \n         neither the embedded-JPEG decode nor the render_preview fallback re-ran"
    );
}

#[test]
fn import_moves_only_new_files_and_resets_consent() {
    let Some(fixtures) = rpe_core::test_support::fixtures_or_skip(&["DSC00121.ARW"]) else {
        return;
    };
    // macOS can expose the temporary directory through a /var symlink.
    let tmp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let card = tmp.path().join("Card");
    std::fs::create_dir(&card).unwrap();
    for name in ["a.ARW", "b.ARW"] {
        std::fs::copy(&fixtures[0], card.join(name)).unwrap();
    }
    let mut app = RpeApp::new(Catalog::open(tmp.path().join("test.rpedb")).unwrap());
    let mut ov = scanned_overlay(&mut app, &card);
    ov.organization = rpe_catalog::organization::Organization {
        managed: true,
        group: true,
        root: tmp.path().into(),
    };
    ov.move_files = true;
    app.import_checked(&egui::Context::default(), &ov);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while app.import_flow.importer.is_busy() || app.overlays.rename.is_busy() {
        app.pump_import();
        crate::rename_flow::pump(&mut app);
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let assets = app.session.catalog.all_assets().unwrap();
    assert_eq!(assets.len(), 1, "{}", app.status);
    assert!(
        assets[0].path.starts_with(ov.organization.destination()),
        "{}",
        app.status
    );
    assert!(assets[0].path.is_file());
    assert_eq!(std::fs::read_dir(card).unwrap().count(), 1);
    app.open_import_overlay();
    assert!(!app.import_flow.overlay.as_ref().unwrap().move_files);
}

#[test]
fn import_folder_launch_previews_without_consent() {
    let card = import_source();
    let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
    let ctx = egui::Context::default();
    crate::app_import::preview_folder(&mut app, &ctx, card.path().display().to_string());
    pump_scan_until_done(&mut app, &ctx);
    let overlay = app.import_flow.overlay.as_ref().unwrap();
    assert!(overlay.scanned() && !overlay.rows.is_empty());
    assert!(!overlay.move_files && !app.import_flow.importer.is_busy());
    assert!(app.session.catalog.all_assets().unwrap().is_empty());
}

#[test]
fn import_settings_returns_to_the_same_checked_photos() {
    use egui_kittest::kittest::Queryable;
    let source = import_source();
    let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
    let ctx = egui::Context::default();
    crate::app_import::preview_folder(&mut app, &ctx, source.path().display().to_string());
    pump_scan_until_done(&mut app, &ctx);
    let import = app.import_flow.overlay.as_mut().unwrap();
    assert!(import.rows.len() >= 2);
    import.rows[0].1 = false;
    let checks: Vec<bool> = import.rows.iter().map(|(_, checked)| *checked).collect();
    let mut h = crate::a11y_harness::launch(app, true);
    let button = h.get_by_label("Settings").rect();
    assert!((button.width() - button.height()).abs() < 1.0);
    let start = button.center();
    let end = start + egui::vec2(8., 0.);
    assert!(button.contains(end));
    crate::a11y_harness::drag(&mut h, &[start, end]);
    assert!(h.state().overlays.settings.is_some());
    h.key_press(egui::Key::Escape);
    crate::a11y_harness::settle(&mut h);
    assert!(h.state().overlays.settings.is_none());
    let import = h.state().import_flow.overlay.as_ref().unwrap();
    assert_eq!(
        import
            .rows
            .iter()
            .map(|(_, checked)| *checked)
            .collect::<Vec<_>>(),
        checks
    );
    assert!(h.state().session.catalog.all_assets().unwrap().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn native_settings_preserves_import_checks_in_both_interfaces() {
    for gallery in [false, true] {
        let source = import_source();
        let mut app = RpeApp::new(Catalog::open_in_memory().unwrap());
        let ctx = egui::Context::default();
        crate::app_import::preview_folder(&mut app, &ctx, source.path().display().to_string());
        pump_scan_until_done(&mut app, &ctx);
        app.import_flow.overlay.as_mut().unwrap().rows[0].1 = false;

        let mut h = crate::a11y_harness::launch(app, gallery);
        let ctx = h.ctx.clone();
        let _request = crate::native_settings::request_for_test();
        crate::native_settings::service(h.state_mut(), &ctx);
        assert!(h.state().overlays.settings.is_some());
        h.key_press(egui::Key::Escape);
        crate::a11y_harness::settle(&mut h);
        let app = h.state();
        assert!(app.overlays.settings.is_none());
        assert!(!app.import_flow.overlay.as_ref().unwrap().rows[0].1);
    }
}
