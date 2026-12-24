use super::*;
use crate::*;

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// A window over a catalog on disk, with an exposure change still being dragged.
fn mid_drag(dir: &Path, lost: bool) -> (Window, PathBuf, rpe_catalog::AssetId) {
    let path = dir.join("catalog.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    let id = catalog.insert_asset(&smoke_helpers::fake_asset()).unwrap();
    let mut app = RpeApp::new_with_settings_path(catalog, Some(dir.join("settings.json")));
    app.session.set_active(id);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.develop.working_mut().exposure = 0.75;
    app.stage_working(DevelopAction::Auto);
    let window = Window::new(
        RpeAppState::Open(Box::new(app)),
        leak(AtomicBool::new(lost)),
        leak(Mutex::new(Vec::new())),
    );
    (window, path, id)
}

fn exposure(path: &Path, id: rpe_catalog::AssetId) -> f32 {
    let catalog = Catalog::open(path).unwrap();
    catalog.get(id).unwrap().unwrap().develop.exposure
}

#[test]
fn an_unfinished_edit_survives_a_panic_after_the_device_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (mut window, path, id) = mid_drag(dir.path(), true);
    window.gallery = true;
    let reopen = window.reopen;
    assert_eq!(exposure(&path, id), 0.0, "nothing is saved mid-drag");
    // `resume_unwind` skips the panic hook, which other tests share.
    let panicked = catch_unwind(AssertUnwindSafe(move || {
        let _window = window;
        resume_unwind(Box::new("drawing with a lost device"));
    }));
    assert!(panicked.is_err());
    assert_eq!(exposure(&path, id), 0.75);
    assert_eq!(
        *reopen.lock().unwrap(),
        [path.into_os_string(), "--v2".into()],
        "the same catalog and interface come back"
    );
}

#[test]
fn an_ordinary_panic_neither_saves_nor_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let (window, path, id) = mid_drag(dir.path(), false);
    let reopen = window.reopen;
    drop(window);
    assert_eq!(exposure(&path, id), 0.0);
    assert!(reopen.lock().unwrap().is_empty());
}

#[test]
fn the_reason_for_reopening_shows_at_startup() {
    assert!(crate::overlays::notices::is_problem(REOPENED));
}

#[test]
fn a_second_loss_soon_after_reopening_does_not_reopen_again() {
    assert!(may_reopen(None, 1_000));
    assert!(!may_reopen(Some(1_000), 1_000));
    assert!(!may_reopen(Some(1_000), 1_059));
    assert!(may_reopen(Some(1_000), 1_060));
    // The clock was set back in between.
    assert!(!may_reopen(Some(1_000), 900));
}
