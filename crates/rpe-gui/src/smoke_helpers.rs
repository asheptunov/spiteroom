use super::*;
use rpe_catalog::{Catalog, Module, NewAsset};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

/// A histogram with some pixels clipping in every channel at both ends, so
/// the corner triangles paint a visible (non-dim) color regardless of
/// which end the geometry test targets.
pub(crate) fn clipped_histogram() -> RgbHistogram {
    let bins = 32;
    let mut r = vec![0u32; bins];
    let mut g = vec![0u32; bins];
    let mut b = vec![0u32; bins];
    r[0] = 3;
    r[bins - 1] = 3;
    g[0] = 3;
    g[bins - 1] = 3;
    b[0] = 3;
    b[bins - 1] = 3;
    RgbHistogram {
        r,
        g,
        b,
        luma: vec![1; bins],
    }
}

/// Drive a horizontal pointer drag across the real [`slider`] widget and
/// return the resulting value. Each queued event is its own frame, so the
/// per-frame `pointer.delta()` the fine-adjust path reads is realistic.
/// `dx == 0.0` performs a press with no movement (no drag).
pub(crate) fn drag_slider(
    harness: &mut egui_kittest::Harness<f32>,
    rail: egui::Rect,
    start: f32,
    dx: f32,
    shift: bool,
) -> f32 {
    use egui::{Event, Modifiers, PointerButton};
    *harness.state_mut() = start;
    harness.input_mut().modifiers = Modifiers {
        shift,
        ..Default::default()
    };
    let y = rail.center().y;
    let x0 = rail.left() + rail.width() * 0.35;
    let press = |pressed, x: f32| Event::PointerButton {
        pos: egui::pos2(x, y),
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers {
            shift,
            ..Default::default()
        },
    };
    harness.event(press(true, x0));
    let steps = 8;
    for i in 1..=steps {
        harness.event(Event::PointerMoved(egui::pos2(
            x0 + dx * (i as f32 / steps as f32),
            y,
        )));
    }
    harness.event(press(false, x0 + dx));
    harness.step();
    harness.input_mut().modifiers = Modifiers::default();
    *harness.state()
}

/// A headless harness rendering a single [`slider`] over `range` with a fixed
/// 200px rail, so drag geometry is predictable. `fine` follows the Shift
/// modifier just like the real develop pane.
pub(crate) fn slider_harness(
    range: std::ops::RangeInclusive<f32>,
) -> egui_kittest::Harness<'static, f32> {
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, value: &mut f32| {
            ui.spacing_mut().slider_width = 200.0;
            let keymap = Keymap::default();
            let fine = ui.input(|i| keymap.gesture_active(MouseGesture::FineAdjust, i.modifiers));
            slider(ui, "Test", value, range.clone(), 0.0, fine);
        },
        0.0f32,
    );
    harness.set_size(egui::vec2(360.0, 60.0));
    harness.run();
    harness
}

/// The draggable rail's screen rect. A Slider exposes two nodes labelled
/// "Test" (the rail and the value spinbox); the rail has role `Slider`.
pub(crate) fn slider_rail(harness: &egui_kittest::Harness<f32>) -> egui::Rect {
    use egui_kittest::kittest::Queryable;
    harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Test")
        .rect()
}

pub(crate) fn fake_asset() -> NewAsset {
    let md = ImageMetadata {
        make: "Sony".into(),
        model: "ILCE-1M2".into(),
        lens: None,
        iso: Some(125),
        shutter_speed: Some(1.0 / 250.0),
        aperture: Some(4.0),
        focal_length: Some(600.0),
        captured_at: Some("2026-06-13T08:05:25".into()),
        orientation: Orientation::Normal,
        width: 8672,
        height: 5784,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 16,
        white_level: 15360,
        black_levels: vec![512.0; 4],
        wb_coeffs: [2.0, 1.0, 1.7, 1.0],
        color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        active_area: None,
        crop_area: None,
        gps: None,
        copyright: None,
        artist: None,
    };
    NewAsset {
        path: "/photos/a.arw".into(),
        filename: "a.arw".into(),
        content_hash: "hash-a".into(),
        file_size: 54_000_000,
        captured_at: md.captured_at.clone(),
        metadata: md,
        develop: DevelopSettings::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    }
}

