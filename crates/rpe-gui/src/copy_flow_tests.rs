use super::*;
use crate::smoke_helpers::fake_asset_n;
use egui_kittest::{kittest::Queryable, Harness};
use rpe_catalog::{AssetId, Catalog};
use std::io::Read;
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;

/// Each read waits for the test, like a very slow drive.
struct Slow {
    file: Box<dyn Read>,
    go: Arc<Mutex<mpsc::Receiver<()>>>,
}

impl Read for Slow {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // Once the test lets go of its end, reads no longer wait.
        let _ = self.go.lock().unwrap().recv();
        self.file.read(buf)
    }
}

struct Scene {
    dir: tempfile::TempDir,
    app: RpeApp,
    ids: Vec<AssetId>,
    go: Sender<()>,
}

impl Scene {
    fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    fn copied(&self) -> Vec<String> {
        let entries = std::fs::read_dir(self.out()).unwrap();
        let name = |e: io::Result<std::fs::DirEntry>| e.unwrap().file_name();
        let mut names: Vec<_> = entries
            .map(|e| name(e).to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// Three photos, being copied from a slow drive.
fn copying() -> Scene {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("out")).unwrap();
    let catalog = Catalog::open(dir.path().join("library.rpedb")).unwrap();
    let ids: Vec<_> = (0..3)
        .map(|n| {
            let mut asset = fake_asset_n(n);
            asset.filename = format!("{n}.arw");
            asset.path = dir.path().join(&asset.filename);
            std::fs::write(&asset.path, [n as u8; 9]).unwrap();
            catalog.insert_asset(&asset).unwrap()
        })
        .collect();
    let mut app = RpeApp::new(catalog);
    let (go, wait) = mpsc::channel();
    let wait = Arc::new(Mutex::new(wait));
    app.overlays.copy.open = Arc::new(move |path| {
        let Source { reader, modified } = Source::open(path)?;
        let go = wait.clone();
        let reader = Box::new(Slow { file: reader, go });
        Ok(Source { reader, modified })
    });
    let out = dir.path().join("out");
    app.copy_assets_to_folder(&ids, &out);
    Scene { dir, app, ids, go }
}

fn wait_until(app: &mut RpeApp, ready: impl Fn(&RpeApp) -> bool) {
    let start = std::time::Instant::now();
    while !ready(app) {
        assert!(start.elapsed().as_secs() < 60, "timed out: {}", app.status);
        pump(app);
        std::thread::yield_now();
    }
}

fn idle(app: &RpeApp) -> bool {
    !app.overlays.copy.is_busy()
}

#[test]
fn a_slow_copy_leaves_the_window_free() {
    let mut scene = copying();
    // The worker cannot move until told to, so all of this happens mid-copy.
    let (ids, out) = (scene.ids.clone(), scene.out());
    let app = &mut scene.app;
    pump(app);
    assert_eq!(app.overlays.copy.progress(), Some((0, 3)));
    assert!(app.status.contains("Copying 3 file(s)"));
    app.set_rating(ids[0], 4);
    assert_eq!(app.asset(ids[0]).unwrap().cull.rating, 4);
    app.copy_assets_to_folder(&ids, &out);
    assert!(app.status.contains("still copying"));

    // One read for the bytes and one to find the end.
    scene.go.send(()).unwrap();
    scene.go.send(()).unwrap();
    wait_until(app, |app| app.overlays.copy.progress() == Some((1, 3)));
    let Scene { go, mut app, .. } = scene;
    drop(go);
    wait_until(&mut app, idle);
    assert_eq!(app.status, format!("Copied 3 files to {}", out.display()));
    for n in 0..3u8 {
        assert_eq!(std::fs::read(out.join(format!("{n}.arw"))).unwrap(), [n; 9]);
    }
}

#[test]
fn cancelling_from_the_progress_panel_reports_what_was_left_out() {
    for gallery in [false, true] {
        let mut scene = copying();
        scene.go.send(()).unwrap();
        scene.go.send(()).unwrap();
        wait_until(&mut scene.app, |app| {
            app.overlays.copy.progress() == Some((1, 3))
        });
        let mut h = Harness::new_ui_state(
            move |ui, app: &mut RpeApp| {
                if gallery {
                    crate::ui_progress::show(app, ui.ctx());
                } else {
                    app.tasks_strip(ui);
                }
            },
            scene.app,
        );
        h.step();
        h.step();
        h.get_by_label("Copying photos");
        let button = if gallery { "Cancel copy" } else { "Cancel" };
        h.get_by_label(button).click();
        h.step();
        h.step();
        h.get_by_label("Cancelling copy");
        assert!(h.query_by_label(button).is_none());

        drop(scene.go);
        wait_until(h.state_mut(), idle);
        let status = &h.state().status;
        assert!(status.starts_with("Copy cancelled. Copied 1 file to"));
        assert!(status.ends_with("; did not copy 1.arw (and 1 more)"));
        let names = std::fs::read_dir(scene.dir.path().join("out")).unwrap();
        assert_eq!(names.count(), 1, "no partial file");
    }
}

#[test]
fn catalogs_cannot_change_during_a_copy() {
    let mut scene = copying();
    let refused = crate::catalog_flow::prepare_switch(&mut scene.app).unwrap_err();
    assert!(refused.contains("Cancel the copy"));
    scene.app.overlays.copy.cancel();
    let Scene { go, mut app, .. } = scene;
    drop(go);
    wait_until(&mut app, idle);
    crate::catalog_flow::prepare_switch(&mut app).unwrap();
}

#[test]
fn closing_the_app_waits_for_the_copy_to_clean_up() {
    let mut scene = copying();
    let out = scene.out();
    // Wait until there is an unfinished file to clean up.
    while scene.copied().is_empty() {
        std::thread::yield_now();
    }
    let cancel = scene.app.overlays.copy.running.as_ref().unwrap();
    let cancel = cancel.cancel.clone();
    let go = scene.go;
    let drive = std::thread::spawn(move || {
        while !cancel.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        drop(go);
    });
    scene.app.status.clear();
    drop(scene.app);
    assert_eq!(std::fs::read_dir(out).unwrap().count(), 0);
    drive.join().unwrap();
    for n in 0..3 {
        assert!(scene.dir.path().join(format!("{n}.arw")).exists());
    }
}

#[test]
fn the_status_names_files_that_failed() {
    let report = CopyReport {
        copied: vec!["out/a.arw".into()],
        failed: vec![("b.arw".into(), "disk full".into())],
        cancelled: vec![],
    };
    let status = copy_status(&report, Path::new("out"));
    assert_eq!(
        status,
        "Copied 1 file to out; could not copy b.arw: disk full"
    );
}

#[test]
fn a_copy_that_loses_its_drive_lists_every_file_until_closed() {
    use crate::a11y_harness::{launch, press, settle, UIS};
    for preview in UIS {
        let Scene { dir, app, ids, go } = copying();
        drop(go);
        let mut h = launch(app, preview);
        let start = std::time::Instant::now();
        while !idle(h.state()) {
            assert!(start.elapsed().as_secs() < 60);
            h.step();
        }
        assert!(h.state().overlays.copy.problems.is_none(), "all copied");

        // Classic UI also names photos in the Library behind.
        let shown = h.query_all_by_label("1.arw").count();
        // The first file opens, and then the drive is gone.
        let opened = AtomicUsize::new(0);
        h.state_mut().overlays.copy.open =
            Arc::new(move |path| match opened.fetch_add(1, Ordering::Relaxed) {
                0 => Source::open(path),
                _ => Err(io::Error::other("The drive is not connected")),
            });
        let again = dir.path().join("again");
        std::fs::create_dir(&again).unwrap();
        h.state_mut().copy_assets_to_folder(&ids, &again);
        while !idle(h.state()) {
            assert!(start.elapsed().as_secs() < 60);
            h.step();
        }
        // Longer than New UI keeps a status message.
        h.run_steps(60);
        h.get_by_label("Some photos were not copied");
        h.get_by_label(&format!("Copied 1 of 3 files to {}.", again.display()));
        h.get_by_label("2 files not copied: The drive is not connected");
        assert_eq!(h.query_all_by_label("1.arw").count(), shown + 1);
        assert_eq!(h.query_all_by_label("2.arw").count(), shown + 1);

        // The photo behind keeps its rating while the list is open.
        let ratings = |h: &crate::a11y_harness::App| -> Vec<u8> {
            ids.iter()
                .map(|&id| h.state().asset(id).unwrap().cull.rating)
                .collect()
        };
        let before = ratings(&h);
        press(&mut h, egui::Key::Num5);
        assert_eq!(ratings(&h), before);
        press(&mut h, egui::Key::Escape);
        settle(&mut h);
        assert!(h.query_by_label("Some photos were not copied").is_none());
        assert!(h.state().overlays.copy.problems.is_none());
    }
}
