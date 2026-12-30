use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::fake_asset_n;
use crate::{Module, RpeApp};
use egui_kittest::kittest::Queryable;
use rpe_core::ProcessVersion::{V1, V2};
use std::path::Path;

/// On disk, so that upgrading needs the background thread.
fn develop(folder: &Path, photos: usize, preview: bool) -> App {
    let catalog = Catalog::open(folder.join("a.rpedb")).unwrap();
    let ids: Vec<_> = (0..photos)
        .map(|n| {
            let mut asset = fake_asset_n(n);
            asset.path = folder.join(&asset.filename);
            std::fs::write(&asset.path, b"raw").unwrap();
            catalog.insert_asset(&asset).unwrap()
        })
        .collect();
    let mut app = RpeApp::new(catalog);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    let mut h = launch(app, preview);
    if !preview {
        click(&mut h, "Not now");
    }
    h
}

fn running(h: &App) -> bool {
    let prompt = h.state().develop.process_prompt.as_ref();
    prompt.is_some_and(super::super::Prompt::upgrading)
}

fn wait(h: &mut App) {
    for _ in 0..500 {
        if !running(h) {
            return settle(h);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.step();
    }
    panic!("the upgrade never finished");
}

#[test]
fn a_saved_catalog_upgrades_in_the_background() {
    for preview in UIS {
        let why = name(preview);
        let dir = tempfile::tempdir().unwrap();
        let mut h = develop(dir.path(), 3, preview);
        click(&mut h, "Upgrade…");
        click(&mut h, "Upgrade catalog");
        wait(&mut h);
        let status = &h.state().status;
        assert!(status.starts_with("Upgraded 3 photos to V2."), "{status}");
        assert!(h.state().develop.process_prompt.is_none(), "{why}");
        assert_eq!(h.state().develop.working().process_version, V2, "{why}");
    }
}

/// A job that a test finishes by hand.
fn held(progress: Progress) -> (mpsc::Sender<Result<Done>>, Job) {
    let (send, result) = mpsc::channel();
    let progress = Arc::new(Mutex::new(progress));
    (send, Job { result, progress })
}

#[test]
fn progress_is_shown_until_the_upgrade_ends() {
    for preview in UIS {
        let why = name(preview);
        let dir = tempfile::tempdir().unwrap();
        let mut h = develop(dir.path(), 2, preview);
        click(&mut h, "Upgrade…");
        let (send, job) = held(Progress::Backup(1, 4));
        let shared = job.progress.clone();
        let prompt = h.state_mut().develop.process_prompt.as_mut().unwrap();
        prompt.job = Some(job);
        h.run_steps(2);
        assert!(
            h.query_by_label("Backing up catalog 25%").is_some(),
            "{why}"
        );
        *shared.lock().unwrap() = Progress::Photos(1, 2);
        // Nothing closes it, and opening another photo doesn't either.
        press(&mut h, egui::Key::Escape);
        h.state_mut().develop.clear_version_selection();
        h.run_steps(2);
        let photos = "Upgrading photos 50% (1 of 2)";
        assert!(h.query_by_label(photos).is_some(), "{why}");
        assert!(h.query_by_label("Cancel").is_none(), "{why}");

        send.send(Err(rpe_catalog::CatalogError::NoBackupPath))
            .unwrap();
        h.run_steps(3);
        assert!(!running(&h), "{why}");
        assert!(h.query_by_label("Couldn’t save the change.").is_some());
        assert!(h.query_by_label("Upgrade catalog").is_some(), "{why}");
        assert_eq!(h.state().develop.working().process_version, V1);
    }
}