pub(crate) fn detail_harness(
    mut app: RpeApp,
    id: rpe_catalog::AssetId,
) -> egui_kittest::Harness<'static, RpeApp> {
    app.develop.history.settled = app.develop.working().clone();
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            ui.spacing_mut().slider_width = 260.0;
            app.develop_controls(ui, id);
            let ctx = ui.ctx().clone();
            app.record_history(&ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(520.0, 1600.0));
    harness.run();
    harness
}

pub(crate) fn primary_clicks(
    harness: &mut egui_kittest::Harness<'static, RpeApp>,
    pos: egui::Pos2,
    count: usize,
) {
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(pos));
    for _ in 0..count {
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
    }
    harness.run();
}

pub(crate) fn app_in_develop() -> (RpeApp, rpe_catalog::AssetId) {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat.insert_asset(&fake_asset()).unwrap();
    let mut app = RpeApp::new(cat);
    app.session.set_active(id);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    (app, id)
}

/// A [`fake_asset`] variant at a distinct path/hash so several can coexist
/// in one catalog (import dedups on both).
pub(crate) fn fake_asset_n(n: usize) -> NewAsset {
    let mut a = fake_asset();
    a.path = format!("/photos/{n}.arw").into();
    a.filename = format!("{n}.arw");
    a.content_hash = format!("hash-{n}");
    a
}

pub(crate) fn app_with_asset_path(path: &Path) -> (RpeApp, rpe_catalog::AssetId) {
    let cat = Catalog::open_in_memory().unwrap();
    let mut asset = fake_asset();
    asset.path = path.to_path_buf();
    asset.filename = path.file_name().unwrap().to_string_lossy().into_owned();
    asset.content_hash = "path-specific-hash".into();
    let id = cat.insert_asset(&asset).unwrap();
    let mut app = RpeApp::new(cat);
    app.session.set_active(id);
    app.sync_working();
    (app, id)
}

/// An app in Develop with `n` photos, active on the first.
pub(crate) fn app_with_photos(n: usize) -> (RpeApp, Vec<rpe_catalog::AssetId>) {
    let cat = Catalog::open_in_memory().unwrap();
    let ids: Vec<_> = (0..n)
        .map(|i| cat.insert_asset(&fake_asset_n(i)).unwrap())
        .collect();
    let mut app = RpeApp::new(cat);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    (app, ids)
}

/// The first component's strokes, or a panic if it isn't a brush.
pub(crate) fn brush_strokes(app: &RpeApp, idx: usize) -> &[BrushStroke] {
    match &app.develop.working().masks[idx].components[0].geometry {
        MaskGeometry::Brush { strokes } => strokes,
        _ => panic!("expected a brush component"),
    }
}

/// A tiny baked raster standing in for a real inference result.
pub(crate) fn subject_raster() -> MaskGeometry {
    MaskGeometry::raster_from_coverage(2, 2, &[1.0, 0.0, 0.0, 1.0])
}

pub(crate) fn subject_target(
    asset: rpe_catalog::AssetId,
    kind: subject_select::SubjectTargetKind,
) -> subject_select::SubjectTarget {
    subject_select::SubjectTarget {
        asset,
        kind,
        op: CombineOp::Add,
        ai: subject_select::AiTarget::Subject,
        anchor: Crop::default(),
    }
}

/// Step `harness` until the thumbnail pool has answered every request it was
/// given, so cells show their final `(no preview)` / image state rather than the
/// transient `…` placeholder.
///
/// Decoding moved off the UI thread in #345, so a thumbnail is no longer
/// resolved by the end of the frame that asked for it. `harness.run()` is not
/// enough on its own: it returns as soon as no *immediate* repaint is pending,
/// and a worker's `request_repaint` arrives asynchronously. Any test that
/// queries a cell by its label has to settle first.
/// `harness.run()` followed by [`settle_thumbs`] — the combination any Library
/// or import test needs after an interaction that re-requests thumbnails.
///
/// A bare `run()` is not enough once decode is asynchronous (#345): it returns
/// as soon as no *immediate* repaint is pending, and a worker finishing a decode
/// both arrives later and asks for a repaint of its own. So a `run()` that races
/// an arriving decode either stops with cells still showing `…` or, if several
/// land while it loops, trips its max_steps guard. Anything that calls
/// `reload_assets` (hide/restore a folder, relink, delete, import settle) clears
/// the texture map and re-requests the visible cells, which is exactly when this
/// bites.
pub(crate) fn run_and_settle(harness: &mut egui_kittest::Harness<'static, RpeApp>) {
    // Settle *first*, then `run()`. The other order is what made this flaky:
    // `Harness::run` panics past its max_steps (4 here), and a worker repaint
    // landing while it loops counts toward that budget — so `run()` must not be
    // called while the pool can still wake the context. Draining the pool with
    // bare `step()`s, which have no such ceiling, removes the race entirely.
    settle_thumbs(harness);
    harness.run();
}

