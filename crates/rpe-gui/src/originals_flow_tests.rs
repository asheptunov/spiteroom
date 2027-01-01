use super::*;
use crate::smoke_helpers::{app_with_photos, fake_asset_n};
use crate::RpeApp;
use egui_kittest::{kittest::Queryable, Harness};
use rpe_catalog::file_ops::FileIdentity;
use rpe_catalog::{ImportReport, NewAsset, RelinkReport};
use sha2::{Digest, Sha256};
use std::sync::Mutex;

/// Renames instead of deleting, and remembers what it was given.
fn fake_trash() -> (TrashSink, Arc<Mutex<Vec<PathBuf>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let send = Arc::new(move |path: &Path| {
        std::fs::rename(path, path.with_extension("trashed")).map_err(|e| e.to_string())?;
        log.lock().unwrap().push(path.to_path_buf());
        Ok(())
    });
    let bins = Arc::new(TrashDecides);
    (TrashSink { send, bins }, seen)
}

fn asset(n: usize, path: PathBuf, bytes: &[u8]) -> NewAsset {
    std::fs::write(&path, bytes).unwrap();
    let mut asset = fake_asset_n(n);
    asset.filename = path.file_name().unwrap().to_string_lossy().into_owned();
    asset.path = path;
    asset.content_hash = format!("{:x}", Sha256::digest(bytes));
    asset.file_size = bytes.len() as u64;
    asset.captured_at = None;
    asset.metadata.captured_at = None;
    asset
}

/// An app offering to remove one burst that has a DNG for both frames.
pub(crate) fn offered(dir: &Path) -> (RpeApp, PathBuf, Arc<Mutex<Vec<PathBuf>>>) {
    let catalog = Catalog::open_in_memory().unwrap();
    let path = dir.join("burst.cr3");
    std::fs::write(&path, b"burst").unwrap();
    let burst = BurstOriginal {
        path: path.clone(),
        frames: 2,
        identity: FileIdentity::read_with_hash(&path).unwrap(),
    };
    let hash = burst.identity.sha256().unwrap();
    for frame in 0..2 {
        let dng = dir.join(format!("burst_{frame}.dng"));
        let mut asset = asset(frame, dng, &[frame as u8; 4]);
        asset.roll_origin = Some(format!("{hash}:{frame}"));
        catalog.insert_asset(&asset).unwrap();
    }
    let mut app = RpeApp::new(catalog);
    let (sink, seen) = fake_trash();
    app.overlays.trash = sink;
    app.overlays.bursts.offer(&app.session.catalog, &[burst]);
    assert!(app.overlays.bursts.is_open());
    (app, path, seen)
}

fn harness(app: RpeApp) -> Harness<'static, RpeApp> {
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            crate::ui_originals::bursts(app, ui.ctx());
            crate::ui_originals::relink_choice(app, ui.ctx());
        },
        app,
    );
    h.set_size(egui::vec2(840., 540.));
    h.run_steps(5);
    h
}

fn finish(h: &mut Harness<'static, RpeApp>) {
    while h.state().overlays.bursts.is_busy() {
        h.step();
        std::thread::yield_now();
    }
}

#[test]
fn every_way_out_of_the_offer_except_one_keeps_the_burst() {
    for way in ["Keep originals", "Close dialog", "Escape"] {
        let dir = tempfile::tempdir().unwrap();
        let (app, path, seen) = offered(dir.path());
        let mut h = harness(app);
        match way {
            "Escape" => h.key_press(egui::Key::Escape),
            label => h.get_by_label(label).click(),
        }
        h.run_steps(5);
        assert!(!h.state().overlays.bursts.is_open(), "{way}");
        assert!(!h.state().overlays.bursts.is_busy(), "{way}");
        assert!(path.exists() && seen.lock().unwrap().is_empty(), "{way}");
    }
}

#[test]
fn agreeing_names_the_file_and_moves_only_the_burst() {
    let dir = tempfile::tempdir().unwrap();
    let (app, path, seen) = offered(dir.path());
    let mut h = harness(app);
    h.get_by_label_contains("burst.cr3");
    h.get_by_label(&format!("Move to {TRASH}")).click();
    h.run_steps(3);
    finish(&mut h);
    assert_eq!(*seen.lock().unwrap(), [path]);
    assert!(dir.path().join("burst_0.dng").exists());
    assert!(h.state().status.contains("Moved 1 original burst"));
}

#[test]
fn a_burst_that_changed_while_the_offer_was_open_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (app, path, seen) = offered(dir.path());
    let mut h = harness(app);
    std::fs::write(&path, b"other").unwrap();
    h.get_by_label(&format!("Move to {TRASH}")).click();
    h.run_steps(3);
    finish(&mut h);
    assert!(path.exists() && seen.lock().unwrap().is_empty());
    assert!(h.state().status.contains("could not move burst.cr3"));
}

