use super::*;
use catalog_flow::{CatalogPreferences, CatalogRequest};

fn opened(state: &mut RpeAppState) -> &mut RpeApp {
    match state {
        RpeAppState::Open(app) => app,
        _ => panic!("expected open catalog"),
    }
}

fn app(path: &Path, settings: &Path) -> RpeAppState {
    let catalog = Catalog::open(path).unwrap();
    RpeAppState::Open(Box::new(RpeApp::new_with_settings_path(
        catalog,
        Some(settings.into()),
    )))
}

fn request(state: &mut RpeAppState, request: CatalogRequest) {
    let app = opened(state);
    app.catalog_flow.request = Some(request);
    app.catalog_flow.approved = true;
    catalog_lifecycle::process_request(state);
}

#[test]
fn catalog_switch_and_comparison_preserve_the_same_native_inference_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = app(
        &dir.path().join("first.rpedb"),
        &dir.path().join("settings.json"),
    );
    let gate = develop_preview::denoise_gate(opened(&mut state).preview_state.preview());
    assert!(std::sync::Arc::ptr_eq(
        &gate,
        &develop_preview::denoise_gate(opened(&mut state).preview_state.before_preview())
    ));
    gate.store(true, std::sync::atomic::Ordering::Release);
    request(
        &mut state,
        CatalogRequest::New(dir.path().join("second.rpedb")),
    );
    let next = opened(&mut state);
    assert!(std::sync::Arc::ptr_eq(
        &gate,
        &develop_preview::denoise_gate(next.preview_state.preview())
    ));
    assert!(std::sync::Arc::ptr_eq(
        &gate,
        &develop_preview::denoise_gate(next.preview_state.before_preview())
    ));
}

#[test]
fn startup_prefers_explicit_then_remembered_then_existing_default() {
    let dir = tempfile::tempdir().unwrap();
    let default = dir.path().join("default.rpedb");
    let prefs = CatalogPreferences::default();
    assert!(catalog_lifecycle::startup(None, default.clone(), &prefs).1);
    drop(Catalog::open(&default).unwrap());
    assert!(!catalog_lifecycle::startup(None, default.clone(), &prefs).1);
    let missing = dir.path().join("disconnected.rpedb");
    let prefs = CatalogPreferences {
        recent: vec![missing.clone()],
    };
    assert_eq!(
        catalog_lifecycle::startup(None, default.clone(), &prefs),
        (missing.clone(), false)
    );
    assert!(catalog_lifecycle::open_path(&missing, false).is_err());
    assert!(!missing.exists());
    let explicit = dir.path().join("explicit.rpedb");
    assert_eq!(
        catalog_lifecycle::startup(Some(explicit.clone()), default, &prefs),
        (explicit.clone(), true)
    );
    assert!(catalog_lifecycle::open_path(&explicit, true).is_ok());
}

#[test]
fn switching_saves_edits_and_restores_each_catalogs_library() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.rpedb");
    let b = dir.path().join("b.rpedb");
    let settings = dir.path().join("settings.json");
    let cat = Catalog::open(&a).unwrap();
    let id = cat.insert_asset(&smoke_helpers::fake_asset_n(1)).unwrap();
    drop(cat);
    drop(Catalog::open(&b).unwrap());
    let mut state = app(&a, &settings);
    let active = opened(&mut state);
    active.session.select_single(id);
    active.sync_working();
    active.develop.working_mut().exposure = 1.5;
    active.browse.set_sort(SortKey::Rating, SortOrder::Desc);
    active.browse.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(3)),
        ..Default::default()
    });
    request(&mut state, CatalogRequest::Open(b.clone()));
    assert_eq!(opened(&mut state).session.catalog.path(), Some(b.as_path()));
    assert_eq!(opened(&mut state).session.active_id(), None);
    assert_eq!(
        opened(&mut state).browse.sort(),
        (SortKey::CaptureTime, SortOrder::Asc)
    );
    request(&mut state, CatalogRequest::Open(a.clone()));
    let restored = opened(&mut state);
    assert_eq!(restored.session.active_id(), Some(id));
    assert_eq!(restored.browse.sort(), (SortKey::Rating, SortOrder::Desc));
    assert_eq!(
        restored.browse.cull_filter().rating,
        Some(RatingFilter::AtLeast(3))
    );
    assert_eq!(
        restored
            .session
            .catalog
            .get(id)
            .unwrap()
            .unwrap()
            .develop
            .exposure,
        1.5
    );
    assert!(
        restored.develop.working_id.is_none(),
        "new app has no prior edit or undo buffer"
    );
    let prefs = CatalogPreferences::load(Some(&dir.path().join("catalogs.json")));
    assert_eq!(prefs.recent, vec![a, b]);
}

#[test]
fn failed_open_or_new_keeps_the_current_catalog_and_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.rpedb");
    let mut state = app(&a, &dir.path().join("settings.json"));
    catalog_lifecycle::remember(opened(&mut state));
    let missing = dir.path().join("missing.rpedb");
    request(&mut state, CatalogRequest::Open(missing.clone()));
    assert!(!missing.exists());
    assert_eq!(opened(&mut state).session.catalog.path(), Some(a.as_path()));
    request(&mut state, CatalogRequest::New(a.clone()));
    assert_eq!(
        opened(&mut state).catalog_flow.preferences.recent,
        vec![a.clone()]
    );
    assert!(opened(&mut state).status.contains("Couldn't open"));
    let bad = dir.path().join("bad.rpedb");
    fs::write(&bad, b"corrupt").unwrap();
    request(&mut state, CatalogRequest::Open(bad));
    assert!(opened(&mut state)
        .session
        .catalog
        .check_quick()
        .unwrap()
        .is_clean());
}