pub(crate) fn settle_thumbs(harness: &mut egui_kittest::Harness<'static, RpeApp>) {
    // `step()`, never `run()`: `run()` has a max_steps ceiling and panics when a
    // worker's repaint pushes it over, which is precisely the condition this
    // helper exists to drain. Generous bound: the pool answers unreadable paths
    // fast, but thread scheduling is not something a test should race.
    for _ in 0..600 {
        harness.step();
        if !harness.state().thumbs.is_busy() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!(
        "thumbnail pool did not settle: {}",
        harness.state().thumbs.debug_state()
    );
}

/// Pump `store` until every queued decode has been answered, yielding to the
/// pool between polls.
///
/// Unlike [`settle_thumbs`], this drives a bare [`ThumbStore`] with no harness.
/// The short sleep matters: `pump` only uploads what a worker has already
/// finished, so spinning without yielding just burns the iteration budget while
/// the decode threads wait for a timeslice.
pub(crate) fn settle_store(store: &mut ThumbStore, ctx: &egui::Context) {
    for _ in 0..600 {
        store.pump(ctx);
        if !store.is_busy() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("thumbnail store did not settle: {}", store.debug_state());
}

/// Upper bound on thumbnails one Library viewport can hold at the harness's
/// 1100x720 with a 210x200 cell (~5 columns x ~4 rows). Generous slack for
/// partially-visible edge rows, but far below the asset counts the gate tests
/// use — a surface that requested everything would blow straight past this.
pub(crate) const LIBRARY_VIEWPORT_CELLS: usize = 60;

/// Same bound for the filmstrip harness's 640x220 strip.
pub(crate) const FILMSTRIP_VIEWPORT_CELLS: usize = 30;

/// Same bound for the import grid at the harness size used below, with a
/// 150x140 cell.
pub(crate) const IMPORT_VIEWPORT_CELLS: usize = 80;

/// A harness for the viewport-gate tests: runs `body` against a store pointed at
/// a throwaway thumbnail cache, so a test never reads or writes the real
/// per-user one (which would make the assertions depend on the developer's
/// machine). Returns after `set_size` but deliberately does **not** `run()` —
/// these tests assert on the *first* frame's requests.
pub(crate) fn thumb_gate_harness(
    mut app: RpeApp,
    module: Module,
    body: impl Fn(&mut RpeApp, &mut egui::Ui) + 'static,
) -> egui_kittest::Harness<'static, RpeApp> {
    app.session.enter_module(module);
    app.thumbs
        .set_cache_for_test(crate::thumb_cache::ThumbCache::new(
            tempfile::tempdir().unwrap().keep().join("thumbs"),
        ));
    let mut harness =
        egui_kittest::Harness::new_ui_state(move |ui, app: &mut RpeApp| body(app, ui), app);
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness
}

pub(crate) fn library_harness(mut app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    app.session.enter_module(Module::Library);
    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.library_view(ui, &ctx);
        },
        app,
    );
    harness.set_size(egui::vec2(1100.0, 720.0));
    harness.run();
    settle_thumbs(&mut harness);
    harness
}

pub(crate) fn secondary_click(
    harness: &mut egui_kittest::Harness<'static, RpeApp>,
    pos: egui::Pos2,
) {
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::default(),
        });
    }
    harness.run();
}

/// An app whose catalog holds one asset per given path, so `folder_tree`
/// builds a nested sidebar. Content hashes are made unique per row (the
/// catalog dedups by hash).
pub(crate) fn app_with_folder_paths(paths: &[&str], settings_path: PathBuf) -> RpeApp {
    let cat = Catalog::open_in_memory().unwrap();
    for (i, p) in paths.iter().enumerate() {
        let mut asset = fake_asset();
        asset.path = PathBuf::from(p);
        asset.filename = Path::new(p)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        asset.content_hash = format!("hash-{i}");
        cat.insert_asset(&asset).unwrap();
    }
    RpeApp::new_with_settings_path(cat, Some(settings_path))
}

