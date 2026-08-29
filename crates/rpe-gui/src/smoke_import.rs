use super::smoke_helpers::*;
use super::*;
use rpe_catalog::Catalog;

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
    assert!(!ov.scanned);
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
        dir: "sentinel".into(),
        recursive: true,
        rolls: rpe_catalog::RollPolicy::Unpack,
        copy: false,
        copy_dest: String::new(),
        dated: true,
        extract_frames: false,
        rows: Vec::new(),
        scanned: true,
        error: None,
    });

    // Reopening (e.g. the keyboard chord fired again) must not reset the
    // in-progress scan/selection.
    app.open_import_overlay();
    let ov = app.import_flow.overlay.as_ref().unwrap();
    assert_eq!(ov.dir, "sentinel", "existing overlay state must survive");
    assert!(ov.scanned);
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

    // Uncheck b.arw via its checkbox, then press the Import button.
    harness.get_by_label("b.arw").click();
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

    harness.get_by_label("Uncheck all").click();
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
