use super::*;
use egui::{Context, Id, Ui};
use serde_json::json;

const DEFAULT: &str = "preview_default";
const DISMISS: &str = "preview_dismissed";
const CLASSIC: &str = "Classic UI";
const NEW: &str = "New UI";

pub(crate) fn preferred(app: &RpeApp) -> bool {
    startup(&app.settings_flow.settings)
}
// Classic UI remains the default until 1.0. Only a saved choice or an
// explicit --v2 launch opts into New UI, including recovery.
pub(crate) fn startup(prefs: &settings::Settings) -> bool {
    prefs
        .extra
        .get(DEFAULT)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub(crate) fn save(app: &mut RpeApp, key: &str, value: bool) {
    let old = app
        .settings_flow
        .settings
        .extra
        .insert(key.to_owned(), json!(value));
    if let Err(e) = app.persist_settings() {
        let extra = &mut app.settings_flow.settings.extra;
        if let Some(v) = old {
            extra.insert(key.to_owned(), v);
        } else {
            extra.remove(key);
        }
        app.status = format!("Could not save interface preference. {e}");
    }
}
pub(crate) fn controls(app: &mut RpeApp, ui: &mut Ui, clean: bool) -> bool {
    let preview = v2::enabled(ui.ctx());
    let old = preferred(app);
    let mut choice = old;
    let mut clicked = false;
    ui.horizontal_wrapped(|ui| {
        ui.label("Default on startup");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let switch = ui.add_enabled(
                clean,
                egui::Button::new(if preview {
                    "Switch to Classic UI"
                } else {
                    "Try New UI"
                }),
            );
            clicked = crate::mouse_click::clicked(&switch);

            crate::v2::dropdown("startup interface")
                .selected_text(if old { NEW } else { CLASSIC })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut choice, false, CLASSIC);
                    ui.selectable_value(&mut choice, true, NEW);
                });
        });
    });
    if old != choice {
        save(app, DEFAULT, choice);
    }
    if !clean {
        crate::v2::note(ui, "Apply changes before switching interfaces.");
    }
    ui.add_space(12.);
    clicked
}
pub(crate) fn switch(app: &mut RpeApp, ctx: &Context) {
    app.review = Default::default();
    ctx.data_mut(|d| d.insert_temp(Id::new(DISMISS), true));
    v2::enable(ctx, !v2::enabled(ctx));
    ctx.request_repaint();
}
/// Whether the New UI invitation is up. It goes before any other invitation.
pub(crate) fn pending(app: &RpeApp, ctx: &Context) -> bool {
    !(v2::enabled(ctx)
        || app.overlays.settings.is_some()
        || app.import_flow.overlay.is_some()
        || app.settings_flow.settings.extra.get(DISMISS) == Some(&json!(true))
        || ctx.data(|d| d.get_temp::<bool>(Id::new(DISMISS)).unwrap_or(false)))
}
pub(crate) fn toast(app: &mut RpeApp, ctx: &Context) {
    if !pending(app, ctx) {
        return;
    }
    egui::Area::new(Id::new("preview invitation")).order(egui::Order::Foreground)
 .anchor(egui::Align2::RIGHT_BOTTOM,egui::vec2(-18.,-36.)).show(ctx,|ui|{
 egui::Frame::popup(ui.style()).inner_margin(16).show(ui,|ui|{
 ui.set_width((ctx.content_rect().width()-80.).clamp(180.,370.));
 ui.strong(NEW);
 ui.label("New UI will become the default in version 1.0. You can switch back in Settings > Interface.");
 ui.add_space(6.);
 ui.horizontal_wrapped(|ui|{
 if crate::mouse_click::button(ui, "Try it now"){switch(app,ctx);}
 if crate::mouse_click::button(ui, "Not now"){ctx.data_mut(|d|d.insert_temp(Id::new(DISMISS),true));}
 if ui.button("Never show again").clicked(){save(app,DISMISS,true);}
 });
 });
 });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_is_classic_including_old_preferences() {
        assert!(!startup(&settings::Settings::default()));
        let mut prefs = settings::Settings::default();
        prefs.extra.insert(DISMISS.into(), true.into());
        assert!(!startup(&prefs));
        prefs.extra.insert(DEFAULT.into(), true.into());
        assert!(startup(&prefs));
    }
    #[test]
    fn startup_and_current_ui_are_independent() {
        let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        app.settings_flow.settings_path = Some(path.clone());
        app.settings_flow.settings = crate::settings::Settings::default();
        let ctx = Context::default();
        switch(&mut app, &ctx);
        assert!(v2::enabled(&ctx) && !preferred(&app));
        save(&mut app, DEFAULT, true);
        save(&mut app, DISMISS, true);
        switch(&mut app, &ctx);
        app.settings_flow.settings = crate::settings::Settings::load_from(&path);
        assert!(preferred(&app) && !v2::enabled(&ctx));
        assert_eq!(app.settings_flow.settings.extra[DISMISS], true);
    }
}
