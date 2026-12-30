//! #601: the New UI with no mouse. Lenses stay up while keys arrive, Tab
//! reaches only controls that can be seen, and dialogs keep the keyboard.
use super::*;
use crate::a11y_harness::*;
use crate::smoke_helpers::{app_with_asset_path, app_with_photos};
use egui::{accesskit::Role, vec2, Event, Key, Modifiers};
use egui_kittest::kittest::{NodeT, Queryable};

/// One key with no idle time around it, as when it is held down.
fn tap(h: &mut App, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        h.input_mut().modifiers = modifiers;
        h.event(Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        });
        h.step();
    }
    h.input_mut().modifiers = Modifiers::NONE;
}

fn idle(h: &mut App) {
    h.run_steps(16);
}

fn visibility(h: &App) -> f32 {
    crate::v2_glass::visibility(&h.ctx)
}

fn focused(h: &App) -> Option<(Role, String)> {
    h.root()
        .children_recursive()
        .find(|n| n.accesskit_node().is_focused())
        .map(|n| {
            let node = n.accesskit_node();
            let label = node.label().or_else(|| node.value()).unwrap_or_default();
            (node.role(), label)
        })
}

/// Press Tab until focus comes round. Every stop must have a name, lie in the
/// window and keep the lenses up.
fn cycle(h: &mut App, modifiers: Modifiers) -> Vec<String> {
    let mut seen: Vec<(egui::Id, String)> = vec![];
    for _ in 0..200 {
        tap(h, Key::Tab, modifiers);
        h.step();
        let Some(id) = h.ctx.memory(|m| m.focused()) else {
            panic!("Tab left nothing focused after {:?}", seen.last());
        };
        if seen.first().is_some_and(|first| first.0 == id) {
            return seen.into_iter().map(|s| s.1).collect();
        }
        let stop = focused(h);
        let response = h.ctx.read_response(id).expect("a focused widget");
        let after = seen.last().map(|s| s.1.clone());
        assert!(
            h.ctx.content_rect().intersects(response.interact_rect)
                && response.interact_rect.is_positive(),
            "{stop:?} is off screen, after {after:?}"
        );
        assert!(visibility(h) > 0.99, "lenses faded at {stop:?}");
        let (role, label) = stop.unwrap_or_else(|| panic!("an unnamed stop after {after:?}"));
        assert!(
            !label.is_empty() || matches!(role, Role::Slider | Role::SpinButton),
            "an unnamed {role:?} after {after:?}"
        );
        seen.push((id, label));
    }
    panic!("focus never came round: {seen:?}");
}

#[track_caller]
fn has(stops: &[String], wanted: &[&str]) {
    for label in wanted {
        assert!(
            stops.iter().any(|s| s == label),
            "no {label:?} in {stops:?}"
        );
    }
}

fn gallery(n: usize) -> (App, Vec<AssetId>) {
    let (mut app, ids) = app_with_photos(n);
    app.session.enter_module(Module::Library);
    (launch(app, true), ids)
}

const GALLERY: [&str; 4] = ["File", "Browse", "Filter", "Properties"];
const DEVELOP: [&str; 6] = ["Back", "File", "Info", "Scopes", "Adjust", "Photos"];

#[test]
fn tab_and_shift_tab_reach_every_lens_from_a_faded_gallery() {
    let (mut h, _) = gallery(3);
    idle(&mut h);
    assert!(visibility(&h) < 0.01, "no input, no lenses");
    let forward = cycle(&mut h, Modifiers::NONE);
    has(&forward, &GALLERY);
    let back = cycle(&mut h, Modifiers::SHIFT);
    // The photos do not exist. A background check adds that to their labels,
    // possibly between the two rounds.
    let sorted = |stops: Vec<String>| {
        let mut names: Vec<String> = stops
            .iter()
            .map(|s| s.trim_end_matches(", file not found").to_string())
            .collect();
        names.sort();
        names
    };
    assert_eq!(sorted(forward), sorted(back));
}

#[test]
fn tab_reaches_back_and_file_in_develop_and_the_controls_of_a_pinned_lens() {
    let (app, _) = app_with_photos(3);
    let mut h = launch(app, true);
    idle(&mut h);
    assert!(visibility(&h) < 0.01);
    has(&cycle(&mut h, Modifiers::NONE), &DEVELOP);
    click(&mut h, "Adjust");
    click(&mut h, "Keep open");
    idle(&mut h);
    let stops = cycle(&mut h, Modifiers::NONE);
    // The panel stands in for the Adjust lens that it replaced.
    has(&stops, &["Back", "File", "Info", "Scopes", "Photos"]);
    has(&stops, &["Close", "Unpin", "Exposure"]);
    has(&cycle(&mut h, Modifiers::SHIFT), &["Back", "File", "Close"]);
}

