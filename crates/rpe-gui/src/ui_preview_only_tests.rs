use super::smoke_helpers::fake_asset;
use super::*;
use egui_kittest::{kittest::Queryable as _, Harness};

fn harness(cpp: u8, bytes: &[u8], gallery: bool) -> (tempfile::TempDir, Harness<'static, RpeApp>) {
    let dir = tempfile::tempdir().unwrap();
    let mut photo = fake_asset();
    photo.path = dir.path().join("photo.dng");
    std::fs::write(&photo.path, bytes).unwrap();
    photo.metadata.cpp = cpp;
    let catalog = Catalog::open_in_memory().unwrap();
    let id = catalog.insert_asset(&photo).unwrap();
    let mut app = RpeApp::new(catalog);
    app.session.set_active(id);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    let mut harness = Harness::new_ui_state(
        move |ui, app: &mut RpeApp| app.photo_surface(ui, &ui.ctx().clone(), id, gallery),
        app,
    );
    harness.set_size(egui::vec2(900., 600.));
    harness.step();
    (dir, harness)
}

fn finish(h: &mut Harness<RpeApp>) {
    for _ in 0..500 {
        if !h.state().preview_state.preview().is_rendering() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.step();
    }
}

#[test]
fn a_small_raw_shows_a_message_and_never_renders() {
    for gallery in [false, true] {
        let (_dir, mut h) = harness(3, &rpe_core::test_support::linear_dng(), gallery);
        // Edits already on the photo must not bring the wrong picture back.
        h.state_mut().develop.working_mut().exposure = 2.;
        h.run();
        assert!(h.query_by_label(MESSAGE).is_some());
        let preview = h.state().preview_state.preview();
        assert!(!preview.is_rendering());
        assert_eq!(preview.error(), None);
    }
}

/// The preview is far larger than the window, so it has to be scaled to fit.
#[test]
fn a_real_small_raw_shows_its_whole_preview_below_the_message() {
    let Some(files) = rpe_core::test_support::fixtures_or_skip(&["nikon_d810_sraw.NEF"]) else {
        return;
    };
    let bytes = std::fs::read(&files[0]).unwrap();
    for gallery in [false, true] {
        let (_dir, h) = harness(3, &bytes, gallery);
        let picture = h.get_by_label("Camera preview").rect();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.));
        assert!(window.contains_rect(picture), "{picture:?}");
        assert!(picture.top() >= h.get_by_label(MESSAGE).rect().bottom());
        assert!(picture.width() > 600., "{picture:?}");
        assert!((picture.width() / picture.height() - 1.5).abs() < 0.02);
    }
}

#[test]
fn an_ordinary_raw_still_renders() {
    let (_dir, mut h) = harness(1, &rpe_core::test_support::dcp_pair().0, true);
    assert!(h.query_by_label(MESSAGE).is_none());
    finish(&mut h);
    let preview = h.state().preview_state.preview();
    assert_eq!(preview.error(), None);
    assert!(preview.last_render_ms().is_some());
}

/// Older catalogs did not record the type, so the worker has to refuse too.
#[test]
fn an_unrecorded_small_raw_reports_the_reason() {
    let (_dir, mut h) = harness(1, &rpe_core::test_support::linear_dng(), false);
    finish(&mut h);
    let error = h.state().preview_state.preview().error().unwrap();
    assert!(error.contains("preview only"), "{error}");
}
