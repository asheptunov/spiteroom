//! Renaming real files through both interfaces.
use super::*;
use crate::{smoke_helpers::fake_asset, v2, v2_glass::Side};
use egui_kittest::{kittest::Queryable, Harness};
use rpe_catalog::{file_ops::FileIdentity, Module};
use std::{fs, path::PathBuf};

struct Photos {
    dir: tempfile::TempDir,
    id: AssetId,
}

impl Photos {
    /// One photo with a sidecar, in a catalog on disk.
    fn new() -> (Self, RpeApp) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.arw");
        fs::write(&path, "photo").unwrap();
        fs::write(dir.path().join("a.xmp"), "edits").unwrap();
        let catalog = Catalog::open(dir.path().join("t.rpedb")).unwrap();
        let mut asset = fake_asset();
        let identity = FileIdentity::read_with_hash(&path).unwrap();
        asset.content_hash = identity.sha256().unwrap().into();
        asset.file_size = identity.size();
        asset.path = path;
        let id = catalog.insert_asset(&asset).unwrap();
        let mut app = RpeApp::new(catalog);
        app.session.enter_module(Module::Library);
        app.session.select_single(id);
        (Self { dir, id }, app)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn assert_named(&self, app: &RpeApp, stem: &str) {
        let photo = self.path(&format!("{stem}.arw"));
        assert_eq!(fs::read_to_string(&photo).unwrap(), "photo");
        let sidecar = self.path(&format!("{stem}.xmp"));
        assert_eq!(fs::read_to_string(sidecar).unwrap(), "edits");
        let asset = app.asset(self.id).unwrap();
        assert_eq!(asset.path, photo);
        assert_eq!(asset.filename, format!("{stem}.arw"));
    }
}

/// The photo menu, the dialogs and, in the Preview, the workspace header.
fn harness(app: RpeApp, gallery: bool) -> Harness<'static, RpeApp> {
    let mut harness = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            v2::enable(&ctx, gallery);
            pump(app);
            if gallery {
                v2::workspace(app, ui);
            } else if let Some(id) = app.session.active_id() {
                app.thumb_context_menu(ui, id);
            }
            crate::ui_rename::show(app, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1000., 700.));
    steps(&mut harness);
    harness
}

fn steps(harness: &mut Harness<'static, RpeApp>) {
    for _ in 0..4 {
        harness.step();
    }
}

/// Wait for the worker. Each round gives it the processor.
fn settle(app: &mut RpeApp) {
    while app.overlays.rename.is_busy() {
        pump(app);
        std::thread::yield_now();
    }
}

fn click(harness: &mut Harness<'static, RpeApp>, label: &str) {
    harness.get_by_label(label).click();
    steps(harness);
    settle(harness.state_mut());
    steps(harness);
}

fn type_name(harness: &mut Harness<'static, RpeApp>, text: &str) {
    // The whole name is selected, so typing replaces it.
    harness.event(egui::Event::Text(text.into()));
    steps(harness);
}

#[test]
fn classic_renames_from_the_photo_menu_and_undoes() {
    let (photos, app) = Photos::new();
    let mut harness = harness(app, false);
    click(&mut harness, "Rename photo…");
    harness.get_by_label("Current name: a.arw");
    type_name(&mut harness, "Beach");
    harness.get_by_label("New name");
    click(&mut harness, "Rename");
    photos.assert_named(harness.state(), "Beach");
    assert_eq!(harness.state().status, "Renamed to Beach.arw.");
    assert!(!harness.state().overlays.rename.is_open());

    let app = harness.state_mut();
    v2_library::gallery_action(app, Side::Undo);
    settle(app);
    photos.assert_named(app, "a");
    v2_library::gallery_action(app, Side::Redo);
    settle(app);
    photos.assert_named(app, "Beach");
    v2_library::gallery_action(app, Side::Undo);
    settle(app);
    photos.assert_named(app, "a");
}

