use super::*;
use rpe_catalog::relink::{RelinkExpectedTarget, RelinkSearch, RelinkTarget};
use sha2::{Digest, Sha256};

fn fixture(dir: &Path) -> (RpeApp, AssetId, PathBuf, RelinkOptions) {
    let catalog = Catalog::open(dir.join("test.rpedb")).unwrap();
    let destination = dir.join("verified.arw");
    std::fs::write(&destination, b"original").unwrap();
    let mut original = crate::smoke_helpers::fake_asset();
    original.path = dir.join("missing.arw");
    original.content_hash = format!("{:x}", Sha256::digest(b"original"));
    let id = catalog.insert_asset(&original).unwrap();
    let options = RelinkOptions {
        target: RelinkTarget::Asset(id),
        search: RelinkSearch::File(destination.clone()),
        fan_out: false,
    };
    (RpeApp::new(catalog), id, destination, options)
}

fn ready(app: &mut RpeApp, id: AssetId, result: std::result::Result<Option<RelinkReport>, String>) {
    let catalog = &app.session.catalog;
    let target = RelinkExpectedTarget::capture(&catalog.get(id).unwrap().unwrap());
    let (send, results) = mpsc::sync_channel(1);
    send.send(result).unwrap();
    app.catalog_flow.relink = Some(Job {
        results,
        cancel: Arc::default(),
        phase: Arc::new(AtomicU8::new(2)),
        catalog_path: catalog.path().unwrap().to_path_buf(),
        targets: vec![target],
        preserve_choices: Vec::new(),
    });
}

#[test]
fn relink_ready_result_cannot_apply_after_cancel_or_catalog_replacement() {
    for cancel in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, id, destination, _) = fixture(dir.path());
        ready(
            &mut app,
            id,
            if cancel {
                Ok(None)
            } else {
                Ok(Some(RelinkReport {
                    relinked: vec![(id, destination.clone())],
                    ..RelinkReport::default()
                }))
            },
        );
        if cancel {
            app.catalog_flow.relink.as_ref().unwrap().cancel();
        } else {
            let other = Catalog::open(dir.path().join("other.rpedb")).unwrap();
            let stale = app.session.catalog.get(id).unwrap().unwrap();
            let mut candidate = crate::smoke_helpers::fake_asset();
            candidate.path = stale.path;
            candidate.content_hash = stale.content_hash;
            assert_eq!(other.insert_asset(&candidate).unwrap(), id);
            // Simulate replacement while retaining the queued result.
            // The normal lifecycle drops the entire job along with the app.
            app.session.catalog = other;
        }
        pump(&mut app, &egui::Context::default());
        assert!(app.catalog_flow.relink.is_none());
        if cancel {
            assert_ne!(
                app.session.catalog.get(id).unwrap().unwrap().path,
                destination
            );
        } else {
            assert_ne!(
                app.session.catalog.get(id).unwrap().unwrap().path,
                destination
            );
        }
    }
}

#[test]
fn relink_committed_result_wins_late_cancel_and_refreshes_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id, destination, _) = fixture(dir.path());
    app.session.catalog.relink_path(id, &destination).unwrap();
    ready(
        &mut app,
        id,
        Ok(Some(RelinkReport {
            relinked: vec![(id, destination.clone())],
            ..RelinkReport::default()
        })),
    );
    app.catalog_flow.relink.as_ref().unwrap().cancel();
    pump(&mut app, &egui::Context::default());
    assert_eq!(
        app.session.catalog.get(id).unwrap().unwrap().path,
        destination
    );
    assert!(app.catalog_flow.relink.is_none());
}

#[test]
fn relink_ready_result_cannot_apply_after_target_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id, _, _) = fixture(dir.path());
    let catalog_path = app.session.catalog.path().unwrap().to_path_buf();
    let target = RelinkExpectedTarget::capture(&app.session.catalog.get(id).unwrap().unwrap());
    let (send, results) = mpsc::sync_channel(1);
    app.catalog_flow.relink = Some(Job {
        results,
        cancel: Arc::default(),
        phase: Arc::new(AtomicU8::new(0)),
        catalog_path,
        targets: vec![target],
        preserve_choices: Vec::new(),
    });
    let changed = dir.path().join("other-missing.arw");
    app.session.catalog.relink_path(id, &changed).unwrap();
    pump(&mut app, &egui::Context::default());
    drop(send);
    assert!(app.catalog_flow.relink.is_none());
    assert_eq!(app.session.catalog.get(id).unwrap().unwrap().path, changed);
}

