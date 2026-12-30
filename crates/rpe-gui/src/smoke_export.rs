use super::smoke_helpers::*;
use super::*;
use crate::export::{ExportJob, ExportOutcome};
use rpe_catalog::{Catalog, FolderFilter, Module};
use rpe_core::DevelopSettings;

#[test]
fn remove_from_catalog_drops_rows_and_repoints_selection() {
    let (mut app, ids) = app_with_photos(4);
    app.session.select(vec![ids[0], ids[1]]);
    app.remove_from_catalog(&[ids[0], ids[1]]);

    assert_eq!(app.assets.len(), 2, "two rows dropped");
    assert!(app.asset(ids[0]).is_none());
    assert!(app.asset(ids[1]).is_none());
    let active = app.session.active_id().unwrap();
    assert!(
        app.assets.iter().any(|a| a.id == active),
        "active repoints to a surviving asset"
    );
    assert!(app.status.contains("Removed 2"));
}

#[test]
fn delete_from_disk_skips_files_on_an_unavailable_location() {
    // fake_asset_n paths (/photos/*.arw) don't exist on disk — standing in
    // for an unplugged external drive. Delete from Disk must not drop the
    // catalog rows for files it can't reach.
    let (mut app, ids) = app_with_photos(2);
    app.session.select(ids.clone());
    app.delete_from_disk(&egui::Context::default(), &ids);

    assert_eq!(app.assets.len(), 2, "unreachable files are never removed");
    assert!(app.status.contains("skipped"));
}

#[test]
fn export_targets_the_whole_selection_or_the_active_photo() {
    let (mut app, ids) = app_with_photos(4);

    // Multi-selection: export acts on every selected photo, snapshotted.
    app.session.select(vec![ids[1], ids[2]]);
    app.open_export_dialog();
    let dialog = app.export_flow.dialog.as_ref().expect("dialog opens");
    assert_eq!(dialog.assets, vec![ids[1], ids[2]]);

    // No selection: falls back to the active photo alone.
    app.export_flow.dialog = None;
    app.session.clear_selection();
    app.session.set_active(ids[3]);
    app.open_export_dialog();
    assert_eq!(
        app.export_flow.dialog.expect("dialog opens").assets,
        vec![ids[3]]
    );
}

#[test]
fn export_settings_use_working_for_active_and_saved_for_the_rest() {
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    // Live, unsaved edit on the active photo.
    app.develop.working_mut().exposure = 1.5;
    app.develop.working_mut().ai_denoise.enabled = true;
    app.develop.working_mut().ai_denoise.amount = 35.;
    // A different saved recipe on the other photo.
    let mut other = DevelopSettings {
        contrast: 40.0,
        ..DevelopSettings::default()
    };
    other.ai_denoise.enabled = true;
    other.ai_denoise.amount = 80.;
    app.session.catalog.update_develop(ids[1], &other).unwrap();
    app.reload_assets();
    assert_eq!(
        app.export_settings_for(ids[0]).unwrap().ai_denoise.amount,
        35.
    );
    assert_eq!(
        app.export_settings_for(ids[1]).unwrap().ai_denoise,
        other.ai_denoise
    );

    assert_eq!(
        app.export_settings_for(ids[0]).unwrap().exposure,
        1.5,
        "active photo exports its live working edits"
    );
    assert_eq!(
        app.export_settings_for(ids[1]).unwrap().contrast,
        40.0,
        "other photos export their saved settings"
    );
}