#[test]
fn enter_submits_the_dialog_and_escape_closes_it() {
    let (photos, app) = Photos::new();
    let mut harness = harness(app, false);
    click(&mut harness, "Rename photo…");
    type_name(&mut harness, "Beach");
    harness.key_press(egui::Key::Escape);
    steps(&mut harness);
    assert!(!harness.state().overlays.rename.is_open());
    photos.assert_named(harness.state(), "a");
    click(&mut harness, "Rename photo…");
    type_name(&mut harness, "Beach");
    harness.key_press(egui::Key::Enter);
    steps(&mut harness);
    settle(harness.state_mut());
    photos.assert_named(harness.state(), "Beach");
}

#[test]
fn preview_renames_in_the_header_and_explains_a_failure() {
    let (photos, mut app) = Photos::new();
    fs::write(photos.path("taken.arw"), "another photo").unwrap();
    let id = photos.id;
    app.status.clear();
    let mut harness = harness(app, true);
    let ctx = harness.ctx.clone();
    begin(harness.state_mut(), &ctx, id);
    steps(&mut harness);
    type_name(&mut harness, "taken");
    click(&mut harness, "Save filename");
    let problem = "taken.arw already exists in this folder.";
    harness.get_by_label(problem);
    photos.assert_named(harness.state(), "a");
    // The dialog keeps the rejected name selected.
    type_name(&mut harness, "Beach");
    click(&mut harness, "Rename");
    photos.assert_named(harness.state(), "Beach");
    assert_eq!(
        fs::read_to_string(photos.path("taken.arw")).unwrap(),
        "another photo"
    );
}

#[test]
fn an_invalid_name_is_explained_at_once() {
    let (photos, app) = Photos::new();
    let mut harness = harness(app, false);
    click(&mut harness, "Rename photo…");
    type_name(&mut harness, "a/b");
    click(&mut harness, "Rename");
    harness.get_by_label(&Problem::InvalidName.to_string());
    photos.assert_named(harness.state(), "a");
}

#[test]
fn a_photo_changed_since_import_is_renamed_only_after_a_second_choice() {
    let (photos, app) = Photos::new();
    fs::write(photos.path("a.arw"), "changed").unwrap();
    let mut harness = harness(app, false);
    click(&mut harness, "Rename photo…");
    assert!(harness.query_by_label("Rename anyway").is_none());
    type_name(&mut harness, "Beach");
    click(&mut harness, "Rename");
    harness.get_by_label("a.arw changed since import. It may be a different photo.");
    assert!(photos.path("a.arw").exists());
    click(&mut harness, "Rename anyway");
    assert_eq!(
        fs::read_to_string(photos.path("Beach.arw")).unwrap(),
        "changed"
    );
}

#[test]
fn undo_that_cannot_work_is_explained_and_dropped() {
    let (photos, mut app) = Photos::new();
    submit(&mut app, &photos.path("a.arw"), "Beach", Options::default()).unwrap();
    settle(&mut app);
    fs::write(photos.path("a.arw"), "new photo").unwrap();
    v2_library::gallery_action(&mut app, Side::Undo);
    settle(&mut app);
    assert_eq!(
        app.status,
        "Could not undo. a.arw already exists in this folder."
    );
    photos.assert_named(&app, "Beach");
    assert!(!v2_library::gallery_actions(&app)[0]);
}

#[test]
fn an_unfinished_rename_is_shown_with_its_files_and_can_be_dropped() {
    let (photos, app) = Photos::new();
    let records = rename::journal_dir(&photos.path("t.rpedb"));
    drop(app);
    fs::create_dir(&records).unwrap();
    fs::write(records.join("1.json"), "damaged").unwrap();
    let (catalog, report) = Catalog::open_with_report(photos.path("t.rpedb")).unwrap();
    let app = RpeApp::new_with_report(catalog, report);
    let mut harness = harness(app, false);
    harness.get_by_label("Unfinished rename");
    click(&mut harness, "Try again");
    harness.get_by_label("Unfinished rename");
    click(&mut harness, "Stop trying");
    assert!(!harness.state().overlays.rename.is_open());
    assert!(!records.join("1.json").exists());
}

