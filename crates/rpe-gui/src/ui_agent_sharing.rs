//! The setting for what an AI agent may send from this catalog.
use super::*;
use rpe_catalog::agent_sharing::{self, Sharing};
use std::path::PathBuf;

pub(crate) const PREVIEWS: &str = "Let your AI agent see photo previews";

/// A choice made in Settings that Done or Apply will save. It names its catalog,
/// so it can't end up on another one.
pub(crate) type Pending = Option<(PathBuf, bool)>;

/// What is sent, where and why sits beside the switch, because it is what the
/// user agrees to. Without `pending`, as in a window with no Cancel, the choice
/// is saved at once.
pub(crate) fn section(
    ui: &mut egui::Ui,
    catalog: &Path,
    pending: Option<&mut Pending>,
) -> Result<(), String> {
    crate::ui_settings_overlay::heading(ui, "AI agent");
    let saved = agent_sharing::read(catalog).previews;
    let chosen = pending.as_ref().and_then(|p| p.as_ref());
    let mut previews = chosen.filter(|c| c.0 == catalog).map_or(saved, |c| c.1);
    let changed = v2::toggle(ui, &mut previews, PREVIEWS).changed();
    ui.label(
        "Your agent sends small previews to its AI service to judge a look, compare photos or place a mask.",
    );
    ui.label(
        "A connected agent also sends file names, folders, tags, dates, camera settings, edits and measurements.",
    );
    if !changed {
        return Ok(());
    }
    let choice = (previews != saved).then(|| (catalog.to_path_buf(), previews));
    match pending {
        Some(pending) => {
            *pending = choice;
            Ok(())
        }
        None => save(&choice),
    }
}

pub(crate) fn save(choice: &Pending) -> Result<(), String> {
    let Some((catalog, previews)) = choice else {
        return Ok(());
    };
    let sharing = Sharing {
        previews: *previews,
    };
    agent_sharing::save(catalog, sharing)
        .map_err(|e| format!("Couldn't save the AI agent setting: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn previews_are_off_until_switched_on_and_can_be_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photos.rpedb");
        let catalog = path.clone();
        let mut h = Harness::new_ui(move |ui| section(ui, &catalog, None).unwrap());
        h.run_steps(4);
        assert!(!agent_sharing::read(&path).previews);
        h.get_by_label_contains("sends small previews to its AI service");
        for on in [true, false] {
            h.get_by_label(PREVIEWS).click();
            h.run_steps(4);
            assert_eq!(agent_sharing::read(&path).previews, on);
        }
    }

    #[test]
    fn settings_shares_nothing_until_done_and_cancel_drops_the_choice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photos.rpedb");
        let mut app = RpeApp::new(rpe_catalog::Catalog::open(&path).unwrap());
        app.open_settings_overlay();
        app.overlays.settings.as_mut().unwrap().tab = SettingsTab::Catalog;
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                if !v2::enabled(ui.ctx()) {
                    v2::enable(ui.ctx(), true);
                }
                app.settings_overlay_ui(ui.ctx());
            },
            app,
        );
        h.set_size(egui::vec2(1024., 900.));
        h.run_steps(12);
        let press = |h: &mut Harness<RpeApp>, label: &str| {
            h.get_by_label(label).click();
            h.run_steps(8);
        };
        press(&mut h, PREVIEWS);
        assert!(!agent_sharing::read(&path).previews, "not agreed to yet");
        press(&mut h, "Cancel");
        press(&mut h, "Discard");
        assert!(h.state().overlays.settings.is_none());
        assert!(!agent_sharing::read(&path).previews);

        h.state_mut().open_settings_overlay();
        h.state_mut().overlays.settings.as_mut().unwrap().tab = SettingsTab::Catalog;
        h.run_steps(12);
        press(&mut h, PREVIEWS);
        press(&mut h, "Done");
        assert!(agent_sharing::read(&path).previews);
        assert!(h.state().overlays.settings.is_none());
    }
}