#[test]
fn modal_and_save_failure_prevent_switching() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.rpedb");
    let b = dir.path().join("b.rpedb");
    drop(Catalog::open(&b).unwrap());
    let mut state = app(&a, &dir.path().join("settings.json"));
    let active = opened(&mut state);
    let id = active
        .session
        .catalog
        .insert_asset(&smoke_helpers::fake_asset_n(1))
        .unwrap();
    active.reload_assets();
    active.session.set_active(id);
    active.sync_working();
    active.enter_mask_mode();
    request(&mut state, CatalogRequest::Open(b.clone()));
    assert_eq!(opened(&mut state).session.catalog.path(), Some(a.as_path()));
    opened(&mut state).exit_mask_mode();
    // An invalid version injects a real persistence failure.
    opened(&mut state).develop.working_version = Some(i64::MAX);
    opened(&mut state).develop.working_mut().exposure = 2.0;
    request(&mut state, CatalogRequest::Open(b));
    assert_eq!(opened(&mut state).session.catalog.path(), Some(a.as_path()));
}

#[test]
fn confirmed_restore_releases_handles_and_keeps_a_safety_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.rpedb");
    let mut state = app(&a, &dir.path().join("settings.json"));
    let active = opened(&mut state);
    let backup = active.session.catalog.backup(BackupReason::Manual).unwrap();
    active
        .session
        .catalog
        .insert_asset(&smoke_helpers::fake_asset_n(1))
        .unwrap();
    active.reload_assets();
    request(&mut state, CatalogRequest::Restore(backup));
    assert_eq!(opened(&mut state).assets.len(), 0);
    assert!(opened(&mut state).status.contains("preserved"));
    assert!(rpe_catalog::list_backups(&a)
        .unwrap()
        .iter()
        .any(|info| { Catalog::open(&info.path).unwrap().count().unwrap() == 1 }));
}

#[test]
fn missing_selections_are_ignored_after_locating_a_moved_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.rpedb");
    let catalog = Catalog::open(&a).unwrap();
    rpe_catalog::management::save_library_state(
        &catalog,
        &serde_json::json!({"browse": LibraryBrowse::default(), "selection": [999], "active":999})
            .to_string(),
    )
    .unwrap();
    drop(catalog);
    let moved = dir.path().join("moved.rpedb");
    fs::rename(a, &moved).unwrap();
    let mut state = app(&moved, &dir.path().join("settings.json"));
    assert!(opened(&mut state).session.selection().is_empty());
    assert!(opened(&mut state).session.active_id().is_none());
}

#[test]
fn import_and_export_block_switching_until_their_results_are_consumed() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.rpedb");
    let b = dir.path().join("b.rpedb");
    drop(Catalog::open(&b).unwrap());
    let mut state = app(&a, &dir.path().join("settings.json"));
    let (importer, tx, _) = import::hand_driven(1);
    opened(&mut state).import_flow.importer = importer;
    request(&mut state, CatalogRequest::Open(b.clone()));
    assert_eq!(opened(&mut state).session.catalog.path(), Some(a.as_path()));
    opened(&mut state).import_flow.importer.cancel();
    request(&mut state, CatalogRequest::Open(b.clone()));
    assert_eq!(
        opened(&mut state).session.catalog.path(),
        Some(a.as_path()),
        "cancel request is not completion"
    );
    drop(tx);
    opened(&mut state).pump_import();
    let (exporter, tx) = export::hand_driven();
    opened(&mut state).export_flow.exporter = exporter;
    request(&mut state, CatalogRequest::Open(b.clone()));
    assert_eq!(opened(&mut state).session.catalog.path(), Some(a.as_path()));
    drop(tx);
    opened(&mut state).export_flow.exporter.poll();
    request(&mut state, CatalogRequest::Open(b.clone()));
    assert_eq!(opened(&mut state).session.catalog.path(), Some(b.as_path()));
}

#[test]
fn catalog_settings_and_restore_confirmation_render_the_paths_and_consequences() {
    use egui_kittest::kittest::Queryable;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Photos ü.rpedb");
    let mut state = app(&path, &dir.path().join("settings.json"));
    let app = opened(&mut state);
    app.catalog_flow.settings_open = true;
    app.refresh_catalog_backups();
    let backup = app.session.catalog.backup(BackupReason::Manual).unwrap();
    app.catalog_flow.request = Some(CatalogRequest::Restore(backup));
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, state| {
            let app = opened(state);
            let ctx = ui.ctx().clone();
            app.catalog_settings_ui(&ctx);
            app.catalog_transition_ui(&ctx);
        },
        state,
    );
    harness.set_size(egui::vec2(1000.0, 900.0));
    harness.run();
    assert!(harness.query_by_label("Catalog Settings").is_some());
    assert!(harness
        .query_by_label(
            "Catalog backups contain organization and edits, not your original photo files."
        )
        .is_some());
    assert!(harness.query_by_label("Restore backup").is_some());
    assert!(harness.query_by_label("Cancel").is_some());
}