#[test]
fn progress_waits_before_showing_and_cancel_reaches_the_worker() {
    let (_photos, mut app) = Photos::new();
    let (events, receiver) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    app.overlays.rename.running = Some(Running {
        events: receiver,
        cancel: stop.clone(),
        progress: None,
        since: None,
        kind: Kind::Rename { text: "x".into() },
    });
    assert!(report(Progress { done: 2, total: 5 }, &stop, &events));
    pump(&mut app);
    let flow = &mut app.overlays.rename;
    assert_eq!(flow.progress(10.), None);
    assert_eq!(flow.progress(10.5), Some((2, 5)));
    flow.cancel();
    assert!(!report(Progress { done: 3, total: 5 }, &stop, &events));
    // Another job has to wait.
    retry(&mut app);
    assert_eq!(app.status, "Wait for the current rename to finish.");
    drop(events);
    pump(&mut app);
    assert!(app.status.contains("stopped unexpectedly"));
    assert!(!app.overlays.rename.is_busy());
}

#[test]
fn recovery_is_summarized_after_other_startup_messages() {
    let (photos, mut app) = Photos::new();
    app.status = "Created a new catalog.".into();
    let pair = (photos.path("a.arw"), photos.path("b.arw"));
    recovered(
        &mut app,
        Recovery {
            finished: vec![pair.clone(), pair.clone()],
            undone: vec![pair],
            lost: vec![photos.path("a.xmp")],
            pending: Vec::new(),
        },
    );
    assert_eq!(
        app.status,
        "Created a new catalog. Finished an interrupted rename of 2 files. \
         Undid an interrupted rename of 1 file. \
         a.xmp was replaced or removed before the rename finished."
    );
}

#[test]
fn preview_uses_the_dialog_without_room_and_for_a_rejected_name() {
    let (photos, app) = Photos::new();
    let mut harness = harness(app, true);
    let ctx = harness.ctx.clone();
    begin(harness.state_mut(), &ctx, photos.id);
    steps(&mut harness);
    assert!(!harness.state().overlays.rename.is_open());
    type_name(&mut harness, "a/b");
    click(&mut harness, "Save filename");
    harness.get_by_label(&Problem::InvalidName.to_string());
    click(&mut harness, "Cancel");

    harness.set_size(egui::vec2(460., 280.));
    begin(harness.state_mut(), &ctx, photos.id);
    steps(&mut harness);
    assert!(harness.query_by_label("Save filename").is_none());
    type_name(&mut harness, "Beach");
    click(&mut harness, "Rename");
    photos.assert_named(harness.state(), "Beach");
}

/// Sizes are what a 1000 x 700 or 520 x 420 window leaves on a 150% display, at
/// 100% and 200% interface size.
#[test]
fn dialog_buttons_stay_in_a_small_window_with_long_names() {
    let long = ["a very long photo name"; 6].join(" ");
    for gallery in [false, true] {
        for size in [[652., 429.], [332., 243.], [326., 215.]] {
            let context = format!("{gallery} {size:?}");
            let (photos, mut app) = Photos::new();
            let pending = |n: usize| Pending {
                id: format!("{n}.json"),
                files: vec![(
                    photos.path(&format!("{long}{n}.arw")),
                    photos.path(&format!("new {long}{n}.arw")),
                )],
                problem: Problem::Unreachable(format!("{long}{n}.arw")),
            };
            app.overlays.rename.pending = (0..20).map(pending).collect();
            let mut harness = harness(app, gallery);
            harness.set_size(size.into());
            steps(&mut harness);
            let window = harness.ctx.content_rect();
            let check = |harness: &Harness<'static, RpeApp>, labels: &[&str]| {
                for label in labels {
                    let rect = harness.get_by_label(label).rect();
                    assert!(window.contains_rect(rect), "{context}: {label} {rect:?}");
                }
            };
            check(&harness, &["Try again", "Stop trying", "Close"]);

            let flow = &mut harness.state_mut().overlays.rename;
            flow.pending.clear();
            let taken = Problem::NameTaken(format!("{long}.arw"));
            flow.explain(
                &photos.path(&format!("{long}.arw")),
                long.clone(),
                Some(taken),
            );
            steps(&mut harness);
            check(&harness, &["Rename", "Cancel", "Close"]);
            let reason = "a very long photo…ong photo name.arw already exists in this folder.";
            harness.get_by_label(reason);
        }
    }
}

