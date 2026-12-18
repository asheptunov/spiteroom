use super::*;
use egui_kittest::{kittest::Queryable, Harness};

#[test]
fn settings_back_and_sections_keep_the_underlying_photo() {
    let (mut app, ids) = crate::smoke_helpers::app_with_photos(1);
    app.open_settings_overlay();
    app.overlays.settings.as_mut().unwrap().tab = SettingsTab::Interface;
    let mut h = Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            if !v2::enabled(ui.ctx()) {
                v2::enable(ui.ctx(), true);
            }
            app.settings_overlay_ui(ui.ctx());
        },
        app,
    );
    h.set_size(egui::vec2(1024., 700.));
    h.run_steps(12);
    h.get_by_label("Flash Develop clipping overlay");
    h.get_by_label("Catalog").click();
    h.run_steps(6);
    h.get_by_label("This catalog is in memory.");
    h.get_by_label("Developer").click();
    h.run_steps(6);
    h.get_by_label("Export Diagnostic Bundle…");
    h.get_by_label(&format!("Version {}", env!("CARGO_PKG_VERSION")));
    h.get_by_label("Back").click();
    h.run_steps(5);
    assert!(h.state().overlays.settings.is_none());
    assert_eq!(h.state().session.active_id(), Some(ids[0]));
}
