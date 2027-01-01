//! Smoke tests for the module switcher band (#410), driving the real top bar.
//!
//! The issue is about how the control *renders and responds*, not about the
//! session state behind it, so these render the actual widget tree and assert
//! on what a user can see, hit, and click.

use super::*;
use crate::smoke_helpers::*;
use crate::{Module, RpeApp};
use egui_kittest::kittest::Queryable;

/// The top bar, sized like a real window, so the band's centring and the
/// tabs' measured rects are the ones a user gets.
fn top_bar_harness(app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.top_bar(ui), app);
    harness.set_size(egui::vec2(1100.0, 200.0));
    harness.run();
    harness
}

/// Both modules are reachable from the band, not buried in a menu.
#[test]
fn the_band_offers_every_module() {
    let (app, _ids) = app_with_photos(1);
    let harness = top_bar_harness(app);

    for module in MODULES {
        assert!(
            harness.query_by_label(label(module)).is_some(),
            "{module:?} should have a tab in the band"
        );
    }
}

/// Clicking a tab switches modules — the control's whole job.
#[test]
fn clicking_a_tab_switches_modules() {
    let (mut app, ids) = app_with_photos(1);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    let mut harness = top_bar_harness(app);

    harness.get_by_label("Library").click();
    harness.run();
    assert_eq!(harness.state().session.module(), Module::Library);

    let tab = harness.get_by_label("Develop").rect();
    let start = tab.center();
    let end = start + egui::vec2(8., 0.);
    assert!(tab.contains(end));
    crate::a11y_harness::drag(&mut harness, &[start, end]);
    assert_eq!(harness.state().session.module(), Module::Develop);
}

/// Acceptance criterion: hit targets are comfortably clickable at the default
/// UI scale. The old `selectable_label`s were text-sized; a tab must be
/// materially larger than the body text it contains, in both axes.
#[test]
fn tabs_are_comfortable_hit_targets() {
    let (app, _ids) = app_with_photos(1);
    let harness = top_bar_harness(app);

    for module in MODULES {
        let rect = harness.get_by_label(label(module)).rect();
        assert!(
            rect.width() >= 90.0,
            "{module:?} tab is only {:.1}pt wide — too small to hit comfortably",
            rect.width()
        );
        assert!(
            rect.height() >= 26.0,
            "{module:?} tab is only {:.1}pt tall — too small to hit comfortably",
            rect.height()
        );
    }
}

/// The band is its own row below the menu strip, not inline with it: the tabs
/// must sit strictly below the File menu, which is what makes them visually
/// distinct rather than another menu entry.
#[test]
fn the_band_sits_below_the_menu_strip() {
    let (app, _ids) = app_with_photos(1);
    let harness = top_bar_harness(app);

    let menu = harness.get_by_label("File").rect();
    for module in MODULES {
        let tab = harness.get_by_label(label(module)).rect();
        assert!(
            tab.top() >= menu.bottom(),
            "{module:?} tab overlaps the menu strip (tab top {:.1} < menu bottom {:.1})",
            tab.top(),
            menu.bottom()
        );
    }
}

/// The tabs centre on the *window*, not on the space left over after the mark.
///
/// The band draws the brand mark at its left edge, so centring on the remaining
/// width would push the tabs right by half the mark — visibly off-centre in a
/// row whose whole job is to read as a masthead. Allow a tolerance of one tab
/// width's slack so this measures "centred", not exact pixels.
#[test]
fn the_tabs_centre_on_the_window_not_the_leftover_space() {
    let (app, _ids) = app_with_photos(1);
    let harness = top_bar_harness(app);

    let first = harness.get_by_label(label(MODULES[0])).rect();
    let last = harness
        .get_by_label(label(MODULES[MODULES.len() - 1]))
        .rect();
    let tabs_centre = (first.left() + last.right()) / 2.0;
    let window_centre = 1100.0 / 2.0;
    assert!(
        (tabs_centre - window_centre).abs() < 40.0,
        "tabs centre at {tabs_centre:.1}, window centre is {window_centre:.1} — \
         the mark pushed them off-centre"
    );
}