/// Keeps a background job from finishing until the test drops the sender.
fn hold() -> (Sender<()>, impl Fn() + Send + Sync) {
    let (go, wait) = mpsc::channel();
    let wait = std::sync::Mutex::new(wait);
    let blocked = move || {
        let _ = wait.lock().unwrap().recv();
    };
    (go, blocked)
}

/// A photo renamed from a to Beach, so that there is something to undo.
fn renamed_once() -> (Photos, RpeApp) {
    let (photos, mut app) = Photos::new();
    submit(&mut app, &photos.path("a.arw"), "Beach", Options::default()).unwrap();
    settle(&mut app);
    (photos, app)
}

/// Neither a new rename, an undo nor a retry can start, and nothing is lost.
fn assert_rename_refused(photos: &Photos, app: RpeApp, reason: &str) -> Harness<'static, RpeApp> {
    let mut harness = harness(app, false);
    click(&mut harness, "Rename photo…");
    type_name(&mut harness, "Other");
    click(&mut harness, "Rename");
    harness.get_by_label(reason);
    click(&mut harness, "Cancel");
    photos.assert_named(harness.state(), "Beach");

    let app = harness.state_mut();
    app.status.clear();
    v2_library::gallery_action(app, Side::Undo);
    assert_eq!(app.status, reason);
    assert!(!app.overlays.rename.is_busy());
    photos.assert_named(app, "Beach");
    assert!(v2_library::gallery_actions(app)[0], "the undo step is kept");

    let pending = Pending {
        id: "1.json".into(),
        files: vec![(photos.path("a.arw"), photos.path("b.arw"))],
        problem: Problem::Unreachable("a.arw".into()),
    };
    app.overlays.rename.pending.push(pending);
    steps(&mut harness);
    harness.get_by_label(reason);
    click(&mut harness, "Try again");
    let app = harness.state_mut();
    retry(app);
    assert_eq!(app.status, reason);
    assert_eq!(app.overlays.rename.pending.len(), 1);
    app.overlays.rename.pending.clear();
    harness
}

#[test]
fn a_photo_is_not_renamed_while_it_is_copied() {
    let (photos, mut app) = renamed_once();
    let out = photos.path("out");
    fs::create_dir(&out).unwrap();
    let (go, wait) = hold();
    app.overlays.copy.open = Arc::new(move |path| {
        wait();
        rpe_catalog::Source::open(path)
    });
    app.copy_assets_to_folder(&[photos.id], &out);
    let reason = "Photos are still copying to a folder. Wait for the copy to finish or cancel it, then try again.";
    let mut harness = assert_rename_refused(&photos, app, reason);
    let app = harness.state_mut();

    drop(go);
    while app.overlays.copy.is_busy() {
        crate::copy_flow::pump(app);
        std::thread::yield_now();
    }
    assert_eq!(fs::read_to_string(out.join("Beach.arw")).unwrap(), "photo");
    v2_library::gallery_action(app, Side::Undo);
    settle(app);
    photos.assert_named(app, "a");
}

/// A Trash that waits for the test and then only renames the file.
fn slow_trash(app: &mut RpeApp) -> Sender<()> {
    let (go, wait) = hold();
    app.overlays.trash.send = Arc::new(move |path| {
        wait();
        fs::rename(path, path.with_extension("trashed")).map_err(|e| e.to_string())
    });
    go
}

fn still_moving() -> String {
    let trash = crate::originals_flow::TRASH;
    format!("Files are still moving to the {trash}. Try again when that is done.")
}

#[test]
fn a_photo_is_not_renamed_while_it_is_deleted() {
    let (photos, mut app) = renamed_once();
    let go = slow_trash(&mut app);
    app.delete_from_disk(&egui::Context::default(), &[photos.id]);
    let mut harness = assert_rename_refused(&photos, app, &still_moving());
    let app = harness.state_mut();
    drop(go);
    while app.overlays.deletion.is_busy() {
        app.pump_deletion();
        std::thread::yield_now();
    }
    assert!(app.asset(photos.id).is_none());
    assert!(photos.path("Beach.trashed").exists());
}

