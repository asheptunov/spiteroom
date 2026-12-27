use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::fake_asset_n;
use crate::{settings, Module};
use egui::{accesskit::Role, Key};
use egui_kittest::kittest::{NodeT, Queryable};

const OLDER: &str = "Close older versions of Spiteroom first.";

/// Like `smoke_helpers::app_with_photos`, with originals on disk: the
/// invitation stays off a photo that cannot be shown.
fn app_with_photos(n: usize) -> (RpeApp, Vec<crate::AssetId>) {
    let folder = tempfile::tempdir().unwrap().keep();
    let catalog = rpe_catalog::Catalog::open_in_memory().unwrap();
    let ids: Vec<_> = (0..n)
        .map(|n| {
            let mut asset = fake_asset_n(n);
            asset.path = folder.join(&asset.filename);
            std::fs::write(&asset.path, b"raw").unwrap();
            catalog.insert_asset(&asset).unwrap()
        })
        .collect();
    let mut app = RpeApp::new(catalog);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    (app, ids)
}

#[test]
fn a_missing_original_is_not_invited() {
    for preview in UIS {
        let (app, _) = crate::smoke_helpers::app_with_photos(1);
        assert!(!shown(&start(app, preview)), "{}", name(preview));
    }
}

fn shown(h: &App) -> bool {
    h.query_by_label(TITLE).is_some()
}

/// The whole app with the New UI invitation already dismissed.
fn start(app: RpeApp, preview: bool) -> App {
    let mut h = launch(app, preview);
    if !preview {
        click(&mut h, "Not now");
    }
    h
}

fn develop(preview: bool) -> (App, Vec<crate::AssetId>) {
    let (app, ids) = app_with_photos(2);
    (start(app, preview), ids)
}

fn version(h: &App) -> ProcessVersion {
    h.state().develop.working().process_version
}

fn saved(h: &App) -> settings::Settings {
    settings::Settings::load_from(h.state().settings_flow.settings_path.as_ref().unwrap())
}

#[test]
fn invites_only_on_a_v1_photo_in_develop() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, _) = develop(preview);
        assert!(shown(&h), "{why}");
        h.state_mut().session.enter_module(Module::Library);
        settle(&mut h);
        assert!(!shown(&h), "{why}: Library");
        h.state_mut().session.enter_module(Module::Develop);
        settle(&mut h);
        assert!(shown(&h), "{why}");
        h.state_mut().develop.working_mut().upgrade_process();
        settle(&mut h);
        assert!(!shown(&h), "{why}: V2 photo");
    }
}

#[test]
fn a_catalog_with_a_v2_photo_is_not_invited_again() {
    for preview in UIS {
        let (app, ids) = app_with_photos(2);
        let other = app.session.catalog.develop_versions(ids[1]).unwrap()[0].id;
        app.session.catalog.upgrade_process(other).unwrap();
        let h = start(app, preview);
        assert_eq!(version(&h), ProcessVersion::V1);
        assert!(!shown(&h), "{}", name(preview));
    }
}

#[test]
fn the_new_ui_invitation_goes_first() {
    let (app, _) = app_with_photos(1);
    let mut h = launch(app, false);
    assert!(h.query_by_label("Try it now").is_some());
    assert!(!shown(&h));
    click(&mut h, "Not now");
    assert!(h.query_by_label("Try it now").is_none());
    assert!(shown(&h));
}

#[test]
fn not_now_hides_it_until_the_next_start() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, _) = develop(preview);
        click(&mut h, "Not now");
        assert!(!shown(&h), "{why}");
        assert!(!h.state().settings_flow.settings.extra.contains_key(DISMISS));
        assert!(shown(&develop(preview).0), "{why}: next start");
    }
}

#[test]
fn never_show_again_survives_a_restart() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, _) = develop(preview);
        click(&mut h, "Never show again");
        assert!(!shown(&h), "{why}");
        let prefs = saved(&h);
        assert_eq!(prefs.extra[DISMISS], true, "{why}");

        let (app, _) = app_with_photos(1);
        let mut restarted = start(app, preview);
        assert!(shown(&restarted), "{why}");
        restarted.state_mut().settings_flow.settings = prefs;
        // The session flag lives in the context, which is new here.
        settle(&mut restarted);
        assert!(!shown(&restarted), "{why}");
    }
}

#[test]
fn a_failed_save_keeps_the_invitation_and_says_so() {
    for preview in UIS {
        let (mut h, _) = develop(preview);
        let folder = tempfile::tempdir().unwrap();
        h.state_mut().settings_flow.settings_path = Some(folder.path().to_owned());
        click(&mut h, "Never show again");
        assert!(shown(&h), "{}", name(preview));
        assert!(h.state().status.starts_with("Could not save"));
        assert!(!h.state().settings_flow.settings.extra.contains_key(DISMISS));
    }
}

#[test]
fn trying_it_asks_first_and_switches_only_this_photo() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, ids) = develop(preview);
        click(&mut h, TRY);
        assert_eq!(version(&h), ProcessVersion::V1, "{why}");
        assert!(h.query_by_label(OLDER).is_some(), "{why}: warning");
        assert!(!shown(&h), "{why}: behind the dialog");
        click(&mut h, "Use V2");
        assert_eq!(version(&h), ProcessVersion::V2, "{why}");
        let other = h.state().session.catalog.get(ids[1]).unwrap().unwrap();
        assert_eq!(other.develop.process_version, ProcessVersion::V1);
        assert!(h.state().status.contains("Undo goes back to V1"));
        assert!(h.state().status.contains("Export Diagnostic Bundle"));
        undo(&mut h);
        assert_eq!(version(&h), ProcessVersion::V1, "{why}");
        assert!(!shown(&h), "{why}: already used");
    }
}

