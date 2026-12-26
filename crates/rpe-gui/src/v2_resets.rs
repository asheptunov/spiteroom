//! Confirm resets against the version and adjustment target that opened the prompt.
use super::*;
use crate::ui_import_overlay::dialog;

#[derive(Clone, Copy, Debug)]
struct Pending {
    target: Id,
    side: Option<Side>,
}

fn key() -> Id {
    Id::new("gallery reset")
}

fn target(app: &RpeApp) -> Id {
    Id::new((
        app.session.active_id(),
        app.develop.working_version,
        app.mask_edit().map(|e| e.active),
        app.crop_edit().is_some(),
    ))
}

pub(crate) fn availability(app: &RpeApp, ctx: &Context) {
    let w = app.develop.working();
    let d = rpe_core::develop::reset_defaults(w);
    let mut detail = w.ai_denoise != d.ai_denoise
        || w.sharpen != d.sharpen
        || w.float_sharpen != d.float_sharpen
        || w.luma_nr != d.luma_nr
        || w.luma_detail != d.luma_detail
        || w.luma_contrast != d.luma_contrast
        || w.color_detail != d.color_detail
        || w.edge_demosaic != d.edge_demosaic
        || w.color_smoothness != d.color_smoothness
        || w.color_nr != d.color_nr;
    let mut adjust = w.exposure != d.exposure
        || w.adaptive_tone != d.adaptive_tone
        || w.contrast != d.contrast
        || w.highlights != d.highlights
        || w.shadows != d.shadows
        || w.whites != d.whites
        || w.blacks != d.blacks
        || w.vibrance != d.vibrance
        || w.smooth_vibrance != d.smooth_vibrance
        || w.saturation != d.saturation
        || w.dehaze != d.dehaze
        || w.spatial_dehaze != d.spatial_dehaze
        || w.color_grade != d.color_grade
        || w.profile != d.profile
        || w.working_space != d.working_space
        || w.dcp_camera_tone != d.dcp_camera_tone
        || w.dcp_scene_tone != d.dcp_scene_tone
        || w.dcp_preserve_hue != d.dcp_preserve_hue
        || w.white_balance != d.white_balance;
    if let Some(e) = app.mask_edit() {
        adjust = false;
        detail = false;
        if let Some(m) = e.active.and_then(|i| w.masks.get(i)) {
            let mut a = m.adjustments;
            let base = LocalAdjustments::default();
            detail = a.sharpness != base.sharpness
                || a.noise != base.noise
                || a.blend_noise
                || a.dehaze != base.dehaze;
            a.sharpness = base.sharpness;
            a.noise = base.noise;
            a.blend_noise = base.blend_noise;
            a.dehaze = base.dehaze;
            adjust = a != base;
        }
    }
    let enabled = [
        (
            Side::Bottom,
            app.session
                .active_id()
                .and_then(|id| app.asset(id))
                .is_some_and(|a| {
                    a.cull.rating != 0
                        || a.cull.flag != Flag::Unflagged
                        || a.cull.label != ColorLabel::None
                }),
        ),
        (Side::Right, adjust),
        (Side::Detail, detail),
        (Side::Masks, !w.masks.is_empty()),
        (Side::Versions, *w != d),
        (Side::Crop, w.crop.is_some() || w.orientation.is_some()),
    ];
    ctx.data_mut(|data| {
        for (side, active) in enabled {
            data.insert_temp(key().with(side), active);
        }
    });
}
pub(crate) fn header(ui: &mut Ui, side: Side) {
    if matches!(
        side,
        Side::Right | Side::Detail | Side::Masks | Side::Crop | Side::Versions | Side::Bottom
    ) && ui
        .add_enabled(
            ui.data(|d| d.get_temp::<bool>(key().with(side)).unwrap_or(true)),
            egui::Button::new(v2::destructive(
                ui,
                if side == Side::Versions {
                    "Reset version"
                } else {
                    "Reset"
                },
            )),
        )
        .clicked()
    {
        ui.ctx()
            .data_mut(|d| d.insert_temp(key().with("request"), side));
    }
}