#[test]
fn a_photo_is_not_renamed_during_burst_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, burst, _) = crate::originals_flow::tests::offered(dir.path());
    let go = slow_trash(&mut app);
    let (catalog, trash) = (&app.session.catalog, app.overlays.trash.clone());
    let ctx = egui::Context::default();
    app.overlays.bursts.accept(catalog, &ctx, trash);
    let frame = dir.path().join("burst_0.dng");
    let refused = submit(&mut app, &frame, "Beach", Options::default());
    assert_eq!(refused.unwrap_err().to_string(), still_moving());
    drop(go);
    while app.overlays.bursts.poll().is_none() {
        std::thread::yield_now();
    }
    assert!(!burst.exists() && frame.exists());
}

/// A rename whose worker waits for the test.
fn slow_rename(app: &mut RpeApp) -> Sender<()> {
    let (go, wait) = hold();
    let work = move |_: &Catalog, _: &AtomicBool, events: &Sender<Event>| {
        wait();
        let _ = events.send(Event::Retried(Recovery::default()));
    };
    start(app, Kind::Retry, Box::new(work)).unwrap();
    go
}

#[test]
fn photos_are_not_copied_or_deleted_during_a_rename() {
    let (photos, mut app) = Photos::new();
    let out = photos.path("out");
    fs::create_dir(&out).unwrap();
    let trash = slow_trash(&mut app);
    drop(trash);
    let go = slow_rename(&mut app);
    let ctx = egui::Context::default();

    app.copy_assets_to_folder(&[photos.id], &out);
    assert_eq!(app.status, BUSY);
    assert!(!app.overlays.copy.is_busy());
    app.status.clear();
    app.delete_from_disk(&ctx, &[photos.id]);
    assert_eq!(app.status, BUSY);
    assert!(!app.overlays.moving_originals());
    photos.assert_named(&app, "a");

    drop(go);
    settle(&mut app);
    app.delete_from_disk(&ctx, &[photos.id]);
    assert!(app.overlays.deletion.is_busy());
    while app.overlays.deletion.is_busy() {
        app.pump_deletion();
        std::thread::yield_now();
    }
    assert!(photos.path("a.trashed").exists());
}

#[test]
fn burst_cleanup_is_not_offered_during_a_rename() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, burst, _) = crate::originals_flow::tests::offered(dir.path());
    // The catalog of this app is in memory, where a rename runs at once.
    let (events, receiver) = mpsc::channel();
    app.overlays.rename.running = Some(Running {
        events: receiver,
        cancel: Arc::default(),
        progress: None,
        since: None,
        kind: Kind::Retry,
    });
    let mut harness = Harness::new_ui_state(
        |ui, app: &mut RpeApp| crate::ui_originals::bursts(app, ui.ctx()),
        app,
    );
    steps(&mut harness);
    assert!(harness.query_by_label("Keep originals").is_none());
    events.send(Event::Retried(Recovery::default())).unwrap();
    settle(harness.state_mut());
    steps(&mut harness);
    harness.get_by_label("Keep originals");
    assert!(burst.exists());
}

/// Exports decode each photo at the path they were given when they started.
#[test]
fn a_photo_is_not_renamed_while_it_is_exported() {
    let (photos, mut app) = renamed_once();
    let (exporter, done) = crate::export::hand_driven();
    app.export_flow.exporter = exporter;
    let reason = "Photos are still exporting. Try again when that is done.";
    let mut harness = assert_rename_refused(&photos, app, reason);
    let app = harness.state_mut();
    drop(done);
    assert!(app.export_flow.exporter.poll().is_some());
    v2_library::gallery_action(app, Side::Undo);
    settle(app);
    photos.assert_named(app, "a");
}

