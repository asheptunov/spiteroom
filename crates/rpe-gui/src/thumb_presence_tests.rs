use super::*;
use crate::a11y_harness::{launch, name, App, UIS};
use crate::smoke_helpers::fake_asset_n;
use crate::thumbs::ThumbKey;
use egui_kittest::kittest::{NodeT, Queryable};
use rpe_catalog::{AssetId, Catalog};
use std::time::{Duration, Instant};

fn library(dir: &Path) -> (RpeApp, AssetId) {
    let path = dir.join("photo.arw");
    std::fs::write(&path, b"not a real photo").unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let mut asset = fake_asset_n(0);
    asset.path = path;
    asset.filename = "photo.arw".into();
    let id = catalog.insert_asset(&asset).unwrap();
    let mut app = RpeApp::new(catalog);
    app.session.enter_module(crate::Module::Library);
    (app, id)
}

fn spoken(h: &App) -> Vec<String> {
    h.root()
        .children_recursive()
        .filter_map(|n| n.accesskit_node().label())
        .filter(|l| l.starts_with("photo.arw"))
        .collect()
}

/// Step until the thumbnail does or does not say that its file is gone.
fn until(h: &mut App, gone: bool, context: &str) {
    let start = Instant::now();
    while spoken(h).iter().any(|l| l.contains("file not found")) != gone {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "{context}: {:?}",
            spoken(h)
        );
        h.step();
        std::thread::yield_now();
    }
}

fn look_away_and_back(h: &mut App) {
    for focused in [false, true] {
        h.input_mut().focused = focused;
        h.event(egui::Event::WindowFocused(focused));
        h.step();
    }
}

#[test]
fn a_thumbnail_follows_its_file_out_and_back() {
    for preview in UIS {
        let dir = tempfile::tempdir().unwrap();
        let (app, id) = library(dir.path());
        let path = dir.path().join("photo.arw");
        let away = dir.path().join("in the bin");
        let mut h = launch(app, preview);
        // The real decode fails, and must not land on top of the picture below.
        let start = Instant::now();
        while h.state().thumbs.dispatched() == 0 || h.state().thumbs.is_busy() {
            assert!(start.elapsed() < Duration::from_secs(20), "still decoding");
            h.step();
            std::thread::yield_now();
        }
        let key = ThumbKey::Asset(id, path.clone());
        let image = egui::ColorImage::filled([30, 20], egui::Color32::GREEN);
        let texture = h.ctx.load_texture("t", image, Default::default());
        h.state_mut()
            .thumbs
            .insert_for_test(key.clone(), Some(texture));
        until(&mut h, false, name(preview));

        std::fs::rename(&path, &away).unwrap();
        look_away_and_back(&mut h);
        until(&mut h, true, name(preview));
        let (picture, _) = h.state_mut().thumbs.lookup(key.clone(), false);
        assert!(picture.is_some(), "the picture helps to find the file");

        // After a restart there is no picture until the file is back.
        h.state_mut().thumbs.insert_for_test(key.clone(), None);
        h.step();
        if !preview {
            h.get_by_label("photo.arw, file not found");
        }
        std::fs::rename(&away, &path).unwrap();
        let before = h.state().thumbs.dispatched();
        look_away_and_back(&mut h);
        until(&mut h, false, name(preview));
        h.run_steps(4);
        assert!(h.state().thumbs.dispatched() > before, "asked for again");
    }
}

#[test]
fn opening_the_photo_also_settles_whether_its_file_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let (app, id) = library(dir.path());
    let path = dir.path().join("photo.arw");
    let mut h = launch(app, true);
    until(&mut h, false, "before");
    // The window stays in front, as when a drive is unplugged.
    std::fs::remove_file(&path).unwrap();
    h.state_mut().session.set_active(id);
    h.state_mut().session.enter_module(crate::Module::Develop);
    h.run_steps(3);
    h.state_mut().session.enter_module(crate::Module::Library);
    until(&mut h, true, "after opening it");
}

#[test]
fn an_in_flight_disk_deletion_does_not_mark_its_tile_missing() {
    for preview in UIS {
        let dir = tempfile::tempdir().unwrap();
        let (app, id) = library(dir.path());
        let path = dir.path().join("photo.arw");
        let mut h = launch(app, preview);
        let results = h.state_mut().overlays.deletion.hand_driven(&[id]);
        let ctx = h.ctx.clone();

        // The file can disappear before the worker reports its outcome.
        std::fs::rename(&path, dir.path().join("in the bin")).unwrap();
        observe(h.state_mut(), &ctx, &path, false);
        h.run_steps(4);
        let labels = spoken(&h);
        assert!(!labels.is_empty(), "the tile is still present");
        assert!(labels.iter().all(|l| !l.contains("file not found")));

        // If the worker ends without removing the catalog entry, ordinary
        // missing-file reporting must resume.
        drop(results);
        until(&mut h, true, name(preview));
    }
}