/// A batch export must resolve *each* photo's own selected Develop version
/// (#276), not one global version or every photo's Primary — the real
/// risk this test targets is a batch path that accidentally reads a
/// shared/default version instead of the per-asset active selection.
/// `Asset.develop` is populated from the active version by the retargeted
/// catalog join (PR A / #276), so this also verifies `export_settings_for`
/// needs no version-aware code of its own — it's already correct by
/// construction as long as it reads `a.develop`.
#[test]
fn batch_export_resolves_each_photos_own_active_version() {
    let (mut app, ids) = app_with_photos(4);

    // Photo 0: create an alternative with distinct settings and select it.
    let alt0 = app.session.catalog.create_develop_version(ids[0]).unwrap();
    let alt0_settings = DevelopSettings {
        exposure: 0.7,
        ..DevelopSettings::default()
    };
    app.session
        .catalog
        .commit_develop(alt0.id, &alt0_settings, DevelopAction::Auto)
        .unwrap();

    // Photo 1: create two alternatives, select the second (non-default,
    // non-first-alternative) so this isn't accidentally passing just
    // because "the first alternative" happens to be selected.
    let _alt1_a = app.session.catalog.create_develop_version(ids[1]).unwrap();
    let alt1_b = app.session.catalog.create_develop_version(ids[1]).unwrap();
    let alt1_settings = DevelopSettings {
        contrast: 33.0,
        ..DevelopSettings::default()
    };
    app.session
        .catalog
        .commit_develop(alt1_b.id, &alt1_settings, DevelopAction::Auto)
        .unwrap();

    // Photo 2: left on Primary with its own distinct settings, to prove
    // the batch path doesn't force every photo onto an alternative either.
    let primary2_settings = DevelopSettings {
        vibrance: 12.0,
        ..DevelopSettings::default()
    };
    app.session
        .catalog
        .update_develop(ids[2], &primary2_settings)
        .unwrap();

    // The session's active photo is a distinct fourth photo, so none of
    // the three targets above is `working`-backed - this exercises the
    // batch/multi-photo export path, which reads each asset's own saved
    // `develop` (populated from its active version by PR A's join)
    // rather than the live edit buffer.
    app.session.set_active(ids[3]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.reload_assets();

    assert_eq!(
        app.export_settings_for(ids[0]).unwrap().exposure,
        0.7,
        "photo 0 exports its own selected alternative, not Primary"
    );
    assert_eq!(
        app.export_settings_for(ids[1]).unwrap().contrast,
        33.0,
        "photo 1 exports its second alternative specifically, not the first or Primary"
    );
    assert_eq!(
        app.export_settings_for(ids[2]).unwrap().vibrance,
        12.0,
        "photo 2 (still on Primary) exports its own Primary settings"
    );
}

/// #322: the filmstrip's context-menu Export must seed the dialog with
/// the resolved right-click target — not necessarily the live selection —
/// and must not disturb an existing multi-selection the way selecting
/// `ids` first (then calling `open_export_dialog`) would.
#[test]
fn open_export_dialog_for_seeds_the_dialog_without_touching_selection() {
    let (mut app, ids) = app_with_photos(3);
    app.session.select(vec![ids[0], ids[1]]);

    // Right-click an *unselected* photo: Export should act on it alone,
    // and the existing two-photo selection must survive untouched.
    let targets = app.context_menu_targets(ids[2]);
    assert_eq!(targets, vec![ids[2]]);
    app.open_export_dialog_for(targets);

    assert_eq!(
        app.export_flow
            .dialog
            .as_ref()
            .expect("dialog opens")
            .assets,
        vec![ids[2]]
    );
    assert_eq!(
        app.session.selection(),
        &[ids[0], ids[1]],
        "context-menu Export must not clobber the live selection"
    );

    // `export_settings_for` still keys off `active_id`, which
    // `open_export_dialog_for` never touches, so active-vs-saved
    // semantics hold regardless of which path opened the dialog.
    app.session.set_active(ids[2]);
    app.sync_working();
    app.develop.working_mut().exposure = 2.0;
    assert_eq!(app.export_settings_for(ids[2]).unwrap().exposure, 2.0);
}

#[test]
fn unique_export_path_suffixes_collisions_and_existing_files() {
    use std::collections::HashSet;
    let dir = tempfile::tempdir().unwrap();
    let mut used = HashSet::new();

    // First claim takes the name as-is.
    let a = unique_export_path(dir.path(), "IMG.jpg", &mut used);
    assert_eq!(a, dir.path().join("IMG.jpg"));

    // A second job with the same stem (e.g. same filename from two folders)
    // is suffixed rather than overwriting the first.
    let b = unique_export_path(dir.path(), "IMG.jpg", &mut used);
    assert_eq!(b, dir.path().join("IMG-1.jpg"));

    // An existing file on disk is also avoided.
    std::fs::write(dir.path().join("PIC.jpg"), b"x").unwrap();
    let c = unique_export_path(dir.path(), "PIC.jpg", &mut used);
    assert_eq!(c, dir.path().join("PIC-1.jpg"));
}

#[test]
fn delete_from_disk_keeps_a_file_that_other_roll_frames_share() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("roll.cr3");
    std::fs::File::create(&file)
        .unwrap()
        .write_all(b"raw")
        .unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    // Two frames of one roll, both pointing at the real shared file.
    let mut ids = Vec::new();
    for f in 0..2u32 {
        let mut a = fake_asset_n(f as usize);
        a.path = file.clone();
        a.frame_index = f;
        ids.push(cat.insert_asset(&a).unwrap());
    }
    let mut app = RpeApp::new(cat);

    // Delete just the first frame: its row goes, but the shared file must
    // stay because the second frame still references it (so no trashing
    // happens and the OS Trash is never touched in this test).
    app.session.select(vec![ids[0]]);
    app.delete_from_disk(&egui::Context::default(), &[ids[0]]);

    assert!(app.asset(ids[0]).is_none(), "frame removed from catalog");
    assert!(app.asset(ids[1]).is_some(), "other frame kept");
    assert!(
        file.exists(),
        "shared file preserved while a frame still references it"
    );
    assert!(app.status.contains("Removed 1"));
}

