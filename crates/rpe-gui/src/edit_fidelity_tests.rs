//! #528: every still surface shows the right photo, version, edit and geometry.
//! Render jobs are intercepted, so the test decides when and in which order
//! they finish.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use rpe_catalog::{AssetId, Catalog, SnapshotSource};
use rpe_core::RenderedImage;

use crate::edit_fidelity_fixture::*;
use crate::edited_thumb::{tile, Tile};
use crate::ui_versions::thumbs::{edited, intercept, Job, Size, Source};
use crate::{DevelopToolMode, ExportFormat, RpeApp};

/// Dimensions of the first version: 768x512 rotated is 512x768, then cropped.
const CROPPED: (usize, usize) = (384, 576);
/// The same edit rendered for a 320 px tile (every third sensor pixel).
const TILE: (usize, usize) = (128, 192);
const VERSION_LIMIT: usize = 144;

struct Fixture {
    app: RpeApp,
    id: AssetId,
    path: PathBuf,
    ctx: egui::Context,
    dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = photo(dir.path());
    let catalog = Catalog::open_in_memory().unwrap();
    let mut asset = crate::smoke_helpers::fake_asset();
    asset.path = path.clone();
    let id = catalog.insert_asset(&asset).unwrap();
    catalog.update_develop(id, &first_version()).unwrap();
    let mut app = RpeApp::new(catalog);
    app.session.set_active(id);
    app.sync_working();
    Fixture {
        app,
        id,
        path,
        ctx: egui::Context::default(),
        dir,
    }
}

/// Run one UI frame against `ctx`.
fn frame<T>(
    ctx: &egui::Context,
    app: &mut RpeApp,
    mut body: impl FnMut(&egui::Ui, &mut RpeApp) -> T,
) -> T {
    let mut out = None;
    let _ = ctx.run_ui(Default::default(), |ui| out = Some(body(ui, app)));
    out.unwrap()
}

fn ask(f: &mut Fixture) -> Tile {
    let id = f.id;
    frame(&f.ctx, &mut f.app, |ui, app| tile(ui, app, id, true))
}

fn render(job: &Job) -> RenderedImage {
    job.render(&mut Source::default()).expect("render")
}

fn answer(jobs: &Receiver<Job>) -> RenderedImage {
    let job = jobs.try_recv().expect("a render was requested");
    let image = render(&job);
    assert!(job.finish(Some(image.clone())));
    image
}

#[track_caller]
fn assert_tile(shown: Tile, image: &RenderedImage) {
    let Tile::Image(texture) = shown else {
        panic!("the edited thumbnail is not shown");
    };
    assert_eq!(texture.size(), [image.width, image.height]);
}

#[test]
fn the_fixture_tells_versions_and_orientations_apart() {
    let f = fixture();
    let first = reference(&f.path, &first_version());
    assert_eq!((first.width, first.height), CROPPED);
    let pixels = rgb(&first.rgba);
    let mirrored: Vec<_> = pixels
        .chunks(first.width)
        .flat_map(|row| row.iter().rev().copied())
        .collect();
    assert!(landmark_error(CROPPED, &mirrored, &first) > 2. * REDUCED);
    let turned: Vec<_> = pixels.iter().rev().copied().collect();
    assert!(landmark_error(CROPPED, &turned, &first) > 2. * REDUCED);
    let unmasked = reference(&f.path, &{
        let mut s = first_version();
        s.masks.clear();
        s
    });
    assert!(landmark_error(CROPPED, &rgb(&unmasked.rgba), &first) > 2. * REDUCED);
}

#[test]
fn gallery_and_photos_tiles_show_the_saved_edit() {
    let mut f = fixture();
    let jobs = intercept(&f.ctx, Size::Tile as usize);
    assert!(matches!(ask(&mut f), Tile::Loading));
    let image = answer(&jobs);
    let full = reference(&f.path, &first_version());
    assert_shows(
        (image.width, image.height),
        &image.rgba,
        TILE,
        &full,
        REDUCED,
    );
    assert_tile(ask(&mut f), &image);
    assert!(jobs.try_recv().is_err(), "a current thumbnail is reused");
}

