//! Local camera profiles. The names and menu choices live only in the UI.
//! A saved edit carries just the verified content ID.
use crate::{egui, AssetId, DevelopAction, DevelopSettings, Profile, RpeApp};
use egui::{Context, Id, Ui};
use rpe_catalog::dcp::{ProfileError, ProfileStore, ProfileSummary};
use rpe_core::{color::WorkingSpace, dcp::ProfileId, raw::probe_dcp_input, ProcessVersion};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const HELP: &str = "Choose the starting colors and tones for this photo.";
const IMPORT: &str = "Import DCP…";
const HUE_HELP: &str = "Keep the profile’s hues when applying Camera tone.";
const NO_STORE: &str = "Open a saved catalog to use local camera profiles.";
const NO_INPUT: &str = "Check that the original RAW photo is available.";
const SPACE_HELP: &str = "Keep a wider range of colors while editing. Turn off to edit in sRGB. Colors are mapped to sRGB before display and export.";

fn store(app: &RpeApp) -> Result<ProfileStore, String> {
    app.session
        .catalog
        .path()
        .map(ProfileStore::for_catalog)
        .ok_or_else(|| NO_STORE.into())
}

fn input(app: &RpeApp, target: AssetId) -> Result<rpe_core::dcp::CameraInput, String> {
    let asset = app.asset(target).ok_or(NO_INPUT)?;
    probe_dcp_input(&asset.path, asset.frame_index as usize).map_err(|_| NO_INPUT.into())
}

/// Use the same as-shot anchor for both sets of sliders and the picker.
/// A saved built-in look keeps the original decoder scale until upgraded.
pub(crate) fn as_shot_gains(app: &RpeApp, id: AssetId) -> Option<[f32; 3]> {
    let asset = app.asset(id)?;
    let [r, g, b, _] = asset.metadata.wb_coeffs;
    let edit = app.develop.working();
    if !matches!(edit.profile, Profile::Dcp(_))
        && !rpe_core::develop::uses_builtin_short_neutral(edit)
    {
        return Some([r, g, b]);
    }
    let normalized = app
        .develop
        .working_version
        .filter(|_| app.develop.working_id == Some(id))
        .and_then(|version| {
            crate::develop_preview::native::short_gains_for(
                app.preview_state.preview(),
                id,
                version,
                &asset.path,
                edit.profile,
            )
        });
    normalized.or(Some([r, g, b]))
}