#[test]
fn a_burst_with_a_missing_frame_is_not_offered() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _, _) = offered(dir.path());
    let burst = app.overlays.bursts.offered().next().unwrap().clone();
    app.overlays.bursts.decline();
    std::fs::remove_file(dir.path().join("burst_1.dng")).unwrap();
    app.overlays.bursts.offer(&app.session.catalog, &[burst]);
    assert!(!app.overlays.bursts.is_open());
}

#[test]
fn a_refused_delete_keeps_the_photo_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let path = dir.path().join("a.arw");
    let id = catalog
        .insert_asset(&asset(0, path.clone(), b"photo"))
        .unwrap();
    let mut app = RpeApp::new(catalog);
    let ctx = egui::Context::default();
    app.delete_from_disk(&ctx, &[id]);
    assert!(path.exists() && app.asset(id).is_some());
    assert!(app
        .status
        .contains("could not move a.arw: no Trash in tests"));

    let (sink, seen) = fake_trash();
    app.overlays.trash = sink;
    app.delete_from_disk(&ctx, &[id]);
    assert!(app.asset(id).is_none());
    assert_eq!(*seen.lock().unwrap(), [path]);
}

/// The Trash holds the worker up here until the test lets it go.
#[test]
fn deleting_from_disk_leaves_the_window_free() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("library.rpedb")).unwrap();
    let path = dir.path().join("a.arw");
    let id = catalog
        .insert_asset(&asset(0, path.clone(), b"photo"))
        .unwrap();
    let mut app = RpeApp::new(catalog);
    let (sink, seen) = fake_trash();
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let (entered, entering) = mpsc::channel();
    app.overlays.trash = TrashSink {
        send: Arc::new(move |path| {
            entered.send(()).map_err(|e| e.to_string())?;
            wait.lock().unwrap().recv().map_err(|e| e.to_string())?;
            (sink.send)(path)
        }),
        bins: sink.bins,
    };
    let ctx = egui::Context::default();
    app.delete_from_disk(&ctx, &[id]);
    entering
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    assert_eq!(app.overlays.deletion.progress(), Some((0, 1)));
    app.pump_deletion();
    assert!(app.overlays.deletion.is_busy() && app.asset(id).is_some());
    assert!(app.overlays.deletion.is_pending(id));
    assert!(app.status.contains("Deleting 1 photo"));
    assert!(crate::catalog_flow::prepare_switch(&mut app).is_err());
    app.delete_from_disk(&ctx, &[id]);
    assert!(app.status.contains("still moving"));

    app.open_delete_prompt_for(vec![id]);
    go.send(()).unwrap();
    while app.overlays.deletion.is_busy() {
        app.pump_deletion();
        std::thread::yield_now();
    }
    assert!(!app.overlays.deletion.is_pending(id));
    assert_eq!(app.overlays.deletion.progress(), None);
    assert!(app.asset(id).is_none());
    assert!(app.overlays.delete_prompt.is_none(), "its photo is gone");
    assert_eq!(*seen.lock().unwrap(), [path]);
    assert!(app.status.contains("moved 1 file"));
}

#[test]
fn only_committed_ids_disappear_before_an_interrupted_batch_finishes() {
    let (mut app, ids) = app_with_photos(3);
    app.set_library_filter(Some(crate::LibraryFilter::Folder(
        rpe_catalog::FolderFilter::known("/photos"),
    )));
    app.session.select(ids.clone());
    app.session.set_active(ids[0]);
    let filter = app.browse.library_filter().cloned();
    let finish = app.overlays.deletion.hand_driven(&ids);
    assert!(ids.iter().all(|id| app.asset(*id).is_some()));

    let committed = app.asset(ids[0]).unwrap().clone();
    app.session.catalog.remove_asset(ids[0]).unwrap();
    app.overlays.deletion.hand_commit(&[committed]);
    app.pump_deletion();
    assert!(app.asset(ids[0]).is_none());
    assert!(app.asset(ids[1]).is_some() && app.asset(ids[2]).is_some());
    assert!(!app.overlays.deletion.is_pending(ids[0]));
    assert!(app.overlays.deletion.is_pending(ids[1]));
    assert_eq!(app.session.selection(), &ids[1..]);
    assert_eq!(app.browse.library_filter(), filter.as_ref());

    // Simulate the worker ending before the remaining file groups report.
    drop(finish);
    app.pump_deletion();
    assert!(app.asset(ids[0]).is_none());
    assert!(app.asset(ids[1]).is_some() && app.asset(ids[2]).is_some());
}