#[test]
fn context_menu_targets_the_selection_or_just_the_clicked_photo() {
    // `app_with_photos` starts the app in Develop, so this already
    // exercises `context_menu_targets` the way the filmstrip's right-click
    // calls it (#322); `thumb_context_menu` is the one call site both the
    // Library grid and the Develop filmstrip share, so a single test on
    // the module-agnostic resolver here covers both menus.
    let (mut app, ids) = app_with_photos(3);
    assert_eq!(app.session.module(), Module::Develop);
    // Right-clicking a tile that's part of the selection targets all of it.
    app.session.select(vec![ids[0], ids[1]]);
    assert_eq!(app.context_menu_targets(ids[0]), vec![ids[0], ids[1]]);
    // Right-clicking a tile outside the selection targets only that tile
    // and leaves the existing selection untouched.
    assert_eq!(app.context_menu_targets(ids[2]), vec![ids[2]]);
    assert_eq!(app.session.selection(), &[ids[0], ids[1]]);
}

#[test]
fn right_click_delete_opens_the_shared_prompt_from_library_or_develop() {
    // #322: the filmstrip's right-click Delete needs the same guard the
    // Library grid's already relies on to work from Develop too, without
    // widening the separate File-menu / Delete-key entry point.
    let (mut app, ids) = app_with_photos(2);
    assert_eq!(app.session.module(), Module::Develop);
    app.open_delete_prompt();
    assert!(
        app.overlays.delete_prompt.is_none(),
        "selection-based File/key delete stays Library-only"
    );
    app.open_delete_prompt_for(vec![ids[0], ids[1]]);
    assert_eq!(
        app.overlays.delete_prompt.as_ref().map(|p| p.ids.clone()),
        Some(vec![ids[0], ids[1]]),
        "opens from Develop, targeting exactly the ids passed in"
    );

    // A second call while the prompt is already open is a no-op, so a
    // stray menu invocation can't spawn a second destructive prompt.
    app.open_delete_prompt_for(vec![ids[0]]);
    assert_eq!(
        app.overlays.delete_prompt.as_ref().map(|p| p.ids.clone()),
        Some(vec![ids[0], ids[1]]),
        "already-open guard leaves the first prompt untouched"
    );

    app.overlays.delete_prompt = None;
    app.session.enter_module(Module::Library);
    app.open_delete_prompt_for(vec![ids[0], ids[1]]);
    assert_eq!(
        app.overlays.delete_prompt.as_ref().map(|p| p.ids.clone()),
        Some(vec![ids[0], ids[1]]),
        "still opens from Library, the same confirmation the keybinding uses"
    );
}

/// #322: deleting the active photo from Develop must leave `active_id`
/// and the filmstrip's selection pointed at a surviving photo rather than
/// a dangling id — mirrors what Library-triggered delete already does
/// via the shared `fixup_selection_after_delete`.
#[test]
fn delete_from_develop_repoints_the_active_photo_to_a_survivor() {
    let (mut app, ids) = app_with_photos(3);
    assert_eq!(app.session.active_id(), Some(ids[0]));

    app.session.select(vec![ids[0]]);
    app.remove_from_catalog(&[ids[0]]);

    let active = app.session.active_id().expect("a survivor becomes active");
    assert!(active == ids[1] || active == ids[2]);
    assert!(app.asset(active).is_some());
    assert!(app.overlays.delete_prompt.is_none());
}