#[test]
fn compare_shows_each_photos_own_saved_edit() {
    let mut f = fixture();
    let mut other = crate::smoke_helpers::fake_asset_n(1);
    other.path = f.dir.path().join("other.dng");
    std::fs::copy(&f.path, &other.path).unwrap();
    let other = f.app.session.catalog.insert_asset(&other).unwrap();
    f.app
        .session
        .catalog
        .update_develop(other, &second_version())
        .unwrap();
    f.app.reload_assets();
    let jobs = intercept(&f.ctx, Size::Compare as usize);
    for (id, recipe, dims) in [
        (f.id, first_version(), CROPPED),
        (other, second_version(), (576, 384)),
    ] {
        let ask = |app: &mut RpeApp| {
            frame(&f.ctx, app, |ui, app| {
                let asset = app.asset(id).unwrap();
                edited(ui, app, asset, Size::Compare, true)
            })
        };
        assert!(ask(&mut f.app).is_none(), "loading");
        let image = answer(&jobs);
        let full = reference(&f.path, &recipe);
        assert_shows(
            (image.width, image.height),
            &image.rgba,
            dims,
            &full,
            REDUCED,
        );
        assert!(ask(&mut f.app).unwrap().is_some());
    }
}

#[test]
fn versions_and_snapshots_show_their_own_settings() {
    let mut f = fixture();
    f.app.create_version();
    *f.app.develop.working_mut() = second_version();
    f.app.commit_edit();
    f.app.snapshot_name_input = "Second".into();
    f.app.create_develop_snapshot(SnapshotSource::Current);
    f.app.set_develop_tool_mode(DevelopToolMode::Versions);
    assert_eq!(f.app.develop.develop_versions.len(), 2);

    let jobs = intercept(&f.ctx, VERSION_LIMIT);
    let first = reference(&f.path, &first_version());
    let second = reference(&f.path, &second_version());
    for (index, snapshot, full) in [(0, false, &first), (1, false, &second), (0, true, &second)] {
        let _ = f.ctx.run_ui(Default::default(), |ui| {
            crate::ui_versions::thumbs::show(ui, &f.app, index, snapshot);
        });
        let image = answer(&jobs);
        let error = landmark_error((image.width, image.height), &rgb(&image.rgba), full);
        assert!(
            error <= REDUCED,
            "row {index}, snapshot {snapshot}: {error}"
        );
    }
}

/// The render that was asked for before `change` must not be shown after it.
fn late_render_is_rejected(change: impl FnOnce(&mut Fixture), after: &rpe_core::DevelopSettings) {
    let mut f = fixture();
    // Give undo something to return to.
    *f.app.develop.working_mut() = {
        let mut s = first_version();
        s.exposure = -0.5;
        s
    };
    f.app.commit_edit();
    let jobs = intercept(&f.ctx, Size::Tile as usize);
    assert!(matches!(ask(&mut f), Tile::Loading));
    let late = jobs.try_recv().unwrap();
    change(&mut f);
    assert!(matches!(ask(&mut f), Tile::Loading));
    let image = render(&late);
    late.finish(Some(image));
    assert!(
        matches!(ask(&mut f), Tile::Loading),
        "a late render stood in for the current edit"
    );
    let current = answer(&jobs);
    let full = reference(&f.path, after);
    let error = landmark_error((current.width, current.height), &rgb(&current.rgba), &full);
    assert!(error <= REDUCED, "{error}");
    assert_tile(ask(&mut f), &current);
}

#[test]
fn a_late_thumbnail_is_rejected_after_an_edit() {
    late_render_is_rejected(
        |f| {
            *f.app.develop.working_mut() = second_version();
            f.app.commit_edit();
        },
        &second_version(),
    );
}

#[test]
fn a_late_thumbnail_is_rejected_after_undo() {
    late_render_is_rejected(|f| f.app.undo(), &first_version());
}

#[test]
fn a_late_thumbnail_is_rejected_after_a_version_switch() {
    let mut f = fixture();
    let primary = f.app.develop.working_version.unwrap();
    f.app.create_version();
    *f.app.develop.working_mut() = second_version();
    f.app.commit_edit();
    let jobs = intercept(&f.ctx, Size::Tile as usize);
    assert!(matches!(ask(&mut f), Tile::Loading));
    let late = jobs.try_recv().unwrap();
    f.app.select_version(primary);
    assert!(matches!(ask(&mut f), Tile::Loading));
    let image = render(&late);
    late.finish(Some(image));
    assert!(matches!(ask(&mut f), Tile::Loading));
    let current = answer(&jobs);
    assert_eq!((current.width, current.height), TILE);
    assert_tile(ask(&mut f), &current);
}

#[test]
fn an_unrenderable_edit_is_unavailable_until_the_photo_is_reloaded() {
    let mut f = fixture();
    let bytes = std::fs::read(&f.path).unwrap();
    std::fs::write(&f.path, b"not a RAW file").unwrap();
    let jobs = intercept(&f.ctx, Size::Tile as usize);
    assert!(matches!(ask(&mut f), Tile::Loading));
    let job = jobs.try_recv().unwrap();
    let failed = job.render(&mut Source::default());
    assert!(failed.is_none());
    job.finish(failed);
    assert!(matches!(ask(&mut f), Tile::Unavailable { edited: true }));

    std::fs::write(&f.path, bytes).unwrap();
    f.app.reload_assets();
    assert!(matches!(ask(&mut f), Tile::Loading));
    let image = answer(&jobs);
    assert_tile(ask(&mut f), &image);
}