/// Headless harness rendering the pieces photo navigation flows through —
/// the Develop key handler, a text box (for the typing guard; the import
/// dialog's path field is the real-world instance, but it lives in an
/// overlay, so the harness renders a standalone one), and the filmstrip —
/// with real pointer/keyboard input.
pub(crate) fn filmstrip_harness(app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    let mut typed = String::new();
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.sync_working();
            app.handle_keys(&ctx);
            ui.add(crate::v2::field(ui, &mut typed).hint_text("import path"));
            app.filmstrip(ui);
        },
        app,
    );
    harness.set_size(egui::vec2(640.0, 220.0));
    harness.run();
    settle_thumbs(&mut harness);
    harness
}

/// Run the filmstrip and report how many *new* thumbnail requests each
/// individual call made, in call order.
///
/// The per-call request pattern cannot be observed through the plain harness:
/// `Harness` runs frames to convergence at construction, and several
/// `filmstrip` calls happen before a test regains control — by which point the
/// visible cells are all resolved and the per-call counts are invisible.
/// Counting the store's growth around each call measures the invariant
/// directly.
///
/// Decode is asynchronous now (#345), so this counts *requests*, not completed
/// decodes — which is the right unit for the #427 invariants: what mattered was
/// never how fast a decode finished, but that the strip does not ask for a
/// thumbnail it is about to scroll past. The pool is kept idle here (no `pump`
/// between calls beyond the strip's own) so a request stays observable instead
/// of resolving mid-measurement.
pub(crate) fn filmstrip_requests_per_call(
    mut app: RpeApp,
    ids: &[rpe_catalog::AssetId],
) -> Vec<usize> {
    let counts = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = counts.clone();
    let owned: Vec<rpe_catalog::AssetId> = ids.to_vec();
    let mut typed = String::new();
    app.thumbs
        .set_cache_for_test(crate::thumb_cache::ThumbCache::new(
            tempfile::tempdir().unwrap().keep().join("thumbs"),
        ));
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.sync_working();
            app.handle_keys(&ctx);
            ui.add(crate::v2::field(ui, &mut typed).hint_text("import path"));
            let before = requested_thumbs(app, &owned);
            app.filmstrip(ui);
            // The strip also drops queued cells that scrolled away, so compare
            // which photos were asked for rather than the totals.
            let after = requested_thumbs(app, &owned);
            sink.borrow_mut().push(after.difference(&before).count());
        },
        app,
    );
    harness.set_size(egui::vec2(640.0, 220.0));
    // Explicit steps, not `run()`. `run()` loops until no immediate repaint is
    // pending, which these tests cannot rely on: the strip asks for one more
    // frame when a deferred scroll settles, and pool completions arrive on their
    // own schedule, so convergence is timing-dependent and `run()` intermittently
    // hit max_steps. A fixed count also makes the per-call sequence reproducible,
    // which is the whole point of measuring it.
    for _ in 0..FILMSTRIP_MEASURE_FRAMES {
        harness.step();
    }
    let out = counts.borrow().clone();
    out
}

/// Frames driven by [`filmstrip_requests_per_call`]. Enough for the
/// scroll-into-view animation to settle and the strip to request the cells that
/// land in view, with room to observe it stop.
const FILMSTRIP_MEASURE_FRAMES: usize = 30;

/// Which of `ids` the thumbnail store has been asked about — queued, in
/// flight, or already resolved.
fn requested_thumbs(
    app: &RpeApp,
    ids: &[rpe_catalog::AssetId],
) -> std::collections::HashSet<rpe_catalog::AssetId> {
    ids.iter()
        .copied()
        .filter(|id| match app.asset(*id) {
            Some(a) => app.thumbs.is_requested(&ThumbKey::asset(a)),
            None => false,
        })
        .collect()
}

/// A source folder with two files an import scan recognizes (garbage
/// bytes — probing them fails, which is fine: these tests exercise the
/// dialog's scan/select/import flow, not decoding).
pub(crate) fn import_source() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("a.arw"), b"garbage a").unwrap();
    std::fs::write(tmp.path().join("b.arw"), b"garbage bb").unwrap();
    tmp
}