#[test]
fn a_lens_that_replaces_its_button_takes_focus() {
    for lens in ["Filter", "Properties"] {
        let (mut h, _) = gallery(2);
        let on = |h: &App, wanted: &str| {
            assert!(
                matches!(focused(h), Some((_, label)) if label == wanted),
                "{lens}: {:?}",
                focused(h)
            );
        };
        // Closing the panel hands focus back, by its button or by Escape.
        for close in [Key::Enter, Key::Escape] {
            focus(&mut h, Role::Button, lens);
            press(&mut h, Key::Enter);
            on(&h, "Close");
            press(&mut h, close);
            settle(&mut h);
            on(&h, lens);
        }
    }
}

#[test]
fn a_focused_header_button_holds_the_lenses_and_idle_input_does_not() {
    let (app, _) = app_with_photos(2);
    let mut h = launch(app, true);
    focus(&mut h, Role::Button, "File");
    idle(&mut h);
    assert!(visibility(&h) > 0.99);
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    idle(&mut h);
    assert!(visibility(&h) < 0.01);
    // Any key restarts the timer, a shortcut as much as Tab.
    tap(&mut h, Key::ArrowRight, Modifiers::NONE);
    h.step();
    assert!(visibility(&h) > 0.99);
}

#[test]
fn settings_keeps_tab_to_itself_and_reaches_its_subsections() {
    let (mut h, ids) = gallery(3);
    h.state_mut().open_settings_overlay();
    h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Interface;
    settle(&mut h);
    let stops = cycle(&mut h, Modifiers::NONE);
    has(
        &stops,
        &["Back", "Interface", "Appearance", "Accessibility", "Lenses"],
    );
    for behind in ["File", "Browse", "Filter"] {
        assert!(!stops.iter().any(|s| s == behind), "{behind} in {stops:?}");
    }
    for key in [Key::ArrowRight, Key::ArrowDown, Key::Space, Key::Enter] {
        press(&mut h, key);
    }
    assert_eq!(h.state().session.active_id(), Some(ids[0]));
    assert_eq!(h.state().session.module(), Module::Library);
}

#[test]
fn export_keeps_the_keyboard_and_returns_it_to_the_file_button() {
    let (mut h, ids) = gallery(4);
    focus(&mut h, Role::Button, "File");
    press(&mut h, Key::Enter);
    focus(&mut h, Role::Button, "Export…");
    press(&mut h, Key::Enter);
    assert!(h.state().export_flow.dialog.is_some());
    let stops = cycle(&mut h, Modifiers::NONE);
    has(&stops, &["Close export", "Cancel"]);
    for behind in ["File", "Browse", "Filter"] {
        assert!(!stops.iter().any(|s| s == behind), "{behind} in {stops:?}");
    }
    assert!(!stops.iter().any(|s| s.contains(".arw")), "{stops:?}");
    let selected = h.state().session.active_id();
    for key in [
        Key::ArrowRight,
        Key::ArrowDown,
        Key::ArrowLeft,
        Key::ArrowUp,
    ] {
        for _ in 0..3 {
            press(&mut h, key);
            if let Some((_, label)) = focused(&h) {
                assert!(stops.contains(&label), "{label:?} is behind Export");
            }
        }
    }
    assert_eq!(h.state().session.active_id(), selected);
    assert_eq!(selected, Some(ids[0]));
    press(&mut h, Key::Escape);
    assert!(h.state().export_flow.dialog.is_none());
    settle(&mut h);
    assert!(
        matches!(focused(&h), Some((_, label)) if label == "File"),
        "{:?}",
        focused(&h)
    );
}

#[test]
fn export_without_a_focused_control_leaves_the_selection_alone() {
    let (mut h, ids) = gallery(4);
    h.state_mut().open_export_dialog_for(vec![ids[0]]);
    settle(&mut h);
    for key in [Key::ArrowRight, Key::ArrowDown, Key::Space, Key::Enter] {
        press(&mut h, key);
    }
    assert_eq!(h.state().session.active_id(), Some(ids[0]));
    assert_eq!(h.state().session.module(), Module::Library);
}

fn alt(h: &mut App, key: Key) {
    press_with(h, key, Modifiers::ALT);
}

#[test]
fn alt_arrows_go_back_and_forward() {
    let (app, ids) = app_with_photos(3);
    let mut h = launch(app, true);
    alt(&mut h, Key::ArrowLeft);
    assert_eq!(h.state().session.module(), Module::Library);
    assert_eq!(h.state().session.active_id(), Some(ids[0]));
    alt(&mut h, Key::ArrowRight);
    assert_eq!(h.state().session.module(), Module::Develop);
    assert_eq!(h.state().session.active_id(), Some(ids[0]));
}