/// #322: deleting every photo from Develop must clear the active photo
/// rather than leave a dangling id — `develop_view` falls back to Library
/// when `active_id()` is `None`.
#[test]
fn delete_from_develop_clears_active_id_when_nothing_survives() {
    let (mut app, ids) = app_with_photos(1);
    app.session.select(vec![ids[0]]);
    app.remove_from_catalog(&[ids[0]]);

    assert_eq!(app.session.active_id(), None);
    assert!(app.session.selection().is_empty());
}

#[test]
fn copy_to_folder_suffixes_collisions_and_skips_unreachable() {
    use std::io::Write;
    let src_a = tempfile::tempdir().unwrap();
    let src_b = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();

    let write_img = |dir: &std::path::Path| {
        let p = dir.join("IMG.arw");
        std::fs::File::create(&p)
            .unwrap()
            .write_all(b"raw")
            .unwrap();
        p
    };
    // Two real files sharing a filename from different folders, plus one
    // asset on an unreachable path (fake_asset_n's /photos/*.arw never
    // exists — stands in for an unplugged external drive).
    let sources = [
        Some(write_img(src_a.path())),
        Some(write_img(src_b.path())),
        None,
    ];

    let cat = Catalog::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for (i, src) in sources.into_iter().enumerate() {
        let mut a = fake_asset_n(i);
        if let Some(p) = src {
            a.path = p;
            a.filename = "IMG.arw".into();
        }
        ids.push(cat.insert_asset(&a).unwrap());
    }
    let mut app = RpeApp::new(cat);

    app.copy_assets_to_folder(&ids, dest.path());
    while app.overlays.copy.is_busy() {
        crate::copy_flow::pump(&mut app);
        std::thread::yield_now();
    }

    // Both real files land, the collision suffixed so neither overwrites.
    assert!(dest.path().join("IMG.arw").is_file());
    assert!(dest.path().join("IMG-1.arw").is_file());
    // The unreachable source is skipped, never dropped silently.
    assert!(
        app.status.contains("could not copy"),
        "status was: {}",
        app.status
    );
}

#[test]
fn preview_wheel_navigation_uses_one_step_per_line_wheel_event() {
    assert_eq!(wheel_step_from_lines(-3.0), 1);
    assert_eq!(wheel_step_from_lines(3.0), -1);
    assert_eq!(wheel_step_from_lines(0.0), 0);
}

#[test]
fn point_wheel_steps_accumulate_until_a_photo_boundary() {
    let mut points = 60.0;
    assert_eq!(consume_point_wheel_steps(&mut points), 0);
    assert_eq!(points, 60.0);

    points += 60.0;
    assert_eq!(consume_point_wheel_steps(&mut points), 1);
    assert_eq!(points, 0.0);

    points = -240.0;
    assert_eq!(consume_point_wheel_steps(&mut points), -2);
    assert_eq!(points, 0.0);
}

#[test]
fn asset_preview_full_size_respects_orientation() {
    let (app, ids) = app_with_photos(1);
    let mut asset = app.asset(ids[0]).unwrap().clone();
    asset.metadata.width = 6000;
    asset.metadata.height = 4000;
    asset.metadata.orientation = rpe_core::Orientation::Rotate90;
    assert_eq!(asset_preview_full_size(&asset), egui::vec2(4000.0, 6000.0));
}

#[test]
fn asset_preview_full_size_prefers_crop_and_active_area() {
    let (app, ids) = app_with_photos(1);
    let mut asset = app.asset(ids[0]).unwrap().clone();
    asset.metadata.width = 6048;
    asset.metadata.height = 4024;
    asset.metadata.active_area = Some([12, 8, 6024, 4008]);
    assert_eq!(asset_preview_full_size(&asset), egui::vec2(6024.0, 4008.0));
    asset.metadata.crop_area = Some([1024, 672, 4000, 2680]);
    asset.metadata.orientation = rpe_core::Orientation::Rotate90;
    assert_eq!(asset_preview_full_size(&asset), egui::vec2(2680.0, 4000.0));
}
#[test]
fn navigation_walks_library_order_and_stops_at_the_ends() {
    let (mut app, ids) = app_with_photos(3);

    app.navigate(1);
    assert_eq!(app.session.active_id(), Some(ids[1]));
    app.navigate(1);
    assert_eq!(app.session.active_id(), Some(ids[2]));
    app.navigate(1); // last photo: stay put, don't wrap
    assert_eq!(app.session.active_id(), Some(ids[2]));

    app.navigate(-1);
    app.navigate(-1);
    assert_eq!(app.session.active_id(), Some(ids[0]));
    app.navigate(-1); // first photo: stay put
    assert_eq!(app.session.active_id(), Some(ids[0]));
}

