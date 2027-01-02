//! Unit tests for [`ImportFlow`]'s option round-trip (#390).
//!
//! These cover the logic the extraction made directly testable: seeding a
//! dialog from the remembered options, and folding a dialog's options back
//! into the flow. The dialog's *rendering* is UI state with no pure logic and
//! stays covered by the existing `main_smoke.rs` tests
//! (`import_dialog_scans_and_imports_only_the_checked_subset` and its
//! neighbours), which drive the real overlay through `egui_kittest`.

use super::*;

/// A flow ships with Add handling and frame extraction on.
#[test]
fn new_uses_shipped_defaults() {
    let flow = ImportFlow::new();
    assert!(flow.overlay.is_none());
    assert!(flow.extract_frames, "safe per-frame delete is the default");
    assert!(matches!(flow.file_handling, rpe_catalog::FileHandling::Add));
}

/// Opening seeds the dialog from the remembered options.
#[test]
fn open_seeds_dialog_from_remembered_options() {
    let mut flow = ImportFlow::new();
    flow.extract_frames = false;
    flow.file_handling = rpe_catalog::FileHandling::Copy {
        dest: std::path::PathBuf::from("/photos"),
        dated: false,
    };

    assert!(flow.open());
    let ov = flow.overlay.as_ref().expect("dialog opened");
    assert!(ov.copy);
    assert_eq!(
        ov.copy_dest,
        std::path::PathBuf::from("/photos").display().to_string()
    );
    assert!(!ov.dated);
    assert!(!ov.extract_frames);
    assert!(ov.recursive, "subfolders are included by default");
    assert!(!ov.scanned());
}

/// A second open is a no-op, so re-triggering File → Import… can't wipe the
/// dialog the user is already filling in.
#[test]
fn open_is_idempotent_while_a_dialog_is_open() {
    let mut flow = ImportFlow::new();
    assert!(flow.open());
    flow.overlay.as_mut().unwrap().dir = "/cards/eos".to_string();

    assert!(!flow.open(), "second open reports no dialog was created");
    assert_eq!(
        flow.overlay.as_ref().unwrap().dir,
        "/cards/eos",
        "the in-progress dialog survives"
    );
}

/// `remember` folds the dialog's choices back into the flow and describes them
/// as engine `ImportOptions`.
#[test]
fn remember_round_trips_copy_options() {
    let mut flow = ImportFlow::new();
    flow.open();
    {
        let ov = flow.overlay.as_mut().unwrap();
        ov.copy = true;
        ov.copy_dest = "  /dest  ".to_string();
        ov.dated = true;
        ov.extract_frames = false;
        ov.rolls = rpe_catalog::RollPolicy::Unpack;
    }
    let ov = flow.overlay.take().unwrap();
    let options = flow.remember(&ov);

    assert_eq!(options.rolls, rpe_catalog::RollPolicy::Unpack);
    assert!(!options.extract_frames);
    match &flow.file_handling {
        rpe_catalog::FileHandling::Copy { dest, dated } => {
            assert_eq!(dest, &std::path::PathBuf::from("/dest"), "dest is trimmed");
            assert!(dated);
        }
        other => panic!("expected Copy handling, got {other:?}"),
    }
    // The remembered options seed the *next* dialog.
    flow.open();
    let next = flow.overlay.as_ref().unwrap();
    assert!(next.copy);
    assert!(!next.extract_frames);
    assert_eq!(next.rolls, rpe_catalog::RollPolicy::Unpack);
}

/// Unchecking Copy reverts the flow to Add handling.
#[test]
fn remember_reverts_to_add_when_copy_is_unchecked() {
    let mut flow = ImportFlow::new();
    flow.file_handling = rpe_catalog::FileHandling::Copy {
        dest: std::path::PathBuf::from("/photos"),
        dated: true,
    };
    flow.open();
    flow.overlay.as_mut().unwrap().copy = false;
    let ov = flow.overlay.take().unwrap();
    let options = flow.remember(&ov);

    assert!(matches!(options.handling, rpe_catalog::FileHandling::Add));
    assert!(matches!(flow.file_handling, rpe_catalog::FileHandling::Add));
}