#[test]
fn committed_delete_event_cannot_remove_a_reused_asset_id() {
    let (mut app, ids) = app_with_photos(1);
    let finish = app.overlays.deletion.hand_driven(&ids);
    let old = app.asset(ids[0]).unwrap().clone();

    let mut replacement = old.clone();
    replacement.path = PathBuf::from("/photos/reimported.arw");
    replacement.filename = "reimported.arw".into();
    replacement.imported_at = "later-import".into();
    app.session.catalog.remove_asset(ids[0]).unwrap();
    app.assets
        .remove_ids(&std::collections::HashSet::from([ids[0]]));
    app.assets.insert_sorted(replacement);

    app.overlays.deletion.hand_commit(&[old]);
    app.pump_deletion();
    assert_eq!(app.asset(ids[0]).unwrap().filename, "reimported.arw");

    drop(finish);
}

#[test]
fn an_import_names_a_file_it_could_not_remove() {
    let left = |n| ImportReport {
        left_behind: vec![(PathBuf::from("a.dng"), "locked".into()); n],
        ..Default::default()
    };
    let status = |n| crate::import_status(&left(n), false);
    assert!(!status(0).contains("remove"));
    assert!(status(1).ends_with("could not remove the unused file a.dng: locked"));
    assert!(status(3).ends_with("locked (and 2 more)"));
}

/// Two frames of one missing burst, found in two places.
fn ambiguous(dir: &Path) -> (RpeApp, Vec<AssetId>, Vec<PathBuf>) {
    let old = dir.join("gone.cr3");
    let catalog = Catalog::open_in_memory().unwrap();
    let ids: Vec<_> = (0..2)
        .map(|frame| {
            let mut asset = asset(0, old.clone(), b"burst");
            asset.frame_index = frame;
            catalog.insert_asset(&asset).unwrap()
        })
        .collect();
    std::fs::remove_file(old).unwrap();
    let copies = ["one", "two"].map(|name| {
        let copy = dir.join(name).join("gone.cr3");
        std::fs::create_dir(copy.parent().unwrap()).unwrap();
        std::fs::write(&copy, b"burst").unwrap();
        copy
    });
    let mut app = RpeApp::new(catalog);
    let ambiguous_targets = ids
        .iter()
        .map(|&id| {
            rpe_catalog::relink::RelinkExpectedTarget::capture(
                &app.session.catalog.get(id).unwrap().unwrap(),
            )
        })
        .collect();
    app.apply_relink_report(RelinkReport {
        ambiguous: ids.iter().map(|&id| (id, copies.to_vec())).collect(),
        ambiguous_targets,
        ..Default::default()
    });
    (app, ids, copies.to_vec())
}

#[test]
fn choosing_a_copy_reconnects_every_frame_of_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let (app, ids, copies) = ambiguous(dir.path());
    assert!(app.status.contains("2 found in more than one place"));
    let mut h = harness(app);
    h.get_by_label(&copies[1].display().to_string()).click();
    h.run_steps(40);
    assert!(
        h.state().catalog_flow.relink.is_none(),
        "{}",
        h.state().status
    );
    for id in ids {
        assert_eq!(
            h.state().asset(id).unwrap().path,
            copies[1],
            "{}",
            h.state().status
        );
    }
    assert!(!h.state().overlays.asking_about_originals());
}

#[test]
fn leaving_the_choice_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (app, ids, _) = ambiguous(dir.path());
    let mut h = harness(app);
    h.get_by_label("Skip this photo").click();
    h.run_steps(5);
    assert_eq!(h.state().overlays.relink_choices.len(), 1);
    h.key_press(egui::Key::Escape);
    h.run_steps(5);
    assert!(!h.state().overlays.asking_about_originals());
    for id in ids {
        assert_eq!(
            h.state().asset(id).unwrap().path,
            dir.path().join("gone.cr3")
        );
    }
}

#[test]
fn the_deletion_status_accounts_for_every_file() {
    let (_, ids) = app_with_photos(1);
    let path = PathBuf::from("a.arw");
    let status = deletion_status(&DeletionReport {
        removed: ids,
        trashed: vec![path.clone()],
        shared: vec![path.clone()],
        unavailable: vec![path.clone()],
        changed: vec![path.clone()],
        failed: vec![(path.clone(), "locked".into()), (path, "locked".into())],
    });
    for part in [
        "Removed 1 photo ",
        "moved 1 file to",
        "kept 1 file that",
        "unavailable",
        "changed since import",
        "could not move a.arw: locked (and 1 more)",
    ] {
        assert!(status.contains(part), "{part}: {status}");
    }
}
