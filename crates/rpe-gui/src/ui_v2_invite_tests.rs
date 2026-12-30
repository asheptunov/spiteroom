use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::fake_asset_n;
use crate::Module;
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

fn answer(h: &App) -> Option<bool> {
    rpe_catalog::v2_choice::read(&h.state().session.catalog).unwrap()
}

/// 0.6.1 stopped asking after one photo, and saved that like KEEP.
#[test]
fn a_catalog_with_one_v2_photo_is_still_asked() {
    for preview in UIS {
        for used in [false, true] {
            let (app, ids) = app_with_photos(2);
            if used {
                app.session
                    .catalog
                    .upgrade_process(
                        app.session
                            .catalog
                            .active_develop_version(ids[1])
                            .unwrap()
                            .id,
                    )
                    .unwrap();
            }
            let mut h = start(app, preview);
            assert!(shown(&h), "{}", name(preview));
            let extra = &mut h.state_mut().settings_flow.settings.extra;
            extra.insert(DISMISS.into(), true.into());
            settle(&mut h);
            assert_eq!(shown(&h), used, "{}", name(preview));
        }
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
        assert_eq!(answer(&h), None, "{why}");
        assert!(shown(&develop(preview).0), "{why}: next start");
    }
}

#[test]
fn keep_v1_is_remembered_in_the_catalog() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, ids) = develop(preview);
        click(&mut h, KEEP);
        assert!(!shown(&h), "{why}");
        assert_eq!(answer(&h), Some(false), "{why}");
        assert_eq!(version(&h), ProcessVersion::V1, "{why}");
        h.state_mut().session.set_active(ids[1]);
        settle(&mut h);
        assert!(!shown(&h), "{why}: next photo");
        // Another catalog has its own answer.
        assert!(shown(&develop(preview).0), "{why}");
    }
}

#[test]
fn a_yes_asks_first_and_covers_the_catalog() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, ids) = develop(preview);
        click(&mut h, USE);
        assert_eq!(version(&h), ProcessVersion::V1, "{why}");
        assert!(h.query_by_label(OLDER).is_some(), "{why}: warning");
        assert!(!shown(&h), "{why}: behind the dialog");
        click(&mut h, USE);
        assert_eq!(version(&h), ProcessVersion::V2, "{why}");
        for id in ids {
            let photo = h.state().session.catalog.get(id).unwrap().unwrap();
            assert_eq!(photo.develop.process_version, ProcessVersion::V2);
            assert!(!photo.is_edited(), "{why}");
        }
        assert_eq!(answer(&h), Some(true), "{why}");
        assert!(h.state().status.contains("Switched 2 photos to V2"));
    }
}

/// The question is about photos without edits, whichever photo is open.
#[test]
fn a_yes_leaves_the_open_photo_alone_if_it_has_edits() {
    let (mut h, _) = develop(true);
    h.state_mut().develop.working_mut().exposure = 1.;
    h.state_mut().commit_edit();
    settle(&mut h);
    click(&mut h, USE);
    click(&mut h, USE);
    assert_eq!(answer(&h), Some(true));
    assert_eq!(version(&h), ProcessVersion::V1);
    assert_eq!(h.state().develop.develop_versions.len(), 1);
    assert!(!shown(&h));
}

#[test]
fn accepting_then_cancelling_asks_again_only_after_a_restart() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, _) = develop(preview);
        click(&mut h, USE);
        click(&mut h, "Cancel");
        assert_eq!(version(&h), ProcessVersion::V1, "{why}");
        assert!(!shown(&h), "{why}");
        assert_eq!(answer(&h), None, "{why}");
        assert!(shown(&develop(preview).0), "{why}: next start");
    }
}

#[test]
fn the_route_named_after_switching_exists_in_that_interface() {
    for preview in UIS {
        let why = name(preview);
        let (mut h, _) = develop(preview);
        click(&mut h, USE);
        click(&mut h, USE);
        let said = "use File > Send Feedback.";
        assert!(h.state().status.ends_with(said), "{why}: {said}");
        click(&mut h, "File");
        assert!(h.query_by_label("Send Feedback…").is_some(), "{why}");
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
        assert!(h.get_by_label(KEEP).accesskit_node().is_focused());
        focus(&mut h, Role::Button, USE);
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
                // Classic UI's side panel leaves too little photo at 800.
                let narrow = width < 800. || !preview && width <= 800.;
                assert!(narrow, "{at}");
                continue;
            }
            let card = [TITLE, USE, "Not now", KEEP]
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