#[test]
fn discovery_keeps_partial_rows_and_ignores_the_closed_dialogs_batches() {
    use std::path::PathBuf;
    let mut flow = ImportFlow::new();
    let catalog = rpe_catalog::Catalog::open_in_memory().unwrap();
    let ctx = egui::Context::default();
    flow.open();
    flow.overlay.as_mut().unwrap().scan = ScanState::Scanning;
    let old = flow.scanner.hand_driven();
    let old_generation = flow.scanner.generation();
    let row = |name: &str| (PathBuf::from(name), 1);
    old.send((
        old_generation,
        scan::Message::Batch(vec![row("z.arw"), row("a.arw"), row("z.arw")]),
    ))
    .unwrap();
    flow.pump_scan(&catalog, &ctx);
    assert_eq!(
        flow.overlay.as_ref().unwrap().rows[0].0.path,
        PathBuf::from("z.arw")
    );
    assert_eq!(flow.overlay.as_ref().unwrap().rows.len(), 2);
    flow.cancel_scan(true);
    let overlay = flow.overlay.take().unwrap();
    assert!(overlay.scanned());
    assert_eq!(overlay.rows[0].0.path, PathBuf::from("a.arw"));
    assert!(old
        .send((old_generation, scan::Message::Batch(vec![row("old.arw")])))
        .is_err());

    flow.open();
    flow.overlay.as_mut().unwrap().scan = ScanState::Scanning;
    let current = flow.scanner.hand_driven();
    current
        .send((old_generation, scan::Message::Batch(vec![row("old.arw")])))
        .unwrap();
    current
        .send((
            flow.scanner.generation(),
            scan::Message::Batch(vec![row("new.arw")]),
        ))
        .unwrap();
    current
        .send((flow.scanner.generation(), scan::Message::Finished(Ok(()))))
        .unwrap();
    drop(current);
    for _ in 0..3 {
        flow.pump_scan(&catalog, &ctx);
    }
    let overlay = flow.overlay.unwrap();
    assert!(overlay.scanned());
    assert_eq!(overlay.rows.len(), 1);
    assert_eq!(overlay.rows[0].0.path, PathBuf::from("new.arw"));
}

#[test]
fn import_confirmation_cannot_start_until_discovery_is_finished_or_canceled() {
    use crate::a11y_harness::{click, drag, launch_at};
    use egui_kittest::kittest::{NodeT, Queryable};

    let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
    app.import_flow.open();
    let overlay = app.import_flow.overlay.as_mut().unwrap();
    overlay.scan = ScanState::Scanning;
    overlay.extract_frames = false;
    let batches = app.import_flow.scanner.hand_driven();
    batches
        .send((
            app.import_flow.scanner.generation(),
            scan::Message::Batch(vec![("incoming.arw".into(), 0)]),
        ))
        .unwrap();
    let mut h = launch_at(app, true, 1. / 60.);
    h.get_by_label("Scanning… 1 found");
    let progress = h.get_by_role(egui::accesskit::Role::ProgressIndicator);
    assert!(progress.accesskit_node().numeric_value().is_none());
    click(&mut h, "Confirm import");
    h.get_by_label("Waiting for the scan to finish.");
    click(&mut h, "Import checked photos");
    assert!(h.state().import_flow.overlay.is_some());
    assert!(!h.state().import_flow.importer.is_busy());
    let button = h.get_by_label("Cancel scan").rect();
    let center = button.center();
    let near_edge = egui::pos2(button.max.x - 2., center.y);
    drag(&mut h, &[near_edge, near_edge + egui::vec2(8., 0.)]);
    assert!(h.state().import_flow.overlay.as_ref().unwrap().scanning());
    drag(&mut h, &[center, center + egui::vec2(18., 0.), center]);
    assert!(h.state().import_flow.overlay.as_ref().unwrap().scanning());
    let button = |pressed| egui::Event::PointerButton {
        pos: center,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(center));
    h.step();
    h.event(button(true));
    h.step();
    h.event(egui::Event::PointerMoved(center + egui::vec2(18., 0.)));
    h.event(egui::Event::PointerMoved(center));
    h.event(button(false));
    h.step();
    assert!(h.state().import_flow.overlay.as_ref().unwrap().scanning());
    drag(&mut h, &[center, center + egui::vec2(8., 0.)]);
    let ov = h.state().import_flow.overlay.as_ref().unwrap();
    assert!(ov.scanned());
    assert!(h
        .query_by_role(egui::accesskit::Role::ProgressIndicator)
        .is_none());
    assert_eq!(ov.rows.len(), 1);
    assert!(!h.state().import_flow.importer.is_busy());
}