/// The ICC profile embedded in an exported file.
fn embedded_profile(path: &std::path::Path) -> Option<Vec<u8>> {
    use image::ImageDecoder;
    let reader = image::ImageReader::open(path).unwrap();
    reader.into_decoder().unwrap().icc_profile().unwrap()
}

#[test]
fn an_exported_file_carries_the_chosen_profile_and_pixels_converted_to_it() {
    let mut f = fixture();
    let icc = f.dir.path().join("p3.icc");
    let bytes = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    std::fs::write(&icc, &bytes).unwrap();
    let profile = crate::ui_screen::load(icc).unwrap();
    let output = crate::ui_export_profile::Output::prepare(profile, true).unwrap();
    let format = ExportFormat::Jpeg { quality: 95 };
    let export = |f: &mut Fixture, name: &str, output| {
        let dest = f.dir.path().join(name);
        let jobs = f.app.export_jobs(&[f.id], format, |_| Some(dest.clone()));
        let gate = crate::develop_preview::denoise_gate(f.app.preview_state.preview());
        let exporter = &mut f.app.export_flow.exporter;
        exporter.start(&f.ctx, jobs, format, output, gate);
        let outcome = exporter.wait_for_test();
        assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
        dest
    };

    // Standard sRGB export is untagged; a chosen profile is embedded exactly.
    let plain = export(&mut f, "plain.jpg", None);
    assert_eq!(embedded_profile(&plain), None);
    let tagged = export(&mut f, "p3.jpg", Some(output));
    assert_eq!(embedded_profile(&tagged), Some(bytes));
    let pixels = |path| image::open(path).unwrap().to_rgba8().into_raw();
    assert_ne!(pixels(&tagged), pixels(&plain), "converted to the profile");
}

#[test]
fn an_export_is_the_edit_on_screen_at_full_size() {
    let mut f = fixture();
    // An unsaved change in the editor belongs in a single export.
    f.app.develop.working_mut().exposure = 0.3;
    let working = f.app.develop.working().clone();
    let dest = f.dir.path().join("out.jpg");
    let jobs = f
        .app
        .export_jobs(&[f.id], ExportFormat::Jpeg { quality: 95 }, |_| {
            Some(dest.clone())
        });
    f.app.export_flow.exporter.start(
        &f.ctx,
        jobs,
        ExportFormat::Jpeg { quality: 95 },
        None,
        crate::develop_preview::denoise_gate(f.app.preview_state.preview()),
    );
    let outcome = f.app.export_flow.exporter.wait_for_test();
    assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
    let decoded = image::open(&dest).unwrap().to_rgba8();
    let full = reference(&f.path, &working);
    assert_shows(
        (decoded.width() as usize, decoded.height() as usize),
        decoded.as_raw(),
        CROPPED,
        &full,
        FULL,
    );
}

/// Frames of a roll share one path, and its embedded JPEG is the first frame's.
/// The fixture's frames are pixel-identical, so a frame that is not there is
/// what shows that the asset's frame reaches the decoder.
#[test]
fn a_roll_frame_is_thumbnailed_and_exported_from_its_own_frame() {
    let Some(files) = rpe_core::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"]) else {
        return;
    };
    let frames = rpe_core::frame_count(&files[0]).unwrap() as u32;
    let thumb = |frame| crate::textures::decode_thumb(&files[0], frame);
    assert!(thumb(1).is_some());
    assert!(thumb(frames).is_none());

    let catalog = Catalog::open_in_memory().unwrap();
    let mut asset = crate::smoke_helpers::fake_asset();
    asset.path = files[0].clone();
    asset.frame_index = frames;
    let id = catalog.insert_asset(&asset).unwrap();
    let mut app = RpeApp::new(catalog);
    let out = tempfile::tempdir().unwrap();
    let dest = out.path().join("frame.jpg");
    let format = ExportFormat::Jpeg { quality: 90 };
    let jobs = app.export_jobs(&[id], format, |_| Some(dest.clone()));
    let gate = crate::develop_preview::denoise_gate(app.preview_state.preview());
    let exporter = &mut app.export_flow.exporter;
    exporter.start(&egui::Context::default(), jobs, format, None, gate);
    assert_eq!(exporter.wait_for_test().failed.len(), 1);
    assert!(!dest.exists());
}