#[test]
fn folder_filter_limits_visible_assets_and_navigation() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut bird0 = fake_asset_n(0);
    bird0.path = "/library/birds/0.arw".into();
    let id0 = cat.insert_asset(&bird0).unwrap();
    let mut mammal = fake_asset_n(1);
    mammal.path = "/library/mammals/1.arw".into();
    let id1 = cat.insert_asset(&mammal).unwrap();
    let mut bird2 = fake_asset_n(2);
    bird2.path = "/library/birds/2.arw".into();
    let id2 = cat.insert_asset(&bird2).unwrap();

    let mut app = RpeApp::new(cat);
    app.session.set_active(id1);
    app.session.enter_module(Module::Develop);
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/birds",
    ))));

    assert_eq!(app.visible_asset_ids(), vec![id0, id2]);
    assert_eq!(app.session.active_id(), Some(id0));
    app.navigate(1);
    assert_eq!(app.session.active_id(), Some(id2));
    app.navigate(1);
    assert_eq!(app.session.active_id(), Some(id2));
    app.navigate(-1);
    assert_eq!(app.session.active_id(), Some(id0));
}

#[test]
fn import_row_label_formats_datetime_folder_and_count() {
    let info = |source: Option<&str>| ImportInfo {
        id: 1,
        started_at: "2026-06-13T08:05:25+00:00".to_string(),
        source: source.map(str::to_string),
        asset_count: 3,
    };
    assert_eq!(
        import_row_label(&info(Some("/cards/2026-trip"))),
        "2026-06-13 08:05 — 2026-trip (3)"
    );
    // No source recorded: the "— <folder>" part is omitted entirely.
    assert_eq!(import_row_label(&info(None)), "2026-06-13 08:05 (3)");
    // A root path has no `file_name()`: fall back to the full string.
    assert_eq!(
        import_row_label(&info(Some("/"))),
        "2026-06-13 08:05 — / (3)"
    );
}

#[test]
fn import_filter_limits_visible_assets_to_one_import() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked = cat.begin_import(None).unwrap();
    let other = cat.begin_import(None).unwrap();

    let mut a = fake_asset_n(0);
    a.import_id = Some(tracked);
    let id0 = cat.insert_asset(&a).unwrap();
    let mut b = fake_asset_n(1);
    b.import_id = Some(other);
    cat.insert_asset(&b).unwrap();
    let mut c = fake_asset_n(2);
    c.import_id = Some(tracked);
    let id2 = cat.insert_asset(&c).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_library_filter(Some(LibraryFilter::Import(
        rpe_catalog::ImportFilter::Known(tracked),
    )));
    assert_eq!(app.visible_asset_ids(), vec![id0, id2]);
}

#[test]
fn untracked_filter_shows_only_assets_with_no_import_event() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked = cat.begin_import(None).unwrap();

    let mut a = fake_asset_n(0);
    a.import_id = Some(tracked);
    cat.insert_asset(&a).unwrap();
    let untracked_asset = fake_asset_n(1); // import_id: None
    let id1 = cat.insert_asset(&untracked_asset).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_library_filter(Some(LibraryFilter::Import(
        rpe_catalog::ImportFilter::Untracked,
    )));
    assert_eq!(app.visible_asset_ids(), vec![id1]);
}