#[test]
fn a_failed_or_disconnected_scan_requires_acknowledging_partial_results() {
    let catalog = rpe_catalog::Catalog::open_in_memory().unwrap();
    let ctx = egui::Context::default();
    for report_error in [false, true] {
        let mut flow = ImportFlow::new();
        flow.open();
        flow.overlay.as_mut().unwrap().scan = ScanState::Scanning;
        let batches = flow.scanner.hand_driven();
        let generation = flow.scanner.generation();
        batches
            .send((
                generation,
                scan::Message::Batch(vec![("partial.arw".into(), 0)]),
            ))
            .unwrap();
        if report_error {
            batches
                .send((
                    generation,
                    scan::Message::Finished(Err("Source unavailable".into())),
                ))
                .unwrap();
        }
        drop(batches);
        flow.pump_scan(&catalog, &ctx);
        flow.pump_scan(&catalog, &ctx);
        let ov = flow.overlay.as_ref().unwrap();
        assert!(!ov.scanning() && !ov.scanned());
        assert_eq!(ov.rows.len(), 1);
        assert_eq!(
            ov.scan_error(),
            Some(if report_error {
                "Source unavailable"
            } else {
                "Scan ended before discovery finished."
            })
        );
        flow.cancel_scan(true);
        assert!(flow.overlay.as_ref().unwrap().scanned());
    }
}

#[test]
fn duplicate_opt_in_requires_reviewing_checks_and_resets_with_source() {
    use egui::accesskit::Role;
    use egui_kittest::{kittest::Queryable, Harness};

    for gallery in [false, true] {
        let mut flow = ImportFlow::new();
        flow.open();
        let ov = flow.overlay.as_mut().unwrap();
        ov.scan = ScanState::Done;
        ov.rows.push((
            rpe_catalog::ScanCandidate {
                path: "a.arw".into(),
                file_size: 100,
                already_imported: false,
            },
            true,
        ));
        let mut h = Harness::new_ui_state(
            |ui, flow: &mut ImportFlow| {
                crate::v2::enable(ui.ctx(), gallery);
                flow.overlay.as_mut().unwrap().duplicate_review(ui);
            },
            flow,
        );
        assert!(!h
            .state()
            .overlay
            .as_ref()
            .unwrap()
            .keeps_content_duplicates());
        h.get_by_role_and_label(
            Role::CheckBox,
            "Keep identical photos at different paths for this import",
        )
        .click();
        h.run_steps(3);
        let ov = h.state().overlay.as_ref().unwrap();
        assert!(ov.keeps_content_duplicates());
        assert!(!ov.rows[0].1, "the user must review checks again");
        let ctx = h.ctx.clone();
        h.state_mut().rescan(&ctx, Some(vec![]));
        assert!(!h
            .state()
            .overlay
            .as_ref()
            .unwrap()
            .keeps_content_duplicates());
    }
}