/// A fresh overlay scanned over `dir`, on an app with an empty catalog.
pub(crate) fn scanned_overlay(app: &mut RpeApp, dir: &std::path::Path) -> ImportOverlay {
    let ov = ImportOverlay {
        gap: rpe_catalog::shoots::DEFAULT_GAP_MINUTES,
        gallery: Default::default(),
        move_files: false,
        shoots: Default::default(),
        organization: Default::default(),
        settings_message: None,
        dir: dir.display().to_string(),
        recursive: true,
        rolls: rpe_catalog::RollPolicy::Unpack,
        copy: false,
        copy_dest: String::new(),
        dated: true,
        extract_frames: false,
        rows: Vec::new(),
        scan: crate::import_flow::ScanState::Idle,
    };
    assert!(app.import_flow.overlay.is_none());
    app.import_flow.overlay = Some(ov);
    let ctx = egui::Context::default();
    app.import_flow.rescan(&ctx, None);
    pump_scan_until_done(app, &ctx);
    app.import_flow.overlay.take().unwrap()
}

pub(crate) fn pump_scan_until_done(app: &mut RpeApp, ctx: &egui::Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app
        .import_flow
        .overlay
        .as_ref()
        .is_some_and(ImportOverlay::scanning)
    {
        app.import_flow.pump_scan(&app.session.catalog, ctx);
        assert!(std::time::Instant::now() < deadline, "scan stalled");
        std::thread::yield_now();
    }
}

/// Drive a background import to completion — the test-side stand-in for
/// the frame loop (probing is fast, but it still crosses a thread).
pub(crate) fn pump_import_until_done(app: &mut RpeApp) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        app.pump_import();
        if !app.import_flow.importer.is_busy() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("background import did not finish");
}

/// Headless harness rendering just the Settings overlay, opened up front
/// so tests can jump straight to driving its widgets.
pub(crate) fn settings_overlay_harness(mut app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    app.open_settings_overlay();
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.settings_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(900.0, 600.0));
    harness.run();
    harness
}

// ---- manual update check (#180) ---------------------------------------
//
// The Available/Failed cases only need to prove the Updates tab renders
// each `UpdateCheckOutcome` correctly, so they drive `update_checker`
// directly through `update_check::hand_driven` (no thread, no network) —
// the worker plumbing itself is already covered end-to-end by
// `update_check::tests`. One real click-through test (`check_now_reports_
// up_to_date`, below) exercises the full path: click -> `start_update_
// check` -> `GitHubReleaseFeed::from_env` -> real HTTP round-trip against
// a throwaway local `TcpListener` (via `RPE_UPDATE_FEED_BASE_URL`, see
// rpe-update::github). The listener itself is
// `rpe_update::test_support`, shared with that crate's own
// `tests/github_feed.rs` rather than reimplemented here.

/// Processes a queued `Check now` click (which starts the background
/// checker) and then runs `harness` until it finishes, or a generous cap
/// of frames elapses — the same "keep pumping until the background worker
/// reports back" idiom the import/export tests use for their own workers.
/// The `settings_overlay_ui`-only render closure never calls
/// `pump_update_check` (only the real `RpeApp::ui` frame loop does), so
/// this drives it directly each iteration, standing in for that frame.
pub(crate) fn run_until_check_finishes(harness: &mut egui_kittest::Harness<'static, RpeApp>) {
    // A bare `run()` panics once the spinner's repaint request pushes past
    // its max-steps guard, so every step below uses `run_steps(1)`.
    harness.run_steps(1); // processes the click, which calls start_update_check
    for _ in 0..200 {
        harness.state_mut().pump_update_check();
        if !harness.state().update_flow.checker.is_busy() {
            harness.run_steps(1);
            return;
        }
        harness.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("update check did not finish in time");
}

pub(crate) fn release_json(tag: &str) -> String {
    format!(r#"{{"tag_name":"{tag}","body":"Notes: something changed.","assets":[]}}"#)
}

/// Only a drift guard now (#8): `library_view` renders sections via
/// `group_sections` and a locally built id-to-path map, but the test suite
/// still asserts this agrees with `visible_asset_ids` and
/// `visible_assets_ordered` so the three can't quietly diverge. Lives here
/// rather than as a `#[cfg(test)]` method on `RpeApp` (#389) so production
/// code carries no test-only surface.
pub(crate) fn visible_items(app: &RpeApp) -> Vec<(AssetId, PathBuf)> {
    app.visible_assets_ordered()
        .into_iter()
        .map(|a| (a.id, a.path.clone()))
        .collect()
}

/// On-screen rect the crop canvas harness draws the image into. Fixed and
/// inset from the panel so tests can address the dimmed margin, the crop
/// interior and the rotate zones by absolute coordinates.
pub(crate) const CROP_CANVAS_IMG: egui::Rect = egui::Rect {
    min: egui::pos2(100.0, 100.0),
    max: egui::pos2(500.0, 400.0),
};

/// Headless harness rendering the crop canvas — the Develop key handler plus
/// `crop_interact_and_paint` over [`CROP_CANVAS_IMG`] — with real pointer and
/// keyboard input. The full preview needs a decoded RAW; this drives the same
/// interaction code over a fixed image rect instead, so gestures (drag the
/// interior, the pan hold, the ruler) can be exercised without one.
///
/// The app enters crop mode and the zoom is taken off fit first: `pan` is a
/// no-op in fit mode and before the first paint has given the zoom a frame,
/// so a pan gesture would otherwise be untestable.
pub(crate) fn crop_canvas_harness(mut app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    app.enter_crop_mode();
    app.preview_state
        .zoom_mut()
        .image_rect(CROP_CANVAS_IMG, CROP_CANVAS_IMG.size() * 4.0, 1.0);
    app.preview_state.zoom_mut().toggle(None);
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.sync_working();
            app.handle_keys(&ctx);
            let area = ui.available_rect_before_wrap();
            app.crop_interact_and_paint(ui, &ctx, CROP_CANVAS_IMG, area);
        },
        app,
    );
    harness.set_size(egui::vec2(600.0, 500.0));
    harness.run();
    harness
}