#[test]
fn accepting_then_cancelling_does_not_ask_again() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, _) = develop(preview);
        click(&mut h, TRY);
        click(&mut h, "Cancel");
        assert_eq!(version(&h), ProcessVersion::V1, "{why}");
        assert!(!shown(&h), "{why}");
        assert_eq!(saved(&h).extra[DISMISS], true, "{why}");
    }
}

#[test]
fn hidden_behind_tools_and_dialogs() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, _) = develop(preview);
        h.state_mut().enter_crop_mode();
        settle(&mut h);
        assert!(!shown(&h), "{why}: crop");
        h.state_mut().cancel_crop();
        h.state_mut()
            .set_develop_tool_mode(crate::DevelopToolMode::Edit);
        settle(&mut h);
        assert!(shown(&h), "{why}");
        h.state_mut().enter_mask_mode();
        settle(&mut h);
        assert!(!shown(&h), "{why}: masking");
        h.state_mut().exit_mask_mode();
        settle(&mut h);
        assert!(shown(&h), "{why}");
        h.state_mut().open_export_dialog();
        settle(&mut h);
        assert!(h.state().export_flow.dialog.is_some());
        assert!(!shown(&h), "{why}: export");
    }
}

#[test]
fn keyboard_and_screen_reader_can_use_it_without_losing_shortcuts() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, _) = develop(preview);
        assert!(h.ctx.memory(|m| m.focused()).is_none(), "{why}: focus");
        let live = h.get_by_label(TITLE).accesskit_node().live();
        assert_eq!(live, egui::accesskit::Live::Polite, "{why}");

        // A Develop shortcut still works with the invitation up.
        press(&mut h, Key::Num3);
        let rated = h.state().session.active_id().unwrap();
        assert_eq!(h.state().asset(rated).unwrap().cull.rating, 3, "{why}");

        focus(&mut h, Role::Button, "Not now");
        press(&mut h, Key::Tab);
        assert!(h
            .get_by_label("Never show again")
            .accesskit_node()
            .is_focused());
        focus(&mut h, Role::Button, TRY);
        press(&mut h, Key::Enter);
        assert!(h.query_by_label(OLDER).is_some(), "{why}");
        press(&mut h, Key::Escape);
        assert_eq!(version(&h), ProcessVersion::V1, "{why}");
    }
}

#[test]
fn stays_over_the_photo_and_leaves_small_windows_alone() {
    for preview in UIS {
        for (width, height) in [(1600., 1400.), (1100., 750.), (800., 600.), (480., 360.)] {
            let at = format!("{} at {width}x{height}", name(preview));
            let (mut h, _) = develop(preview);
            h.set_size(egui::vec2(width, height));
            settle(&mut h);
            if !shown(&h) {
                assert!(width < 800., "{at}");
                continue;
            }
            let card = [TITLE, TRY, "Not now", "Never show again"]
                .map(|label| h.get_by_label(label).rect())
                .into_iter()
                .reduce(|a, b| a.union(b))
                .unwrap();
            assert!(h.ctx.content_rect().contains_rect(card), "{at}: {card:?}");
            let controls: &[&str] = if preview {
                &["Back", "File", "Photos", "Scopes", "Adjust", "Rate"]
            } else {
                &["Exposure", "Library", "0.arw"]
            };
            for label in controls {
                for node in h.query_all_by_label(label) {
                    assert!(!card.intersects(node.rect()), "{at}: covers {label}");
                }
            }
        }
    }
}

#[test]
fn screenshots_728() {
    let out = std::path::PathBuf::from(
        "C:/Users/Andriy/AppData/Local/Temp/claude/s/456284557114/scratchpad/728",
    );
    std::fs::create_dir_all(&out).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("sample.dng");
    let (w, h_) = (640u32, 424u32);
    let samples: Vec<u16> = (0..w * h_)
        .map(|i| (((i % w) * 40 + (i / w) * 30) % 30000 + 2000) as u16)
        .collect();
    std::fs::write(&path, rpe_core::test_support::mosaic_dng(w, h_, &samples)).unwrap();
    for preview in UIS {
        for (width, height) in [(1400., 900.), (800., 600.)] {
            let (mut app, _) = crate::smoke_helpers::app_with_asset_path(&path);
            app.session.enter_module(Module::Develop);
            app.settings_flow.settings = settings::Settings::default();
            app.settings_flow.settings.auto_check_updates = false;
            app.settings_flow.settings_path = Some(folder.path().join("settings.json"));
            app.catalog_flow.preferences_path = None;
            let mut frame = eframe::Frame::_new_kittest();
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(width, height))
                .wgpu()
                .build_ui_state(move |ui, app: &mut RpeApp| app.ui(ui, &mut frame), app);
            crate::configure_egui(&h.ctx);
            crate::v2::enable(&h.ctx, preview);
            settle(&mut h);
            if !preview {
                click(&mut h, "Not now");
            }
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                h.step();
            }
            let ui = if preview { "new-ui" } else { "classic-ui" };
            let name = format!("{ui}-{width}x{height}.png");
            h.render().unwrap().save(out.join(name)).unwrap();
        }
    }
}