pub(crate) fn photo_menu(app: &mut RpeApp, ui: &mut Ui, id: AssetId) {
    v2::menu(ui);
    crate::transfer::menu(app, ui, id);
    if ui
        .button(if app.comparison().toggled_before {
            "Show after"
        } else {
            "Show before"
        })
        .clicked()
    {
        app.toggle_before();
        ui.close();
    }
    if ui.button("Reveal in file browser").clicked() {
        app.reveal_asset(id);
        ui.close();
    }
    if ui.button("Export…").clicked() {
        app.open_export_dialog_for(vec![id]);
        ui.close();
    }
    ui.separator();
    if ui
        .button(v2::destructive(ui, "Reset all adjustments…"))
        .clicked()
    {
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                key(),
                Pending {
                    target: target(app),
                    side: None,
                },
            )
        });
        ui.close();
    }
}

pub(super) fn confirm(app: &mut RpeApp, ctx: &Context) {
    let current = target(app);
    let pending = ctx.data_mut(|d| {
        if let Some(side) = d.get_temp::<Side>(key().with("request")) {
            d.remove::<Side>(key().with("request"));
            d.insert_temp(
                key(),
                Pending {
                    target: current,
                    side: Some(side),
                },
            );
        }
        d.get_temp::<Pending>(key())
    });
    let Some(p) = pending else { return };
    let local = app.mask_edit().and_then(|e| e.active);
    let unavailable = match p.side {
        Some(Side::Right | Side::Detail) => {
            app.crop_edit().is_some() || app.mask_edit().is_some() && local.is_none()
        }
        Some(Side::Masks) => app.crop_edit().is_some(),
        Some(Side::Crop) => app.crop_edit().is_none(),
        _ => false,
    };
    let mut apply = false;
    let close = if unavailable
        || p.target != current
        || app.develop.working_id != app.session.active_id()
    {
        true
    } else {
        let (title, description) = match p.side {
            Some(Side::Bottom) => (
                "Reset rating?",
                "Clear the stars, flag and color label for this photo.",
            ),
            Some(Side::Crop) => (
                "Reset crop and rotation?",
                "Restore the full frame and original orientation.",
            ),
            Some(Side::Masks) => (
                "Remove all masks?",
                "All masks and their local adjustments will be removed from this version.",
            ),
            Some(Side::Detail) if local.is_some() => (
                "Reset mask detail?",
                "Reset detail settings on the selected mask.",
            ),
            Some(Side::Detail) => (
                "Reset detail?",
                "Reset fine detail, sharpening and noise reduction for this version.",
            ),
            Some(Side::Right) if local.is_some() => (
                "Reset mask adjustments?",
                "Reset light and color on the selected mask.",
            ),
            Some(Side::Right) => (
                "Reset light and color?",
                "Reset only the light and color adjustments on this version.",
            ),
            _ => (
                "Reset all adjustments?",
                "Remove every edit from this version, including crop, rotation and masks.",
            ),
        };
        let preference = format!("skip_reset.v1.{:?}.{}", p.side, local.is_some());
        if app
            .settings_flow
            .settings
            .extra
            .get(&preference)
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            ctx.data_mut(|d| d.remove::<Pending>(key()));
            reset(app, p.side, local);
            return;
        }
        let mut skip = ctx.data(|d| d.get_temp::<bool>(key().with("skip")).unwrap_or_default());
        let mut cancel = false;
        let closed = dialog::surface(ctx, title, |ui| {
            ui.label(description);
            if p.side == Some(Side::Bottom) {
                ui.weak("To undo this change, return to the gallery and choose Undo.");
            } else {
                ui.weak("You can undo this change.");
            }
            v2::toggle(ui, &mut skip, "Don’t ask again for this reset");
            ui.add_space(12.);
            ui.horizontal(|ui| {
                cancel = dialog::cancel(ui);
                apply = ui.button(v2::destructive(ui, "Confirm reset")).clicked();
            });
        });
        ctx.data_mut(|d| d.insert_temp(key().with("skip"), skip));
        if apply && skip {
            app.settings_flow
                .settings
                .extra
                .insert(preference.clone(), true.into());
            if let Err(err) = app.persist_settings() {
                app.settings_flow.settings.extra.remove(&preference);
                app.status = err;
            }
        }
        closed || cancel || apply
    };
    if close {
        ctx.data_mut(|d| d.remove::<bool>(key().with("skip")));
        ctx.data_mut(|d| d.remove::<Pending>(key()));
        if apply {
            reset(app, p.side, local);
        }
    }
}