/// Validate against the destination RAW, including its DNG UniqueCameraModel.
/// A saved or pasted profile must never trigger a process upgrade.
pub(crate) fn check(app: &RpeApp, target: AssetId, next: &DevelopSettings) -> Result<(), String> {
    if let Profile::Dcp(id) = next.profile {
        if next.process_version != ProcessVersion::V2 {
            return Err(ProfileError::RequiresV2.to_string());
        }
        store(app)?
            .validate(id, &input(app, target)?)
            .map_err(|e| e.to_string())?;
        if let Some(look_id) = next.creative_look {
            let catalog_path = app
                .session
                .catalog
                .path()
                .ok_or_else(|| NO_STORE.to_string())?;
            rpe_catalog::look::LookStore::for_catalog(catalog_path)
                .name(look_id)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn apply(app: &mut RpeApp, choice: Profile, selected: Option<&Path>) -> Result<(), String> {
    let state = &app.develop;
    let (Some(target), Some(version)) = (state.working_id, state.working_version) else {
        return Err("Select a photo first.".into());
    };
    if app.session.active_id() != Some(target)
        || state.history.asset != Some(target)
        || state.history.version != Some(version)
        || state.working() != &state.history.settled
    {
        return Err("Save your current edits before choosing a camera profile.".into());
    }
    let mut next = state.working().clone();
    if let Some(file) = selected {
        store(app)?
            .bind(&mut next, &input(app, target)?, file)
            .map_err(|e| e.to_string())?;
    } else {
        next.set_profile(choice);
        check(app, target, &next)?;
    }
    if &next == state.working() {
        // Reimporting a missing profile repairs the render without changing history.
        app.preview_state.preview_mut().invalidate();
        app.preview_state.before_preview_mut().invalidate();
        app.status = "Camera profile available.".into();
    } else {
        let saved = app
            .session
            .catalog
            .commit_develop(version, &next, DevelopAction::Auto)
            .map_err(|_| "Couldn’t save the profile change. Check the catalog and try again.")?;
        if let Some(entry) = saved {
            app.accept_saved_edit(entry);
            app.status = "Camera profile applied.".into();
        }
    }
    Ok(())
}

fn clean(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn summary_key(app: &RpeApp, id: ProfileId) -> Id {
    Id::new(("profile summary", app.session.catalog.path(), id))
}

fn summary(app: &RpeApp, ctx: &Context, id: ProfileId) -> Option<ProfileSummary> {
    let key = summary_key(app, id);
    if let Some(cached) = ctx.data(|d| d.get_temp::<Option<ProfileSummary>>(key)) {
        return cached;
    }
    let mut info = store(app).ok().and_then(|s| s.summary(id).ok());
    if let Some(info) = &mut info {
        info.name = clean(&info.name);
    }
    ctx.data_mut(|d| d.insert_temp(key, info.clone()));
    info
}

fn label(app: &RpeApp, ctx: &Context, profile: Profile) -> String {
    match profile {
        Profile::Camera => "Camera default".into(),
        Profile::Monochrome => "Monochrome (B&W)".into(),
        Profile::Linear => "Linear (none)".into(),
        Profile::Dcp(id) => summary(app, ctx, id)
            .map(|s| s.name)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Local profile unavailable".into()),
    }
}

type Choices = Arc<OnceLock<Result<Vec<(ProfileId, String)>, String>>>;

// Scan once per popup, off the UI thread. Only a deliberate click can apply
// a result and apply() revalidates the file against the current photo.
fn local_menu(app: &RpeApp, ui: &mut Ui, key: Id, choice: &mut Profile) {
    let Some(asset) = app.develop.working_id.and_then(|id| app.asset(id)) else {
        return;
    };
    let Ok(store) = store(app) else {
        crate::v2::note(ui, NO_STORE);
        return;
    };
    let ctx = ui.ctx().clone();
    let choices = ctx.data(|d| d.get_temp::<Choices>(key)).unwrap_or_else(|| {
        let choices = Choices::default();
        ctx.data_mut(|d| d.insert_temp(key, choices.clone()));
        let (path, frame) = (asset.path.clone(), asset.frame_index as usize);
        let result = choices.clone();
        std::thread::spawn(move || {
            let list = probe_dcp_input(&path, frame)
                .map_err(|_| NO_INPUT.to_owned())
                .and_then(|input| store.compatible(&input).map_err(|e| e.to_string()));
            let _ = result.set(list);
            ctx.request_repaint();
        });
        choices
    });
    ui.separator();
    match choices.get() {
        Some(Ok(items)) if !items.is_empty() => {
            ui.weak("For this camera");
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for (i, (id, name)) in items.iter().enumerate() {
                let mut text = clean(name);
                if text.is_empty()
                    || [i.wrapping_sub(1), i + 1]
                        .iter()
                        .any(|&j| items.get(j).is_some_and(|(_, n)| clean(n) == text))
                {
                    text.push_str(&format!(" ({})", &id.to_string()[..8]));
                }
                crate::v2::help(
                    ui.selectable_value(choice, Profile::Dcp(*id), text),
                    "Apply this camera profile to the current photo.",
                );
            }
        }
        Some(Ok(_)) => {
            crate::v2::note(ui, "No local profiles for this camera.");
        }
        Some(Err(message)) => {
            crate::v2::note(ui, message);
        }
        None => {
            // The popup's scroll viewport keeps its opening height. Reserve
            // the first row now so it is visible when the scan completes.
            ui.weak("For this camera");
            ui.add_enabled(false, egui::Button::new("Finding profiles…"));
        }
    }
}

pub(crate) fn controls(app: &mut RpeApp, ui: &mut Ui, picker: impl FnOnce() -> Option<PathBuf>) {
    let before = app.develop.working().profile;
    let mut choice = before;
    let v2 = app.develop.working().process_version == ProcessVersion::V2;
    let key = ui.id().with((
        "profiles",
        app.session.catalog.path(),
        app.develop.working_id,
        app.develop.working_version,
    ));
    let error = key.with(("error", before.name()));
    ui.horizontal(|ui| {
        let field = ui.label("Profile").on_hover_text(HELP);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let combo = crate::v2::dropdown("develop_profile")
                .width(ui.available_width().min(192.))
                .truncate()
                .selected_text(label(app, ui.ctx(), choice))
                .show_ui(ui, |ui| {
                    for p in Profile::ALL {
                        let hint = match p {
                            Profile::Camera => "Use the camera’s default colors and contrast.",
                            Profile::Monochrome => "Preview the photo in black and white.",
                            Profile::Linear => "Start with a linear tone response.",
                            Profile::Dcp(_) => "Apply a local camera profile.",
                        };
                        crate::v2::help(
                            ui.selectable_value(&mut choice, p, label(app, ui.ctx(), p)),
                            hint,
                        );
                    }
                    if v2 {
                        local_menu(app, ui, key, &mut choice);
                    } else {
                        crate::v2::note(ui, "Upgrade to V2 to import DCP profiles.");
                    }
                });
            if combo.inner.is_none() {
                ui.ctx().data_mut(|d| d.remove::<Choices>(key));
            }
            combo.response.labelled_by(field.id).on_hover_text(HELP);
        });
    });
    if v2 && before == Profile::Linear && choice == before {
        let mut wide = app.develop.working().uses_wide_linear();
        let response = crate::v2::toggle(ui, &mut wide, "ProPhoto RGB");
        if response.changed() {
            let space = if wide {
                WorkingSpace::LinearProPhoto
            } else {
                WorkingSpace::LinearSrgb
            };
            if app.develop.working_mut().set_working_space(space) {
                app.stage_working(DevelopAction::Auto);
            }
        }
        crate::v2::help(response, SPACE_HELP);
    }
    let mut selected = None;
    if v2 && app.session.catalog.path().is_some() {
        let hint = "Copy a DCP file beside this catalog and apply the profile to this photo.";
        if crate::v2::setting_row(ui, "Camera profile", hint, |ui| {
            crate::v2::help(ui.button(IMPORT), hint).clicked()
        }) {
            selected = picker();
        }
        let reset = "Return to the camera default without deleting the local profile.";
        if matches!(before, Profile::Dcp(_))
            && crate::v2::setting_row(ui, "Local profile", reset, |ui| {
                crate::v2::help(ui.button("Clear profile"), reset).clicked()
            })
        {
            choice = Profile::Camera;
        }
        if let Profile::Dcp(id) = before {
            if summary(app, ui.ctx(), id).is_some_and(|info| !info.has_tone_curve) {
                let mut on = app.develop.working().dcp_camera_tone;
                let response = crate::v2::toggle(ui, &mut on, "Camera tone");
                if response.changed() {
                    app.develop.working_mut().dcp_camera_tone = on;
                    app.stage_working(DevelopAction::Auto);
                }
                let help =
                    "Use the brightness and contrast of Camera default with this profile’s colors.";
                crate::v2::help(response, help);
                // V2.1 places the middle channel itself.
                let edit = app.develop.working();
                if edit.dcp_camera_tone && !rpe_core::develop::uses_scene_camera_tone(edit) {
                    let response = crate::v2::toggle(
                        ui,
                        &mut app.develop.working_mut().dcp_preserve_hue,
                        "Preserve hue",
                    );
                    if response.changed() {
                        app.stage_working(DevelopAction::Auto);
                    }
                    crate::v2::help(response, HUE_HELP);
                }
            }
        }
    }
    if selected.is_some() || choice != before {
        ui.ctx().data_mut(|d| d.remove::<String>(error));
        if selected.is_some() || matches!(choice, Profile::Dcp(_)) {
            match apply(app, choice, selected.as_deref()) {
                Ok(()) => {
                    if selected.is_some() {
                        // Registration can repair profiles used by other versions.
                        crate::ui_versions::invalidate_thumbnails(ui.ctx());
                    }
                    if let Profile::Dcp(id) = app.develop.working().profile {
                        let key = summary_key(app, id);
                        ui.ctx()
                            .data_mut(|d| d.remove::<Option<ProfileSummary>>(key));
                    }
                }
                Err(message) => {
                    app.status = message.clone();
                    ui.ctx().data_mut(|d| d.insert_temp(error, message));
                }
            }
        } else {
            app.develop.working_mut().set_profile(choice);
            app.stage_working(DevelopAction::Auto);
        }
        ui.ctx().request_repaint();
    }
    if let Some(message) = ui.ctx().data(|d| d.get_temp::<String>(error)) {
        ui.label(message);
    }
}

#[cfg(test)]
#[path = "ui_dcp_tests.rs"]
mod tests;
