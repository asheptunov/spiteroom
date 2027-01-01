//! Classic UI must not draw New UI's round glass buttons, pill switches or
//! rounded cards. This looks at the shapes on screen, so it also catches a
//! screen that draws them itself instead of using a shared control.
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_in_develop, app_with_photos};
use crate::*;
use egui::{Color32, Key, Shape};
use egui_kittest::kittest::Queryable;
use rpe_core::ProcessVersion;

/// egui rounds its own windows and menus by 6 points or less. The largest dot
/// that Classic UI draws is the 8-point one of a color label.
fn round_shapes(shape: &Shape, found: &mut Vec<String>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| round_shapes(s, found)),
        Shape::Rect(r) => {
            let c = r.corner_radius;
            let radius = c.nw.max(c.ne).max(c.sw).max(c.se);
            let drawn = r.fill != Color32::TRANSPARENT || r.stroke.width > 0.;
            if radius > 6 && drawn && r.rect.height() > 12. {
                found.push(format!("corner radius {radius} at {:?}", r.rect));
            }
        }
        Shape::Circle(c) if c.radius > 8. && c.fill != Color32::TRANSPARENT => {
            found.push(format!("disc of radius {} at {:?}", c.radius, c.center));
        }
        _ => {}
    }
}

const SCREENS: &[&str] = &[
    "library",
    "editor",
    "crop",
    "masks",
    "interface settings",
    "keybinding settings",
    "update settings",
    "agent settings",
    "support settings",
    "reset keybindings",
    "catalog settings",
    "about",
    "import",
    "export",
    "diagnostics",
    "integrity",
    "tags",
    "delete tag",
    "delete photos",
    "remove folder",
    "choose the original",
    "rename",
    "copy edits",
    "use V2",
    "message",
    "crash notice",
    "crash report",
];

fn settings(app: &mut RpeApp, tab: SettingsTab) {
    app.open_settings_overlay();
    app.overlays.settings.as_mut().unwrap().tab = tab;
}

fn crash() -> crate::panic_recovery::PanicRecoveryFlow {
    let log = rpe_intake::PanicLog {
        file_name: "panic-test.json".into(),
        capture: None,
        problem: Some("Unreadable".into()),
    };
    let (flow, commands, events) = crate::panic_recovery::PanicRecoveryFlow::hand_driven(vec![log]);
    // The worker's other end has to outlive the screen.
    std::mem::forget((commands, events));
    flow
}

fn open(screen: &str, preview: bool) -> App {
    let (mut app, id) = if screen == "library" {
        let (mut app, ids) = app_with_photos(3);
        app.session.enter_module(Module::Library);
        (app, ids[0])
    } else {
        app_in_develop()
    };
    if screen == "use V2" {
        app.develop.working_mut().process_version = ProcessVersion::V1;
        app.develop.history.settled = app.develop.working().clone();
    }
    app.add_tag_to_targets("Holiday");
    let mut h = launch(app, preview);
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    match screen {
        "library" | "editor" => {}
        "crop" => press(&mut h, Key::R),
        "masks" => {
            app.enter_mask_mode();
            app.start_geometry_mask(MaskGeometry::Linear {
                start: [0.3, 0.3],
                end: [0.6, 0.6],
            });
        }
        "interface settings" => settings(app, SettingsTab::Interface),
        "keybinding settings" => settings(app, SettingsTab::Keybindings),
        "update settings" => settings(app, SettingsTab::Updates),
        "agent settings" => settings(app, SettingsTab::Agents),
        "support settings" => settings(app, SettingsTab::Support),
        "reset keybindings" => {
            settings(app, SettingsTab::Keybindings);
            app.overlays.settings.as_mut().unwrap().confirm = Some(SettingsConfirm::ResetDefaults);
        }
        "catalog settings" => app.catalog_flow.settings_open = true,
        "about" => app.overlays.about = true,
        "import" => app.open_import_overlay(),
        "export" => app.open_export_dialog_for(vec![id]),
        "diagnostics" => app.open_diagnostics_overlay(),
        "integrity" => app.open_integrity_overlay(),
        "tags" => app.open_manage_tags_overlay(),
        "delete tag" => {
            app.open_manage_tags_overlay();
            settle(&mut h);
            h.get_by_label("Delete").click();
        }
        "delete photos" => app.open_delete_prompt_for(vec![id]),
        "remove folder" => {
            app.overlays.hide_folder_prompt = Some(overlays::HideFolderPrompt {
                filter: rpe_catalog::FolderFilter::Unknown,
                label: "Photos".into(),
                ids: vec![id],
            })
        }
        "choose the original" => {
            let target = rpe_catalog::relink::RelinkExpectedTarget::capture(
                &app.session.catalog.get(id).unwrap().unwrap(),
            );
            app.overlays.relink_choices.push(overlays::RelinkChoice {
                target,
                paths: vec!["one/a.arw".into(), "two/a.arw".into()],
            });
        }
        "rename" => app.overlays.rename.dialog = Some(ui_rename::Dialog::new(Path::new("a.arw"))),
        "copy edits" => {
            app.develop.working_mut().exposure = 1.;
            transfer::run(app, &ctx, id, true);
        }
        "use V2" => {
            if preview {
                click(&mut h, "Adjust");
                click(&mut h, "Color adjustments");
            }
            h.get_by_label("Upgrade to V2…").click();
        }
        "message" => app.status = "Could not save the file".into(),
        "crash notice" => app.support_flow.panic_recovery = crash(),
        "crash report" => {
            app.support_flow.panic_recovery = crash();
            settle(&mut h);
            h.get_by_label("Review…").click();
        }
        other => panic!("{other} has no setup"),
    }
    settle(&mut h);
    // New UI lights the edge of a card under the pointer.
    h.event(egui::Event::PointerMoved(egui::pos2(800., 700.)));
    settle(&mut h);
    h
}

fn found(h: &App) -> Vec<String> {
    let mut found = Vec::new();
    for clipped in &h.output().shapes {
        if clipped.clip_rect.is_positive() {
            round_shapes(&clipped.shape, &mut found);
        }
    }
    found
}

#[test]
fn classic_ui_shows_no_new_ui_controls() {
    let mut leaks = Vec::new();
    for &screen in SCREENS {
        let h = open(screen, false);
        for leak in found(&h) {
            leaks.push(format!("{screen}: {leak}"));
        }
        // The same check has to notice the same screen in New UI.
        assert!(!found(&open(screen, true)).is_empty(), "{screen} in New UI");
    }
    assert!(leaks.is_empty(), "{leaks:#?}");
}

/// The words that replace New UI's icons have to be on the buttons.
#[test]
fn classic_catalog_settings_names_its_buttons() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("photos.rpedb")).unwrap();
    let mut h = launch(RpeApp::new(catalog), false);
    h.state_mut().catalog_flow.settings_open = true;
    settle(&mut h);
    assert_eq!(found(&h), Vec::<String>::new());
    for label in ["Copy path", "Refresh backups"] {
        let words = h.get_by_label(label).rect();
        assert!(words.width() > 50., "{label} has no words");
        for folder in h.query_all_by_label(ui_catalog::folder()) {
            assert!(!words.intersects(folder.rect()), "{label} is covered");
        }
    }
}
