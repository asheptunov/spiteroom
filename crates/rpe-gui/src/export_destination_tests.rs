use super::*;
use crate::a11y_harness::{launch as harness, settle};
use crate::agent_watch::presence::ALLOWED;
use crate::smoke_helpers::fake_asset_n;
use egui_kittest::kittest::Queryable;

fn fixture(dir: &Path, name: &str) -> (RpeApp, Vec<AssetId>) {
    let catalog = Catalog::open(dir.join(name)).unwrap();
    let mut ids = vec![];
    for (i, folder) in ["one", "two"].iter().enumerate() {
        let base = dir.join(folder);
        std::fs::create_dir_all(&base).unwrap();
        let mut photo = fake_asset_n(i);
        photo.filename = "frame.dng".into();
        photo.path = base.join("frame.dng");
        let samples: Vec<u16> = (0..64 * 32).map(|n| 4000 + n * 12).collect();
        std::fs::write(
            &photo.path,
            rpe_core::test_support::mosaic_dng(64, 32, &samples),
        )
        .unwrap();
        ids.push(catalog.insert_asset(&photo).unwrap());
    }
    let mut app = RpeApp::new(catalog);
    app.settings_flow.settings_path = Some(dir.join("settings.json"));
    app.settings_flow.settings = settings::Settings::load_from(&dir.join("settings.json"));
    (app, ids)
}

#[test]
fn agent_export_needs_approval_then_reuses_only_this_catalogs_destination() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut app, ids) = fixture(root, "photos.rpedb");
    let ctx = egui::Context::default();
    let ask = |app: &mut RpeApp| request(app, &ctx, ids.clone(), None, None);
    assert!(ask(&mut app).is_err());
    app.settings_flow
        .settings
        .extra
        .insert(ALLOWED.into(), true.into());
    ask(&mut app).unwrap();
    assert!(!app.export_flow.exporter.is_busy());
    assert!(!saved(&app).approved);
    let mut dialog = app.export_flow.dialog.take().unwrap();
    dialog.destination.remember = true;
    let target = root.join("one/frame.jpg");
    std::fs::write(&target, b"keep").unwrap();
    launch(
        &mut app,
        &ctx,
        &ids,
        dialog.format(),
        None,
        &dialog.destination,
    )
    .unwrap();
    let done = app.export_flow.exporter.wait_for_test();
    finished(&mut app, &done);
    assert_eq!(done.exported.len(), 2, "{:?}", done.failed);
    assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    assert!(root.join("one/frame-1.jpg").exists());
    assert!(root.join("two/frame.jpg").exists());
    let report = app.export_flow.agent.as_ref().unwrap();
    assert_eq!(report.state, ExportState::Finished);
    assert_eq!(report.exported, 2);
    assert!(saved(&app).approved);
    let (other, _) = fixture(root, "other.rpedb");
    assert!(!saved(&other).approved);
    app.settings_flow.settings = settings::Settings::load_from(&root.join("settings.json"));
    ask(&mut app).unwrap();
    assert!(app.export_flow.dialog.is_none());
    assert!(ask(&mut app).is_err());
    let done = app.export_flow.exporter.wait_for_test();
    finished(&mut app, &done);
    assert_eq!(done.exported.len(), 2);
    request(
        &mut app,
        &ctx,
        ids.clone(),
        Some(root.into()),
        Some("Proofs".into()),
    )
    .unwrap();
    assert!(!root.join("Proofs").exists());
    let dialog = app.export_flow.dialog.take().unwrap();
    assert!(dialog.destination.once);
    launch(
        &mut app,
        &ctx,
        &ids,
        dialog.format(),
        None,
        &dialog.destination,
    )
    .unwrap();
    let done = app.export_flow.exporter.wait_for_test();
    assert_eq!(done.exported.len(), 2);
    assert!(root.join("Proofs/frame-1.jpg").exists());
    assert_eq!(saved(&app).location, Location::default());
    assert!(saved(&app).approved);
}

#[test]
fn cancel_creates_nothing_and_manual_destination_changes_revoke_approval() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (app, ids) = fixture(root, "photos.rpedb");
    let mut h = harness(app, true);
    h.state_mut()
        .settings_flow
        .settings
        .extra
        .insert(ALLOWED.into(), true.into());
    let ctx = h.ctx.clone();
    request(
        h.state_mut(),
        &ctx,
        ids.clone(),
        None,
        Some("Proofs".into()),
    )
    .unwrap();
    settle(&mut h);
    h.get_by_label("Cancel").click();
    settle(&mut h);
    assert_eq!(
        h.state().export_flow.agent.as_ref().unwrap().state,
        ExportState::Canceled
    );
    assert!(!root.join("one/Proofs").exists());
    save(
        h.state_mut(),
        Saved {
            approved: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut choice = Choice::new(h.state());
    choice.location.subfolder = "Prints".into();
    launch(
        h.state_mut(),
        &ctx,
        &ids[..1],
        ExportFormat::Jpeg { quality: 90 },
        None,
        &choice,
    )
    .unwrap();
    let done = h.state_mut().export_flow.exporter.wait_for_test();
    assert_eq!(done.exported.len(), 1);
    assert!(root.join("one/Prints/frame.jpg").exists());
    assert!(!saved(h.state()).approved);
    assert_eq!(Choice::new(h.state()).location, choice.location);
}

#[test]
fn destination_rejects_traversal_and_unavailable_roots() {
    for name in [".", "..", "a/b", "a\\b", "C:folder", "../escape", "a\nb"] {
        assert!(
            Location {
                folder: None,
                subfolder: name.into()
            }
            .validate()
            .is_err(),
            "{name}"
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out");
    let location = Location {
        folder: Some(path.clone()),
        subfolder: String::new(),
    };
    assert!(location.directory(dir.path()).is_err());
    assert!(!path.exists());
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), &path).unwrap();
        let location = Location {
            folder: Some(dir.path().into()),
            subfolder: "out".into(),
        };
        assert!(location.directory(dir.path()).is_err());
    }
}

#[test]
fn export_dialog_can_switch_from_a_saved_folder_to_originals() {
    let dir = tempfile::tempdir().unwrap();
    let (app, ids) = fixture(dir.path(), "photos.rpedb");
    let mut h = harness(app, true);
    save(
        h.state_mut(),
        Saved {
            location: Location {
                folder: Some(dir.path().to_owned()),
                subfolder: "Proofs".into(),
            },
            approved: false,
        },
    )
    .unwrap();
    h.state_mut().open_export_dialog_for(ids);
    settle(&mut h);
    let dropdown = h
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Export to")
        .rect()
        .center();
    crate::a11y_harness::click_at(&mut h, dropdown);
    crate::a11y_harness::click(&mut h, "Beside each original");
    let dialog = h.state().export_flow.dialog.as_ref().unwrap();
    assert!(dialog.destination.location.folder.is_none());
    assert_eq!(dialog.destination.location.subfolder, "Proofs");
    assert!(saved(h.state()).location.folder.is_some());
}