/// Press at `from`, drag to `to`, release — as separate frames, so egui sees
/// a press, then movement past its drag threshold, then a release, the way
/// `crop_interact_and_paint` reads a real gesture.
pub(crate) fn drag_pointer(
    harness: &mut egui_kittest::Harness<'static, RpeApp>,
    from: egui::Pos2,
    to: egui::Pos2,
) {
    harness.input_mut().events.extend([
        egui::Event::PointerMoved(from),
        egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        },
    ]);
    harness.run();
    // Two moves: the first crosses egui's drag threshold and registers the
    // drag, the second carries the delta the gesture is measured by.
    for pos in [from + (to - from) * 0.5, to] {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(pos));
        harness.run();
    }
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: to,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    harness.run();
}

/// Press at `from`, then move through each `(waypoint, modifiers)` step in its
/// own frame before releasing — the modifier-aware sibling of [`drag_pointer`].
///
/// Modifier gestures read live off `i.modifiers` rather than being latched at
/// press, so the ones that can be armed and released *mid-drag* (the crop
/// aspect constraint, #416) can only be exercised by varying the modifiers
/// between the moves of a single gesture. Returns after the release frame.
pub(crate) fn drag_pointer_with_modifiers(
    harness: &mut egui_kittest::Harness<'static, RpeApp>,
    from: egui::Pos2,
    steps: &[(egui::Pos2, egui::Modifiers)],
) {
    harness.input_mut().events.extend([
        egui::Event::PointerMoved(from),
        egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        },
    ]);
    harness.run();
    let mut last = from;
    for &(pos, modifiers) in steps {
        harness.input_mut().modifiers = modifiers;
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(pos));
        harness.run();
        last = pos;
    }
    harness.input_mut().events.push(egui::Event::PointerButton {
        pos: last,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    harness.run();
    harness.input_mut().modifiers = egui::Modifiers::default();
}

/// Hold `key` down for the duration of `body`, releasing it afterwards — for
/// the hold-style bindings read with `Keymap::action_active` (`key_down`),
/// which a press/release in one frame would never show as held.
pub(crate) fn with_key_held(
    harness: &mut egui_kittest::Harness<'static, RpeApp>,
    key: egui::Key,
    body: impl FnOnce(&mut egui_kittest::Harness<'static, RpeApp>),
) {
    let event = |pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    };
    harness.input_mut().events.push(event(true));
    harness.run();
    body(harness);
    harness.input_mut().events.push(event(false));
    harness.run();
}

/// Test convenience for `RpeApp::group_sections` over a freshly computed
/// visible list. Production code calls `group_sections` directly so it can
/// reuse a `visible_assets_ordered()` it already computed this frame.
pub(crate) fn visible_sections(app: &RpeApp) -> Vec<(String, Vec<AssetId>)> {
    app.group_sections(&app.visible_assets_ordered())
}
