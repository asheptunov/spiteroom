use super::*;
const CHOICES: [(&str, &str); 4] = [
    ("off", "Never"),
    ("open", "Every open"),
    ("daily", "Daily"),
    ("weekly", "Weekly"),
];
fn key(path: &Path, kind: &str) -> String {
    format!("schedule.v1.{kind}.{}", path.display())
}
fn read(settings: &settings::Settings, path: &Path, kind: &str) -> usize {
    settings
        .extra
        .get(&key(path, kind))
        .and_then(|s| CHOICES.iter().position(|(k, _)| Some(*k) == s.as_str()))
        .unwrap_or(if kind == "backup" { 2 } else { 0 })
}
fn age(index: usize) -> Option<chrono::Duration> {
    match index {
        1 => Some(chrono::Duration::zero()),
        2 => Some(chrono::Duration::days(1)),
        3 => Some(chrono::Duration::days(7)),
        _ => None,
    }
}
pub(crate) fn backups_enabled(settings: &settings::Settings, path: &Path) -> bool {
    age(read(settings, path, "backup")).is_some()
}
pub(super) fn backup(path: &Path) -> Option<chrono::Duration> {
    age(read(&settings::Settings::load(), path, "backup"))
}
pub(super) fn deep(app: &mut RpeApp, path: &Path) {
    let prefs = &app.settings_flow.settings;
    let Some(interval) = age(read(prefs, path, "deep")) else {
        return;
    };
    let last = key(path, "checked");
    let now = chrono::Utc::now().timestamp();
    if !interval.is_zero()
        && prefs
            .extra
            .get(&last)
            .and_then(|t| t.as_i64())
            .is_some_and(|t| (0..interval.num_seconds()).contains(&now.saturating_sub(t)))
    {
        return;
    }
    app.open_integrity_overlay();
    if app
        .overlays
        .integrity
        .as_ref()
        .is_some_and(|r| r.is_clean())
    {
        app.overlays.integrity = None;
        app.settings_flow
            .settings
            .extra
            .insert(last, serde_json::json!(now));
        if let Err(e) = app.persist_settings() {
            app.status = e;
        }
    }
}
pub(crate) fn row(ui: &mut egui::Ui, app: &mut RpeApp, path: &Path, kind: &str, title: &str) {
    let old = read(&app.settings_flow.settings, path, kind);
    let mut index = old;
    ui.horizontal(|ui| {
        let label = ui
            .label(title)
            .on_hover_text("Runs when you open this catalog and the interval has elapsed.");
        crate::ui_settings_overlay::jump_target(title, label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::v2::dropdown(kind)
                .selected_text(CHOICES[index].1)
                .show_ui(ui, |ui| {
                    for (i, (_, label)) in CHOICES.iter().enumerate() {
                        ui.selectable_value(&mut index, i, *label);
                    }
                });
        });
    });
    if old != index {
        let k = key(path, kind);
        let previous = app
            .settings_flow
            .settings
            .extra
            .insert(k.clone(), serde_json::json!(CHOICES[index].0));
        if let Err(e) = app.persist_settings() {
            let prefs = &mut app.settings_flow.settings.extra;
            if let Some(v) = previous {
                prefs.insert(k, v);
            } else {
                prefs.remove(&k);
            }
            app.catalog_flow.error = Some(e);
        }
    }
}
#[test]
fn schedule_defaults_and_override() {
    let mut s = settings::Settings::default();
    let p = Path::new("one.rpedb");
    assert_eq!(read(&s, p, "backup"), 2);
    assert_eq!(read(&s, p, "deep"), 0);
    s.extra
        .insert(key(p, "backup"), serde_json::json!("weekly"));
    assert_eq!(age(read(&s, p, "backup")).unwrap().num_days(), 7);
}
