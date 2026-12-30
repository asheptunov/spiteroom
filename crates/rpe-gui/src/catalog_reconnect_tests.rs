use super::*;
use egui_kittest::{kittest::Queryable, Harness};
use rpe_catalog::{organization::Organization, FolderFilter};
use std::time::{Duration, Instant};

fn profile(root: &Path, settings: PathBuf) -> RpeApp {
    RpeApp::new_with_settings_path(
        Catalog::open(root.join("library.rpedb")).unwrap(),
        Some(settings),
    )
}

fn settle(app: &mut RpeApp) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut flow = app.catalog_flow.reconnect.take().expect("changed mount");
    loop {
        if flow.poll(app) {
            return;
        }
        assert!(flow.job.is_some(), "{}", flow.problem);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn two_profiles_restore_a_managed_photo_filter_cursor_and_edit_version() {
    use rpe_catalog::{insert_probed, probe_files, ImportOptions, ImportReport};
    let Some(paths) = rpe_core::test_support::fixtures_or_skip(&["DSC00121.ARW"]) else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let first = tmp.path().join("First mount");
    let second = tmp.path().join("Second mount");
    fs::create_dir(&first).unwrap();
    let mut a = profile(&first, tmp.path().join("desktop/settings.json"));
    let c = &a.session.catalog;
    let org = Organization {
        managed: true,
        group: true,
        root: first.clone(),
    };
    let plan = org
        .plan(
            c,
            ImportOptions::default(),
            &[paths[0].parent().unwrap().into()],
        )
        .unwrap();
    let queue = std::sync::Mutex::new(Vec::new());
    probe_files(&paths, &plan, &AtomicBool::new(false), &|p| {
        queue.lock().unwrap().push(p)
    });
    let mut report = ImportReport::default();
    for probe in queue.into_inner().unwrap() {
        insert_probed(c, probe, None, &mut report).unwrap();
    }
    assert_eq!(report.copied, 1);
    let asset = c.all_assets().unwrap().remove(0);
    let id = asset.id;
    let version = c.create_develop_version(id).unwrap().id;
    c.set_rating(id, 5).unwrap();
    let folder = asset.path.parent().unwrap().to_owned();
    a.reload_assets();
    a.session.select_single(id);
    a.sync_working();
    a.develop.working_mut().exposure = 1.25;
    a.browse
        .set_library_filter(Some(LibraryFilter::Folder(FolderFilter::Known(
            folder.clone(),
        ))));
    a.browse.set_sort(SortKey::Rating, SortOrder::Desc);
    a.browse.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(4)),
        ..Default::default()
    });
    a.settings_flow
        .settings
        .collapsed_folders
        .insert(folder.clone());
    catalog_flow::prepare_switch(&mut a).unwrap();
    drop(a);
    fs::rename(&first, &second).unwrap();
    let mut b = profile(&second, tmp.path().join("laptop/settings.json"));
    settle(&mut b);
    assert_eq!(b.session.active_id(), Some(id));
    assert_eq!(b.visible_asset_ids(), vec![id]);
    assert_eq!(b.browse.sort(), (SortKey::Rating, SortOrder::Desc));
    assert_eq!(
        b.browse.cull_filter().rating,
        Some(RatingFilter::AtLeast(4))
    );
    assert!(b
        .settings_flow
        .settings
        .collapsed_folders
        .contains(&second.join(folder.strip_prefix(&first).unwrap())));
    let item = b.asset(id).unwrap();
    assert_eq!(item.versions.active_version_id, version);
    assert_eq!(item.develop.exposure, 1.25);
    assert!(item.path.starts_with(&second) && item.path.exists());
    b.session.select([]);
    b.session.set_cursor(Some(id));
    catalog_flow::save_library(&mut b).unwrap();
    drop(b);
    fs::rename(&second, &first).unwrap();
    let mut a = profile(&first, tmp.path().join("desktop/settings.json"));
    settle(&mut a);
    assert_eq!(a.session.cursor(), Some(id));
    assert!(a.session.selection().is_empty());
    assert_eq!(a.visible_asset_ids(), vec![id]);
    assert_eq!(a.asset(id).unwrap().path, asset.path);
}

#[test]
fn wrong_drive_offers_recovery_and_escape_does_not_change_locations() {
    for (gallery, light) in [(false, false), (true, false), (true, true)] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("drive");
        fs::create_dir(&root).unwrap();
        let c = Catalog::open(tmp.path().join("library.rpedb")).unwrap();
        let org = Organization {
            managed: true,
            group: false,
            root: root.clone(),
        };
        org.save(&c).unwrap();
        fs::rename(&root, tmp.path().join("unplugged")).unwrap();
        let mut app = RpeApp::new_with_settings_path(c, None);
        let flow = app.catalog_flow.reconnect.as_mut().unwrap();
        let err = flow
            .job
            .take()
            .unwrap()
            .result
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .err()
            .unwrap();
        flow.problem = err.to_string();
        let mut h = Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                v2::enable(ui.ctx(), gallery);
                if light {
                    ui.ctx().set_visuals(egui::Visuals::light());
                }
                show(app, ui.ctx());
            },
            app,
        );
        h.set_size(egui::vec2(390., 440.));
        h.run_steps(4);
        for name in ["Choose folder…", "Try again", "Skip", "Close dialog"] {
            h.get_by_label(name);
        }
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(h.state().catalog_flow.reconnect.is_none());
        assert_eq!(Organization::load(&h.state().session.catalog).unwrap(), org);
        assert!(!root.exists());
    }
}