#[test]
fn import_and_folder_filters_are_mutually_exclusive() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked = cat.begin_import(None).unwrap();
    let mut a = fake_asset_n(0);
    a.path = "/library/birds/0.arw".into();
    a.import_id = Some(tracked);
    let id0 = cat.insert_asset(&a).unwrap();
    let mut b = fake_asset_n(1);
    b.path = "/library/mammals/1.arw".into();
    let id1 = cat.insert_asset(&b).unwrap();

    let mut app = RpeApp::new(cat);

    // A folder filter, then an import filter: the import filter replaces
    // it outright — a single `library_filter` slot, not two independent
    // toggles.
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/mammals",
    ))));
    assert_eq!(app.visible_asset_ids(), vec![id1]);
    app.set_library_filter(Some(LibraryFilter::Import(
        rpe_catalog::ImportFilter::Known(tracked),
    )));
    assert_eq!(app.visible_asset_ids(), vec![id0]);

    // And the reverse: an import filter replaced by a folder filter.
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/mammals",
    ))));
    assert_eq!(app.visible_asset_ids(), vec![id1]);

    // "All Photos" clears either.
    app.set_library_filter(None);
    assert_eq!(app.visible_asset_ids(), vec![id0, id1]);
}

#[test]
fn import_filter_selection_fixup_repoints_active_asset_outside_the_filter() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked = cat.begin_import(None).unwrap();
    let mut a = fake_asset_n(0);
    a.import_id = Some(tracked);
    let id0 = cat.insert_asset(&a).unwrap();
    let untracked_asset = fake_asset_n(1);
    let id1 = cat.insert_asset(&untracked_asset).unwrap();

    let mut app = RpeApp::new(cat);
    app.session.set_active(id1);
    app.set_library_filter(Some(LibraryFilter::Import(
        rpe_catalog::ImportFilter::Known(tracked),
    )));
    // The active asset (id1) is outside the new filter, so selection
    // fixes up to the first visible asset — mirrors the folder-filter
    // fixup this generalizes.
    assert_eq!(app.session.active_id(), Some(id0));
}

// #528: exports never damage a file the user did not agree to replace.

const JPEG: ExportFormat = ExportFormat::Jpeg { quality: 90 };

/// Two catalogued DNGs and a third whose original is missing.
fn export_batch(dir: &Path) -> (RpeApp, Vec<AssetId>) {
    let cat = Catalog::open_in_memory().unwrap();
    let ids = ["one", "gone", "two"]
        .iter()
        .enumerate()
        .map(|(n, name)| {
            let path = dir.join(format!("{name}.dng"));
            if *name != "gone" {
                std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
            }
            let mut asset = fake_asset_n(n);
            asset.path = path;
            asset.filename = format!("{name}.dng");
            cat.insert_asset(&asset).unwrap()
        })
        .collect();
    (RpeApp::new(cat), ids)
}

fn run(app: &mut RpeApp, jobs: Vec<ExportJob>) -> ExportOutcome {
    let gate = develop_preview::denoise_gate(app.preview_state.preview());
    let exporter = &mut app.export_flow.exporter;
    exporter.start(&egui::Context::default(), jobs, JPEG, None, gate);
    exporter.wait_for_test()
}

#[test]
fn a_cancelled_destination_picker_exports_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (app, ids) = export_batch(dir.path());
    assert!(app.export_jobs(&ids, JPEG, |_| None).is_empty());
    assert!(app.export_jobs(&ids[..1], JPEG, |_| None).is_empty());
}

#[test]
fn a_batch_keeps_files_that_appear_during_the_export_and_reports_each_failure() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let (mut app, ids) = export_batch(dir.path());
    let jobs = app.export_jobs(&ids, JPEG, |_| Some(out.path().to_owned()));
    assert_eq!(jobs.len(), 3);
    assert!(jobs.iter().all(|job| !job.replace));
    // Appears after the names were chosen.
    std::fs::write(out.path().join("one.jpg"), b"someone else's").unwrap();

    let outcome = run(&mut app, jobs);

    assert_eq!(
        std::fs::read(out.path().join("one.jpg")).unwrap(),
        b"someone else's"
    );
    assert_eq!(
        outcome.exported,
        [out.path().join("one-1.jpg"), out.path().join("two.jpg")]
    );
    assert_eq!(outcome.failed.len(), 1, "{:?}", outcome.failed);
    assert!(!out.path().join("gone.jpg").exists());
    for written in &outcome.exported {
        let image = image::open(written).unwrap();
        assert_eq!((image.width(), image.height()), (32, 16));
    }
}