#[test]
fn relink_ready_result_applies_to_owning_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id, destination, options) = fixture(dir.path());
    let catalog_path = app.session.catalog.path().unwrap().to_path_buf();
    let expected = RelinkExpectedTarget::capture(&app.session.catalog.get(id).unwrap().unwrap());
    let writer = Catalog::open(&catalog_path).unwrap();
    let report = RelinkPreview::discover(options, &AtomicBool::new(false))
        .unwrap()
        .apply_checked(
            &writer,
            &catalog_path,
            Some(&expected),
            &AtomicBool::new(false),
        )
        .unwrap();
    ready(&mut app, id, Ok(Some(report)));
    pump(&mut app, &egui::Context::default());
    assert_eq!(
        app.session.catalog.get(id).unwrap().unwrap().path,
        destination
    );
}

#[test]
fn delayed_grouped_choice_rechecks_all_frames_on_worker() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("burst.rpedb")).unwrap();
    let old = dir.path().join("missing/burst.arw");
    let other_old = dir.path().join("missing/other.arw");
    let chosen = dir.path().join("chosen/burst.arw");
    let other = dir.path().join("other/burst.arw");
    std::fs::create_dir_all(chosen.parent().unwrap()).unwrap();
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(&chosen, b"burst bytes").unwrap();
    std::fs::write(&other, b"burst bytes").unwrap();
    let hash = format!("{:x}", Sha256::digest(b"burst bytes"));
    let mut first = crate::smoke_helpers::fake_asset();
    first.path = old.clone();
    first.content_hash = hash.clone();
    first.frame_index = 0;
    let first_id = catalog.insert_asset(&first).unwrap();
    let mut second = first;
    second.frame_index = 1;
    let second_id = catalog.insert_asset(&second).unwrap();
    let mut third = crate::smoke_helpers::fake_asset();
    third.path = other_old;
    third.content_hash = hash;
    let third_id = catalog.insert_asset(&third).unwrap();
    let targets = [first_id, second_id, third_id]
        .into_iter()
        .map(|id| RelinkExpectedTarget::capture(&catalog.get(id).unwrap().unwrap()))
        .collect::<Vec<_>>();
    let displayed = targets[0].clone();
    let mut app = RpeApp::new(catalog);
    app.apply_relink_report(RelinkReport {
        ambiguous: vec![
            (first_id, vec![chosen.clone(), other]),
            (
                second_id,
                vec![chosen.clone(), dir.path().join("other/burst.arw")],
            ),
            (
                third_id,
                vec![chosen.clone(), dir.path().join("other/burst.arw")],
            ),
        ],
        ambiguous_targets: targets,
        ..RelinkReport::default()
    });
    app.resolve_relink(&displayed, &chosen);

    for _ in 0..500 {
        pump(&mut app, &egui::Context::default());
        if app.catalog_flow.relink.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(app.catalog_flow.relink.is_none(), "{}", app.status);
    for id in [first_id, second_id] {
        assert_eq!(app.session.catalog.get(id).unwrap().unwrap().path, chosen);
    }
    assert_eq!(app.overlays.relink_choices.len(), 1);
    assert_eq!(app.overlays.relink_choices[0].target.id, third_id);
}

#[test]
fn delayed_choice_rejects_a_row_moved_to_another_groups_old_path() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id, destination, _) = fixture(dir.path());
    let captured = RelinkExpectedTarget::capture(&app.session.catalog.get(id).unwrap().unwrap());
    app.overlays
        .relink_choices
        .push(crate::overlays::RelinkChoice {
            target: captured.clone(),
            paths: vec![destination.clone()],
        });
    let changed = dir.path().join("another-group/photo.arw");
    app.session.catalog.relink_path(id, &changed).unwrap();

    app.resolve_relink(&captured, &destination);

    assert!(app.catalog_flow.relink.is_none());
    assert_eq!(app.session.catalog.get(id).unwrap().unwrap().path, changed);
    assert_eq!(app.overlays.relink_choices.len(), 1);
}

#[test]
fn chooser_is_hidden_while_grouped_worker_is_active() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, id, destination, _) = fixture(dir.path());
    let target = RelinkExpectedTarget::capture(&app.session.catalog.get(id).unwrap().unwrap());
    app.overlays
        .relink_choices
        .push(crate::overlays::RelinkChoice {
            target,
            paths: vec![destination],
        });
    let catalog_path = app.session.catalog.path().unwrap().to_path_buf();
    app.catalog_flow.relink = Some(Job {
        results: mpsc::sync_channel(1).1,
        cancel: Arc::default(),
        phase: Arc::new(AtomicU8::new(1)),
        catalog_path,
        targets: Vec::new(),
        preserve_choices: app.overlays.relink_choices.clone(),
    });

    crate::ui_originals::relink_choice(&mut app, &egui::Context::default());

    assert_eq!(app.overlays.relink_choices.len(), 1);
}