/// An import may add frames at a path where the library held the photo when the
/// import started.
#[test]
fn a_photo_is_not_renamed_during_an_import() {
    let (photos, mut app) = renamed_once();
    let (importer, done, _) = crate::import::hand_driven(1);
    app.import_flow.importer = importer;
    let reason =
        "Photos are still importing. Wait for the import to finish or cancel it, then try again.";
    let mut harness = assert_rename_refused(&photos, app, reason);
    let app = harness.state_mut();
    drop(done);
    app.pump_import();
    v2_library::gallery_action(app, Side::Undo);
    settle(app);
    photos.assert_named(app, "a");
}

#[test]
fn a_photo_is_not_renamed_during_ai_select() {
    use crate::subject_select::{hand_driven, AiTarget, SubjectTarget, SubjectTargetKind};
    let (photos, mut app) = renamed_once();
    let (selector, done) = hand_driven(SubjectTarget {
        asset: photos.id,
        kind: SubjectTargetKind::NewMask,
        op: rpe_core::CombineOp::Add,
        ai: AiTarget::Subject,
        anchor: Default::default(),
    });
    app.subject = selector;
    let reason = "AI Select is still working on a photo. Try again when that is done.";
    let mut harness = assert_rename_refused(&photos, app, reason);
    let app = harness.state_mut();
    drop(done);
    app.pump_subject_select();
    v2_library::gallery_action(app, Side::Undo);
    settle(app);
    photos.assert_named(app, "a");
}

#[test]
fn exports_imports_and_ai_select_do_not_start_during_a_rename() {
    use crate::subject_select::{AiTarget, SubjectTargetKind};
    let (photos, mut app) = Photos::new();
    let source = crate::smoke_helpers::import_source();
    let import = crate::smoke_helpers::scanned_overlay(&mut app, source.path());
    let photo = (photos.id, photos.path("a.arw"));
    let ctx = egui::Context::default();
    let go = slow_rename(&mut app);

    app.status.clear();
    let jpeg = rpe_core::ExportFormat::Jpeg { quality: 90 };
    assert!(!app.start_export(&ctx, &[photos.id], jpeg, None));
    assert_eq!(app.status, BUSY);
    assert!(!app.export_flow.exporter.is_busy());

    app.status.clear();
    app.import_checked(&ctx, &import);
    assert_eq!(app.status, BUSY);
    assert!(!app.import_flow.importer.is_busy());

    let (kind, op) = (SubjectTargetKind::NewMask, rpe_core::CombineOp::Add);
    app.start_subject(&ctx, photo, kind, op, AiTarget::Subject);
    assert_eq!(app.subject_error.as_deref(), Some(BUSY));
    assert!(!app.subject.is_busy());

    drop(go);
    settle(&mut app);
    app.import_checked(&ctx, &import);
    assert!(app.import_flow.importer.is_busy());
    crate::smoke_helpers::pump_import_until_done(&mut app);
}

/// The dialogs stay open with their choices and say what they wait for.
#[test]
fn export_and_import_dialogs_wait_for_a_rename() {
    use egui::accesskit::Role::Button;
    use egui_kittest::kittest::NodeT;
    let (photos, mut app) = Photos::new();
    let source = crate::smoke_helpers::import_source();
    let import = crate::smoke_helpers::scanned_overlay(&mut app, source.path());
    app.open_export_dialog_for(vec![photos.id]);
    let go = slow_rename(&mut app);
    let mut harness = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.export_overlay(&ctx);
            app.import_overlay_ui(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1000., 700.));
    steps(&mut harness);
    let disabled = |harness: &Harness<'static, RpeApp>, label: &str| {
        harness
            .get_by_role_and_label(Button, label)
            .accesskit_node()
            .is_disabled()
    };
    harness.get_by_label(BUSY);
    assert!(disabled(&harness, "Export…"));
    harness.state_mut().export_flow.dialog = None;
    harness.state_mut().import_flow.overlay = Some(import);
    steps(&mut harness);
    harness.get_by_label(BUSY);
    assert!(disabled(&harness, "Import"));
    drop(go);
    settle(harness.state_mut());
    steps(&mut harness);
    assert!(harness.query_by_label(BUSY).is_none());
    assert!(!disabled(&harness, "Import"));
}