#[test]
fn a_confirmed_replacement_overwrites_only_the_chosen_file() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ids) = export_batch(dir.path());
    let dest = dir.path().join("chosen.jpg");
    std::fs::write(&dest, b"previous export").unwrap();
    let jobs = app.export_jobs(&ids[..1], JPEG, |_| Some(dest.clone()));
    assert!(jobs[0].replace);
    let outcome = run(&mut app, jobs);
    assert_eq!(outcome.exported, std::slice::from_ref(&dest));
    assert!(image::open(&dest).is_ok());
}

#[test]
fn no_export_writes_over_an_original() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ids) = export_batch(dir.path());
    let original = std::fs::read(dir.path().join("two.dng")).unwrap();
    for name in ["one.dng", "two.dng", "gone.dng"] {
        let dest = dir.path().join(name);
        let jobs = app.export_jobs(&ids[..1], JPEG, |_| Some(dest.clone()));
        let outcome = run(&mut app, jobs);
        assert!(outcome.exported.is_empty(), "{name}");
        assert!(outcome.failed[0].1.contains("original photo"), "{name}");
    }
    for name in ["one.dng", "two.dng"] {
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), original);
    }
    assert!(!dir.path().join("gone.dng").exists());
}

/// A disk that fills up after the first bytes.
fn disk_full(file: &mut std::fs::File) -> std::io::Result<()> {
    std::io::Write::write_all(file, b"half")?;
    Err(std::io::ErrorKind::StorageFull.into())
}

#[test]
fn a_partial_write_leaves_no_new_file_and_keeps_the_previous_one() {
    let dir = tempfile::tempdir().unwrap();
    let new = dir.path().join("new.jpg");
    let old = dir.path().join("old.jpg");
    std::fs::write(&old, b"previous export").unwrap();
    for (dest, replace) in [(&new, false), (&old, true), (&old, false)] {
        // While the bytes are going out, the export's name holds nothing new, so
        // a crash at this point cannot leave a partial file under it.
        let half_written = |file: &mut std::fs::File| {
            let result = disk_full(file);
            assert!(!new.exists());
            assert_eq!(std::fs::read(&old).unwrap(), b"previous export");
            result
        };
        let error = export_publish::publish(dest, replace, &half_written).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
    }
    assert_eq!(std::fs::read(&old).unwrap(), b"previous export");
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["old.jpg"]);
}

#[test]
fn a_hidden_photo_is_still_protected_from_a_confirmed_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, ids) = export_batch(dir.path());
    let original = dir.path().join("two.dng");
    let before = std::fs::read(&original).unwrap();
    // What removing a folder from the catalog does.
    app.session.catalog.hide_assets(&ids[2..]).unwrap();
    app.reload_assets();
    assert!(app.asset(ids[2]).is_none());

    let jobs = app.export_jobs(&ids[..1], JPEG, |_| Some(original.clone()));
    assert!(jobs[0].replace);
    let outcome = run(&mut app, jobs);

    assert!(outcome.exported.is_empty());
    assert!(outcome.failed[0].1.contains("original photo"));
    assert_eq!(std::fs::read(&original).unwrap(), before);
}

#[test]
fn checking_a_destination_looks_up_only_originals_that_could_be_it() {
    let mut paths: Vec<PathBuf> = (0..5000)
        .map(|n| PathBuf::from(format!("/photos/{n}.dng")))
        .collect();
    paths.extend(["/a/Same.dng", "/b/same.DNG"].map(PathBuf::from));
    let originals = export_publish::Originals::new(paths.iter().map(PathBuf::as_path));
    let lookups = std::cell::Cell::new(0);
    let resolve = |path: &Path| {
        lookups.set(lookups.get() + 1);
        Some(path.to_owned())
    };
    let check = |dest: &str, replace| {
        lookups.set(0);
        let found = originals.contains(Path::new(dest), replace, &resolve);
        (found, lookups.get())
    };

    // A new export cannot overwrite, so nothing is read from disk.
    assert_eq!(check("/out/1.jpg", false), (false, 0));
    assert_eq!(check("/PHOTOS/1.dng", false), (true, 0));
    // A replacement resolves the destination once, then only its namesakes.
    assert_eq!(check("/out/1.jpg", true), (false, 1));
    assert_eq!(check("/out/same.dng", true), (false, 3));
}
