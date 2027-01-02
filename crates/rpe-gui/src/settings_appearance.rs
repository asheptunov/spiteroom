//! Gallery preferences are live, including size shortcuts outside Settings.
//! Keep classic's zoom/theme and the physical monitor scale out of this file.
use crate::{v2, v2_glass::frost, RpeApp};
use egui::{Context, Id, Theme, ThemePreference};
use serde_json::{json, Value};

const VERSION: u64 = 1;

#[derive(Clone, Copy, PartialEq)]
struct Appearance {
    theme: ThemePreference,
    percent: u16,
    blur: bool,
    reduced: bool,
    instant: bool,
    lenses: v2::lenses::Options,
    layout: crate::v2_glass::PanelLayout,
}

impl Appearance {
    fn current(ctx: &Context) -> Self {
        Self {
            theme: ctx.options(|o| o.theme_preference),
            percent: (ctx.zoom_factor() * 100.).round() as u16,
            blur: frost::enabled(ctx),
            reduced: !v2::motion(ctx),
            instant: v2::instant(ctx),
            lenses: v2::lenses::options(ctx),
            layout: crate::v2_glass::PanelLayout::current(ctx),
        }
    }

    fn restore(ctx: &Context, data: &Value) {
        if data["version"].as_u64() != Some(VERSION) {
            return;
        }
        serde_json::from_value::<crate::v2_glass::PanelLayout>(data["panels_v1"].clone())
            .unwrap_or_default()
            .restore(ctx);
        let theme = match data["theme"].as_str() {
            Some("system") => ThemePreference::System,
            Some("light") => ThemePreference::Light,
            _ => ThemePreference::Dark,
        };
        set_theme(ctx, theme);
        v2::lenses::restore(
            ctx,
            serde_json::from_value(data["lenses"].clone()).unwrap_or_default(),
        );
        if let Some(size @ 75..=200) = data["percent"].as_u64() {
            ctx.set_zoom_factor(size as f32 / 100.);
        }
        frost::set_enabled(ctx, data["blur"].as_bool().unwrap_or(true));
        let low = data["reduce_motion"].as_bool().unwrap_or(false);
        ctx.data_mut(|d| {
            d.insert_temp(Id::new("scheme preference"), theme);
            d.insert_temp(Id::new("low motion"), low);
            d.insert_temp(
                Id::new("quick collapse"),
                data["instant"].as_bool().unwrap_or(false),
            );
        });
        for t in [Theme::Dark, Theme::Light] {
            ctx.style_mut_of(t, |s| s.animation_time = if low { 0. } else { 0.21 });
        }
    }

    fn update(self, old: Self, data: &mut Value) -> bool {
        if !data.is_null() && data["version"].as_u64() != Some(VERSION) {
            return false;
        }
        let first = data.is_null();
        data["version"] = json!(VERSION);
        if first || old.theme != self.theme {
            data["theme"] = json!(match self.theme {
                ThemePreference::System => "system",
                ThemePreference::Light => "light",
                ThemePreference::Dark => "dark",
            });
        }
        if first || old.percent != self.percent {
            data["percent"] = json!(self.percent);
        }
        if first || old.blur != self.blur {
            data["blur"] = json!(self.blur);
        }
        if first || old.reduced != self.reduced {
            data["reduce_motion"] = json!(self.reduced);
        }
        if self.layout != old.layout {
            data["panels_v1"] = json!(self.layout);
        }
        if old.lenses != self.lenses {
            data["lenses"] = json!(self.lenses);
        }
        if first || old.instant != self.instant {
            data["instant"] = json!(self.instant);
        }
        true
    }
}

pub(crate) fn set_theme(ctx: &Context, preference: ThemePreference) {
    ctx.set_theme(preference);
    #[cfg(target_os = "macos")]
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(match preference {
        ThemePreference::Dark => egui::SystemTheme::Dark,
        ThemePreference::Light => egui::SystemTheme::Light,
        ThemePreference::System => egui::SystemTheme::SystemDefault,
    }));
}

#[cfg(target_os = "macos")]
pub(crate) fn sync_native_theme(ctx: &Context) {
    set_theme(ctx, ctx.options(|options| options.theme_preference));
}

pub(crate) fn restore_startup(ctx: &Context, data: &Value) {
    Appearance::restore(ctx, data);
}