#[test]
fn alt_left_from_a_focused_slider_leaves_its_value_alone() {
    for preview in UIS {
        let (app, _) = app_with_photos(3);
        let mut h = launch(app, preview);
        open_adjust(&mut h, preview);
        focus(&mut h, Role::Slider, "Exposure");
        alt(&mut h, Key::ArrowLeft);
        assert_eq!(
            h.state().session.module(),
            Module::Library,
            "{}",
            name(preview)
        );
        assert_eq!(
            h.state().develop.working().exposure,
            0.,
            "{}",
            name(preview)
        );
    }
}

#[test]
fn alt_left_is_ignored_while_typing_and_behind_a_dialog() {
    for preview in UIS {
        let (app, _) = app_with_photos(2);
        let mut h = launch(app, preview);
        h.state_mut().overlays.about = true;
        settle(&mut h);
        alt(&mut h, Key::ArrowLeft);
        assert_eq!(h.state().session.module(), Module::Develop);
    }
    let (app, _) = app_with_photos(2);
    let mut h = launch(app, true);
    click(&mut h, "Rename photo");
    assert!(h.ctx.text_edit_focused());
    alt(&mut h, Key::ArrowLeft);
    assert_eq!(h.state().session.module(), Module::Develop);
}

#[test]
fn an_empty_catalog_and_a_small_window_keep_every_stop_on_screen() {
    let (mut h, _) = {
        let cat = rpe_catalog::Catalog::open_in_memory().unwrap();
        (launch(RpeApp::new(cat), true), ())
    };
    idle(&mut h);
    has(&cycle(&mut h, Modifiers::NONE), &["File", "Browse"]);

    let (mut h, _) = gallery(3);
    h.set_size(vec2(640., 480.));
    idle(&mut h);
    has(&cycle(&mut h, Modifiers::NONE), &GALLERY);
}

#[test]
fn a_photo_with_a_missing_file_can_still_be_left_by_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = app_with_asset_path(&dir.path().join("gone.arw"));
    app.session.enter_module(Module::Develop);
    let mut h = launch(app, true);
    idle(&mut h);
    has(&cycle(&mut h, Modifiers::NONE), &["Back", "File"]);
    alt(&mut h, Key::ArrowLeft);
    assert_eq!(h.state().session.module(), Module::Library);
}

/// A rectangle outlined in the ring's colour around the focused control.
fn ringed(h: &App) -> bool {
    let id = h.ctx.memory(|m| m.focused()).expect("focus");
    let rect = h.ctx.read_response(id).expect("response").rect;
    let ring = [
        egui::Color32::from_rgb(130, 190, 255),
        egui::Color32::from_rgb(0, 90, 200),
    ];
    h.output().shapes.iter().any(|s| {
        matches!(&s.shape, egui::Shape::Rect(r)
            if ring.contains(&r.stroke.color) && r.rect.center().distance(rect.center()) < 1.)
    })
}

#[test]
fn keyboard_focus_is_ringed_on_painted_and_standard_controls_in_both_themes() {
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let (mut h, _) = gallery(2);
        h.ctx.set_theme(theme);
        h.state_mut().open_settings_overlay();
        h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Interface;
        settle(&mut h);
        for _ in 0..12 {
            tap(&mut h, Key::Tab, Modifiers::NONE);
            h.step();
            assert!(ringed(&h), "{theme:?}: no ring on {:?}", focused(&h));
        }
    }
}

#[test]
fn a_panel_kept_open_returns_with_the_next_photo_and_at_launch() {
    let (app, _) = app_with_photos(3);
    let mut h = launch(app, true);
    let pinned = |h: &App| h.query_by_label("Unpin").is_some();
    click(&mut h, "Adjust");
    click(&mut h, "Keep open");
    assert!(pinned(&h));
    click(&mut h, "Back");
    assert!(!pinned(&h), "the Gallery has pins of its own");
    press(&mut h, Key::ArrowRight);
    press(&mut h, Key::Enter);
    assert_eq!(h.state().session.module(), Module::Develop);
    settle(&mut h);
    assert!(pinned(&h), "after Back");

    // At launch the saved layout is read before the New UI is turned on.
    let saved = crate::v2_glass::PanelLayout::current(&h.ctx);
    saved.restore(&h.ctx);
    crate::v2::enable(&h.ctx, true);
    settle(&mut h);
    assert!(pinned(&h), "after launch");

    crate::v2_glass::PanelLayout::default().restore(&h.ctx);
    crate::v2_glass::close(&h.ctx);
    settle(&mut h);
    assert!(!pinned(&h), "after Reset panel layout");
}
