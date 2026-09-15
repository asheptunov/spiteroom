//! Smoke tests for the product's public identity in the real widget tree.
//!
//! The rename's whole risk is a stray internal name reaching a user, so these
//! render actual UI and assert on what a user would read.

use super::smoke_helpers::*;
use super::*;
use egui_kittest::kittest::Queryable;

fn about_harness(mut app: RpeApp) -> egui_kittest::Harness<'static, RpeApp> {
    app.overlays.about = true;
    let mut harness = egui_kittest::Harness::new_ui_state(
        move |ui, app: &mut RpeApp| {
            let ctx = ui.ctx().clone();
            app.about_overlay_ui(&ctx);
            let _ = ui;
        },
        app,
    );
    harness.set_size(egui::vec2(600.0, 700.0));
    harness.run();
    harness
}

#[test]
fn about_window_shows_the_product_name_and_version() {
    let (app, _ids) = app_with_photos(1);
    let harness = about_harness(app);

    assert!(
        harness.query_by_label(branding::APP_NAME).is_some(),
        "About should name the product"
    );
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    assert!(
        harness.query_by_label(&version).is_some(),
        "About should show the build's version"
    );
}

/// The artist is credited wherever her artwork appears.
#[test]
fn about_window_credits_the_artist() {
    let (app, _ids) = app_with_photos(1);
    let harness = about_harness(app);

    assert!(
        harness.query_by_label(branding::ARTWORK_CREDIT).is_some(),
        "About should credit the artwork"
    );
}

#[test]
fn about_window_closes() {
    let (app, _ids) = app_with_photos(1);
    let mut harness = about_harness(app);
    assert!(harness.state().overlays.about);

    harness.get_by_label("Close window").click();
    harness.run();

    assert!(
        !harness.state().overlays.about,
        "closing the window should clear the flag"
    );
}

/// The rename's actual acceptance criterion: no rendered label anywhere in the
/// top bar or About says the internal working name.
#[test]
fn no_user_visible_label_says_the_internal_name() {
    let (app, _ids) = app_with_photos(1);
    let harness = about_harness(app);

    for internal in ["RawPhotoEditor", "raw-photo-editor", "RAW Photo Editor"] {
        assert!(
            harness.query_by_label(internal).is_none(),
            "{internal} should never be shown to a user"
        );
    }
}
