use super::*;
use crate::smoke_helpers::{app_with_photos, primary_clicks};
use egui_kittest::{kittest::Queryable, Harness};

fn gallery(mut app: RpeApp) -> Harness<'static, RpeApp> {
    app.session.enter_module(Module::Library);
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            app.sync_working();
            app.handle_keys(ui.ctx());
            workspace(app, ui);
        },
        app,
    );
    h.set_size(vec2(1280., 820.));
    h.run();
    h
}

#[test]
fn back_restores_grid_and_preserves_edits() {
    let (mut app, _) = app_with_photos(64);
    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Unrated),
        ..Default::default()
    });
    let first = app.visible_asset_ids()[0];
    let mut h = gallery(app);
    let point = pos2(168., 160.);
    h.event(egui::Event::PointerMoved(point));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        phase: egui::TouchPhase::Move,
        delta: vec2(0., -400.),
        modifiers: Default::default(),
    });
    for _ in 0..40 {
        h.step();
    }
    primary_clicks(&mut h, point, 2);
    assert_eq!(h.state().session.module(), Module::Develop);
    let id = h.state().session.active_id().unwrap();
    assert_ne!(id, first);
    let name = h.state().asset(id).unwrap().display_name();
    h.get_by_label(&name);
    h.state_mut().develop.working_mut().shadows = 36.;
    h.state_mut().stage_working(DevelopAction::Auto);
    h.state_mut().set_flag(id, Flag::Pick);
    h.step();
    h.key_press(egui::Key::ArrowRight);
    h.run();
    assert_ne!(h.state().session.active_id(), Some(id));
    h.step();
    assert_eq!(h.state().develop.working().shadows, 0.);
    h.key_press(egui::Key::ArrowLeft);
    h.run();
    assert_eq!(h.state().asset(id).unwrap().cull.flag, Flag::Pick);
    h.step();
    assert_eq!(h.state().develop.working().shadows, 36.);
    h.get_by_label("← Back").click();
    h.run();
    assert_eq!(h.state().session.module(), Module::Library);
    h.get_by_label("Library");
    assert_eq!(h.state().session.active_id(), Some(id));
    assert!(h.state().browse.cull_filter().is_active());
    primary_clicks(&mut h, point, 2);
    assert_eq!(h.state().session.active_id(), Some(id));
    assert_eq!(h.state().session.module(), Module::Develop);
}

#[test]
fn file_menu_switches_workspace_without_replacing_the_catalog() {
    let (app, ids) = app_with_photos(2);
    let mut h = gallery(app);
    h.get_by_label("File").click();
    h.run();
    h.get_by_label("Try Spiteroom 2.0").click();
    h.run();
    assert!(enabled(&h.ctx));
    h.get_by_label("File").click();
    h.run();
    h.get_by_label("Use classic workspace").click();
    h.run();
    assert!(!enabled(&h.ctx));
    assert_eq!(h.state().session.active_id(), Some(ids[0]));
}

#[test]
fn empty_library_offers_import() {
    let h = gallery(RpeApp::new(Catalog::open_in_memory().unwrap()));
    h.get_by_label("Your library is empty");
    h.get_by_label("Import photos…");
}