pub(crate) fn sync(app: &mut RpeApp, ctx: &Context) {
    let key = Id::new("loaded gallery preferences");
    if !v2::enabled(ctx) {
        ctx.data_mut(|d| d.remove::<Appearance>(key));
        return;
    }
    let Some(previous) = ctx.data(|d| d.get_temp::<Appearance>(key)) else {
        let data = &app.settings_flow.settings.appearance;
        Appearance::restore(ctx, data);
        // egui applies zoom on the next pass. Remember the requested value
        // immediately so the next frame doesn't rewrite a freshly read file.
        let mut loaded = Appearance::current(ctx);
        if data["version"].as_u64() == Some(VERSION) {
            if let Some(size @ 75..=200) = data["percent"].as_u64() {
                loaded.percent = size as u16;
            }
        }
        ctx.data_mut(|d| d.insert_temp(key, loaded));
        return;
    };
    let now = Appearance::current(ctx);
    if previous == now || ctx.input(|i| i.pointer.primary_down()) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(key, now));
    let message = if now.update(previous, &mut app.settings_flow.settings.appearance) {
        app.persist_settings()
            .err()
            .map(|e| format!("Could not save appearance. {e}"))
    } else {
        Some(
            "Appearance changes apply only to this session. The saved format is unsupported."
                .to_owned(),
        )
    };
    if let Some(message) = message {
        app.status.clone_from(&message);
        if let Some(overlay) = &mut app.overlays.settings {
            overlay.error = Some(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn future_and_invalid_preferences_survive_unrelated_saves() {
        let ctx = Context::default();
        let old = Appearance::current(&ctx);
        let now = Appearance { blur: false, ..old };
        for future in [json!({"version":2, "theme":"sepia"}), json!("unsupported")] {
            let mut prefs: Settings = serde_json::from_value(json!({
                "appearance": future, "other": 77, "auto_check_updates": false
            }))
            .unwrap();
            assert!(!prefs.auto_check_updates);
            assert!(!now.update(old, &mut prefs.appearance));
            assert_eq!(prefs.appearance, future);
            assert_eq!(serde_json::to_value(prefs).unwrap()["other"], 77);
        }
        let mut known = json!({"version":1,"theme":"new","extra":99,"percent":9999});
        Appearance::restore(&ctx, &known);
        assert!(now.update(old, &mut known));
        assert_eq!(
            known,
            json!({"version":1,"theme":"new","extra":99,"percent":9999,"blur":false})
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn saved_appearance_updates_the_native_title_bar() {
        for (name, native) in [
            ("dark", egui::SystemTheme::Dark),
            ("light", egui::SystemTheme::Light),
            ("system", egui::SystemTheme::SystemDefault),
        ] {
            let ctx = Context::default();
            let data = json!({"version":1, "theme":name});
            let out = ctx.run_ui(Default::default(), |ui| restore_startup(ui.ctx(), &data));
            assert!(out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::SetTheme(actual) if *actual == native)));
        }
    }

    #[test]
    fn gallery_saves_changes_and_restores_them_on_fresh_context() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let (mut app, _) = crate::smoke_helpers::app_with_photos(1);
        app.settings_flow.settings_path = Some(path.clone());
        app.settings_flow.settings = Settings::default();
        let ctx = Context::default();
        v2::enable(&ctx, true);
        sync(&mut app, &ctx);
        assert!(!path.exists());
        ctx.set_theme(ThemePreference::Light);
        frost::set_enabled(&ctx, false);
        ctx.set_zoom_factor(1.3);
        ctx.data_mut(|d| {
            d.insert_temp(Id::new("low motion"), true);
            d.insert_temp(Id::new("quick collapse"), true);
        });
        let _ = ctx.run_ui(Default::default(), |ui| sync(&mut app, ui.ctx()));
        let expected = Appearance::current(&ctx);
        assert_eq!(expected.percent, 130);
        v2::enable(&ctx, false);
        sync(&mut app, &ctx);
        app.settings_flow.settings = Settings::load_from(&path);
        let fresh = Context::default();
        v2::enable(&fresh, true);
        sync(&mut app, &fresh);
        let _ = fresh.run_ui(Default::default(), |ui| sync(&mut app, ui.ctx()));
        assert!(Appearance::current(&fresh) == expected);
    }
}
