//! Settings for AI agents: whether they may work here, connecting one, and what
//! it may send.
use super::*;
use rpe_catalog::agent_sharing::{self, Sharing};

#[path = "agent_connect.rs"]
pub(crate) mod connect;

pub(crate) const ALLOW: &str = concat!("Let AI agents work with ", env!("RPE_BRAND_DISPLAY_NAME"));
pub(crate) const PREVIEWS: &str = "Let your AI agent see photo previews";

/// Every choice here takes effect at once.
pub(crate) fn page(app: &mut RpeApp, ui: &mut egui::Ui) {
    let allowed = crate::agent_watch::presence::allowed(app);
    let mut on = allowed;
    let hint = "Ask an agent such as Claude to find, rate and edit photos or control the app.";
    v2::preview::toggle(ui, &mut on, ALLOW, v2::preview::Feature::Agents, hint);
    // What is sent sits beside the switch, because it is what the user agrees to.
    v2::note(ui,
        "The agent sends file names, folders, tags, dates, camera settings, edits and measurements to its AI service.",
    );
    ui.add_space(12.);
    crate::ui_settings_overlay::heading(ui, "Connect an agent");
    on |= connect::rows(ui);
    if on != allowed {
        crate::ui_preview_choice::save(app, crate::agent_watch::presence::ALLOWED, on);
    }
    export_destination::permission(app, ui, on);
    ui.add_space(12.);
    crate::ui_settings_overlay::heading(ui, "Photo previews");
    match app.session.catalog.path() {
        Some(catalog) => {
            if let Err(e) = previews(ui, catalog, on) {
                app.status = e;
            }
        }
        None => drop(ui.label("This catalog is in memory.")),
    }
}

fn previews(ui: &mut egui::Ui, catalog: &Path, allowed: bool) -> Result<(), String> {
    let mut previews = agent_sharing::read(catalog).previews;
    let changed = ui
        .add_enabled_ui(allowed, |ui| {
            crate::ui_settings_overlay::jump_target(
                "Let your AI agent see photo previews",
                v2::toggle(ui, &mut previews, PREVIEWS),
            )
            .changed()
        })
        .inner;
    v2::note(ui,
        "Your agent sends small previews from this catalog to its AI service to judge a look, find a photo or place a mask.",
    );
    if !changed {
        return Ok(());
    }
    agent_sharing::save(catalog, Sharing { previews })
        .map_err(|e| format!("Couldn't save the AI agent setting: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y_harness::{launch, settle};
    use egui_kittest::kittest::Queryable;

    #[test]
    fn nothing_is_shared_until_switched_on_and_it_can_be_switched_off() {
        for preview in crate::a11y_harness::UIS {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("photos.rpedb");
            let app = RpeApp::new(Catalog::open(&path).unwrap());
            let mut h = launch(app, preview);
            h.state_mut().open_settings_overlay();
            h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Agents;
            settle(&mut h);
            let shares = |h: &crate::a11y_harness::App| {
                let allowed = crate::agent_watch::presence::allowed(h.state());
                (allowed, agent_sharing::read(&path).previews)
            };
            assert_eq!(shares(&h), (false, false));
            h.get_by_label_contains("sends file names");
            h.get_by_label_contains("sends small previews");
            for (label, expected) in [
                (ALLOW, (true, false)),
                (PREVIEWS, (true, true)),
                (PREVIEWS, (true, false)),
                (ALLOW, (false, false)),
            ] {
                h.get_by_label(label).click();
                settle(&mut h);
                assert_eq!(shares(&h), expected, "{label}");
            }
        }
    }
}