pub(super) fn reset(app: &mut RpeApp, side: Option<Side>, local: Option<usize>) {
    if side == Some(Side::Bottom) {
        if let Some(id) = app.session.active_id() {
            crate::v2_library::change_photos(app, &[id], |app| {
                app.set_rating(id, 0);
                app.set_flag(id, Flag::Unflagged);
                app.set_label(id, ColorLabel::None);
            });
        }
        return;
    }
    let mut next = app.develop.working().clone();
    let defaults = rpe_core::develop::reset_defaults(&next);
    match side {
        Some(Side::Right | Side::Detail) if local.is_some() => {
            let Some(mask) = local.and_then(|i| next.masks.get_mut(i)) else {
                return;
            };
            let a = &mut mask.adjustments;
            let d = LocalAdjustments::default();
            if side == Some(Side::Detail) {
                a.sharpness = d.sharpness;
                a.noise = d.noise;
                a.blend_noise = d.blend_noise;
                a.dehaze = d.dehaze;
            } else {
                *a = LocalAdjustments {
                    sharpness: a.sharpness,
                    noise: a.noise,
                    blend_noise: a.blend_noise,
                    dehaze: a.dehaze,
                    ..d
                };
            }
        }
        Some(Side::Right) => {
            next = DevelopSettings {
                sharpen: next.sharpen,
                float_sharpen: next.float_sharpen,
                ai_denoise: next.ai_denoise,
                color_nr: next.color_nr,
                color_detail: next.color_detail,
                edge_demosaic: next.edge_demosaic,
                color_smoothness: next.color_smoothness,
                luma_nr: next.luma_nr,
                luma_detail: next.luma_detail,
                luma_contrast: next.luma_contrast,
                crop: next.crop,
                orientation: next.orientation,
                masks: next.masks,
                ..defaults
            }
        }
        Some(Side::Detail) => {
            next.sharpen = defaults.sharpen;
            next.float_sharpen = defaults.float_sharpen;
            next.ai_denoise = defaults.ai_denoise;
            next.color_nr = defaults.color_nr;
            next.color_detail = defaults.color_detail;
            next.edge_demosaic = defaults.edge_demosaic;
            next.color_smoothness = defaults.color_smoothness;
            next.luma_nr = defaults.luma_nr;
            next.luma_detail = defaults.luma_detail;
            next.luma_contrast = defaults.luma_contrast;
        }
        Some(Side::Crop) => {
            next.crop = None;
            next.orientation = None;
        }
        Some(Side::Masks) => next.masks.clear(),
        None | Some(Side::Versions) => next = defaults,
        _ => return,
    }
    if side.is_none() || matches!(side, Some(Side::Masks | Side::Versions)) {
        app.exit_mask_mode();
    }
    app.develop.replace_working(next, &mut app.canvas);
    app.stage_working(DevelopAction::Reset);
    app.commit_edit();
}

#[cfg(test)]
#[path = "v2_resets_panel.rs"]
mod panel;

#[cfg(test)]
#[path = "v2_resets_tests.rs"]
mod tests;