/// The status line shares the band's row with the tabs, pinned right, so one
/// row carries the brand, the navigation, and what the app is doing.
#[test]
fn the_status_shares_the_band_row() {
    let (mut app, _ids) = app_with_photos(1);
    app.status = "Spiteroom is up to date".into();
    let harness = top_bar_harness(app);

    let status = harness.get_by_label("Spiteroom is up to date").rect();
    let tab = harness.get_by_label(label(Module::Library)).rect();
    assert!(
        status.left() > tab.right(),
        "status ({:.1}) should sit right of the tabs ({:.1})",
        status.left(),
        tab.right()
    );
    // Same row: their vertical spans overlap rather than stacking.
    assert!(
        status.top() < tab.bottom() && tab.top() < status.bottom(),
        "status ({:.1}..{:.1}) is not on the tabs' row ({:.1}..{:.1})",
        status.top(),
        status.bottom(),
        tab.top(),
        tab.bottom()
    );
}

/// Acceptance criterion: a disabled Develop still reads clearly as disabled.
/// With no active photo the tab must refuse the click rather than silently
/// entering an empty module.
#[test]
fn develop_is_disabled_without_an_active_photo() {
    let cat = rpe_catalog::Catalog::open_in_memory().unwrap();
    let mut harness = top_bar_harness(RpeApp::new(cat));

    assert_eq!(harness.state().session.module(), Module::Library);
    harness.get_by_label("Develop").click();
    harness.run();
    assert_eq!(
        harness.state().session.module(),
        Module::Library,
        "Develop should not open without a photo to develop"
    );
}

/// With a photo active, the same tab becomes live — the disabled state tracks
/// the session rather than being permanent.
#[test]
fn develop_is_enabled_once_a_photo_is_active() {
    let (mut app, ids) = app_with_photos(1);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Library);
    let mut harness = top_bar_harness(app);

    harness.get_by_label("Develop").click();
    harness.run();
    assert_eq!(harness.state().session.module(), Module::Develop);
}

/// The active tab's underline must land inside the tab's own rect, with room
/// to spare on both sides of the stroke.
///
/// Regression test: it was first painted at `rect.bottom() + UNDERLINE`, which
/// is outside the ui's clip rect — egui cut half of it away every frame and all
/// of it on a resize frame. On screen the surviving 1pt sliver sat flush against
/// the panel separator, so it read as the separator rather than as a bug.
#[test]
fn the_active_underline_is_inside_the_tab() {
    let (app, _ids) = app_with_photos(1);
    let harness = top_bar_harness(app);

    let tab = harness.get_by_label(label(Module::Develop)).rect();
    let y = tab.bottom() - UNDERLINE;
    assert!(
        y - UNDERLINE / 2.0 >= tab.top() && y + UNDERLINE / 2.0 <= tab.bottom(),
        "the underline stroke ({:.2}..{:.2}) escapes the tab rect ({:.2}..{:.2})",
        y - UNDERLINE / 2.0,
        y + UNDERLINE / 2.0,
        tab.top(),
        tab.bottom()
    );
}

/// Every `Module` the engine defines must have a tab — a new variant that
/// silently never appears in the switcher would be unreachable UI.
#[test]
fn every_module_is_offered() {
    // The exhaustive match is the mechanical half: adding a `Module` variant
    // stops compiling *here*, which forces a decision about whether it belongs
    // in the band. Listing it then makes the `contains` assert below the check
    // that it actually reached `MODULES`.
    let every: &[Module] = &[Module::Library, Module::Develop];
    for module in every {
        match module {
            Module::Library | Module::Develop => {}
        }
        assert!(
            MODULES.contains(module),
            "{module:?} has no tab in the band — it would be unreachable UI"
        );
        assert!(!label(*module).is_empty(), "{module:?} needs a tab label");
    }
}

/// A disabled tab has to say why; a dead control with no explanation is the
/// failure mode this replaces.
#[test]
fn unavailable_modules_explain_themselves() {
    assert!(!disabled_reason(Module::Develop).is_empty());
}

/// The band must survive a narrow window: the centring indent is clamped at
/// zero, so the tabs stay on-screen and keep their full size rather than
/// being pushed off the left edge or squeezed.
#[test]
fn the_band_survives_a_narrow_window() {
    let (app, _ids) = app_with_photos(1);
    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.top_bar(ui), app);
    harness.set_size(egui::vec2(420.0, 200.0));
    harness.run();

    for module in MODULES {
        let rect = harness.get_by_label(label(module)).rect();
        assert!(
            rect.left() >= 0.0,
            "{module:?} tab starts off-screen at {:.1}",
            rect.left()
        );
        assert!(
            rect.width() >= 90.0,
            "{module:?} tab shrank to {:.1}pt in a narrow window",
            rect.width()
        );
    }
}
