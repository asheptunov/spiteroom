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
    let d = DevelopSettings {
        process_version: w.process_version,
        protect_color_fringes: w.protect_color_fringes,
        preserve_point_colors: w.preserve_point_colors,
        noise_before_local: w.noise_before_local,
        signed_color_guide: w.signed_color_guide,
        align_xtrans_color: w.align_xtrans_color,
        smooth_mottling: w.smooth_mottling,
        smooth_bayer_shadows: w.smooth_bayer_shadows,
        signed_luminance: w.signed_luminance,
        match_xtrans_preview: w.match_xtrans_preview,
        smooth_camera_highlights: w.smooth_camera_highlights,
        bounded_sharpen: w.bounded_sharpen,
        sharpen_before_output: w.sharpen_before_output,
        limit_color_spread: w.limit_color_spread,
        normalize_short_neutral: w.normalize_short_neutral,
        profile_xy_white: w.profile_xy_white,
        ..Default::default()
    };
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
        || w.saturation != d.saturation
        || w.dehaze != d.dehaze
        || w.spatial_dehaze != d.spatial_dehaze
        || w.color_grade != d.color_grade
        || w.profile != d.profile
        || w.working_space != d.working_space
        || w.dcp_camera_tone != d.dcp_camera_tone
        || w.white_balance != d.white_balance;
    if let Some(e) = app.mask_edit() {
        adjust = false;
        detail = false;
        if let Some(m) = e.active.and_then(|i| w.masks.get(i)) {
            let mut a = m.adjustments;
            let base = LocalAdjustments::default();
            detail =
                a.sharpness != base.sharpness || a.noise != base.noise || a.dehaze != base.dehaze;
            a.sharpness = base.sharpness;
            a.noise = base.noise;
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
            egui::Button::new(v2::destructive(ui, "Reset")),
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
        if let Some((id, old)) = app
            .session
            .active_id()
            .and_then(|id| app.asset(id).map(|a| (id, a.cull.clone())))
        {
            app.set_rating(id, 0);
            app.set_flag(id, Flag::Unflagged);
            app.set_label(id, ColorLabel::None);
            crate::v2_library::record(app, vec![(id, old)]);
        }
        return;
    }
    let mut next = app.develop.working().clone();
    let defaults = DevelopSettings {
        process_version: next.process_version,
        protect_color_fringes: next.protect_color_fringes,
        preserve_point_colors: next.preserve_point_colors,
        noise_before_local: next.noise_before_local,
        signed_color_guide: next.signed_color_guide,
        align_xtrans_color: next.align_xtrans_color,
        smooth_mottling: next.smooth_mottling,
        smooth_bayer_shadows: next.smooth_bayer_shadows,
        signed_luminance: next.signed_luminance,
        match_xtrans_preview: next.match_xtrans_preview,
        smooth_camera_highlights: next.smooth_camera_highlights,
        bounded_sharpen: next.bounded_sharpen,
        sharpen_before_output: next.sharpen_before_output,
        limit_color_spread: next.limit_color_spread,
        normalize_short_neutral: next.normalize_short_neutral,
        profile_xy_white: next.profile_xy_white,
        ..Default::default()
    };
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
                a.dehaze = d.dehaze;
            } else {
                *a = LocalAdjustments {
                    sharpness: a.sharpness,
                    noise: a.noise,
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
mod tests {
    use super::*;
    use crate::smoke_helpers::app_in_develop;

    #[test]
    fn reset_availability_tracks_active_edits() {
        let (mut app, _) = app_in_develop();
        let ctx = Context::default();
        let enabled = |side: Side| ctx.data(|d| d.get_temp::<bool>(key().with(side))).unwrap();
        availability(&app, &ctx);
        assert!(!enabled(Side::Versions));
        app.develop.working_mut().contrast = 7.;
        availability(&app, &ctx);
        assert!(enabled(Side::Right) && enabled(Side::Versions) && !enabled(Side::Detail));
        reset(&mut app, Some(Side::Versions), None);
        availability(&app, &ctx);
        assert!(!enabled(Side::Versions));
    }
    #[test]
    fn edge_demosaic_is_a_detail_setting() {
        let (mut app, _) = app_in_develop();
        let w = app.develop.working_mut();
        w.upgrade_process();
        w.edge_demosaic = true;
        app.commit_edit();
        let ctx = Context::default();
        availability(&app, &ctx);
        assert!(ctx
            .data(|d| d.get_temp::<bool>(key().with(Side::Detail)))
            .unwrap());
        reset(&mut app, Some(Side::Right), None);
        assert!(app.develop.working().uses_edge_demosaic());
        reset(&mut app, Some(Side::Detail), None);
        assert!(!app.develop.working().edge_demosaic);
        app.undo();
        assert!(app.develop.working().uses_edge_demosaic());
        reset(&mut app, None, None);
        assert!(!app.develop.working().edge_demosaic);
    }

    #[test]
    fn float_sharpen_resets_with_detail_only_and_supports_undo() {
        let (mut app, _) = app_in_develop();
        let w = app.develop.working_mut();
        w.upgrade_process();
        w.float_sharpen = true;
        app.commit_edit();
        let ctx = Context::default();
        availability(&app, &ctx);
        assert!(ctx
            .data(|d| d.get_temp::<bool>(key().with(Side::Detail)))
            .unwrap());
        reset(&mut app, Some(Side::Right), None);
        assert!(app.develop.working().uses_float_sharpen());
        reset(&mut app, Some(Side::Detail), None);
        assert!(!app.develop.working().uses_float_sharpen());
        app.undo();
        assert!(app.develop.working().uses_float_sharpen());
        reset(&mut app, None, None);
        assert!(!app.develop.working().uses_float_sharpen());
    }

    #[test]
    fn reset_detail_restores_luma_tuning_and_light_reset_preserves_it() {
        let (mut app, _) = app_in_develop();
        let w = app.develop.working_mut();
        w.upgrade_process();
        w.luma_detail = 78.;
        w.color_detail = 63.;
        w.color_smoothness = 35.;
        w.luma_contrast = 42.;
        reset(&mut app, Some(Side::Right), None);
        let w = app.develop.working();
        assert_eq!((w.luma_detail, w.luma_contrast), (78., 42.));
        assert_eq!((w.color_detail, w.color_smoothness), (63., 35.));
        reset(&mut app, Some(Side::Detail), None);
        let w = app.develop.working();
        assert_eq!((w.luma_detail, w.luma_contrast), (50., 0.));
        assert_eq!((w.color_detail, w.color_smoothness), (50., 50.));
    }

    #[test]
    fn adaptive_tone_history_distinguishes_old_and_new_enables() {
        use rpe_core::AdaptiveToneVersion::{self as Rev, LocalContrastV7 as Current};
        for revision in [
            Rev::Global,
            Rev::LocalContrast,
            Rev::LocalContrastV2,
            Rev::LocalContrastV3,
            Rev::LocalContrastV4,
            Rev::LocalContrastV5,
            Rev::LocalContrastV6,
        ] {
            let (mut app, _) = app_in_develop();
            let edit = app.develop.working_mut();
            edit.process_version = rpe_core::ProcessVersion::V2;
            edit.adaptive_tone = true;
            edit.adaptive_tone_version = revision;
            edit.shadows = 80.;
            let legacy = edit.clone();
            app.commit_edit();
            app.develop.working_mut().exposure = 0.5;
            app.commit_edit();
            app.undo();
            assert_eq!(app.develop.working(), &legacy);
            app.redo();
            assert_eq!(app.develop.working().adaptive_tone_version, revision);
            reset(&mut app, Some(Side::Right), None);
            assert_eq!(app.develop.working().adaptive_tone_version, Rev::Global);
            app.develop.working_mut().set_adaptive_tone(true);
            app.commit_edit();
            assert!(app.develop.working().uses_local_tone());
            reset(&mut app, Some(Side::Right), None);
            assert!(!app.develop.working().adaptive_tone);
            assert!(app.develop.working().to_json().is_ok());
            app.undo();
            assert_eq!(app.develop.working().adaptive_tone_version, Current);
            assert!(!app.develop.working().smooth_camera_highlights);
            assert!(!app.develop.working().bounded_sharpen);
            assert!(!app.develop.working().sharpen_before_output);
            assert!(!app.develop.working().limit_color_spread);
            assert!(!app.develop.working().normalize_short_neutral);
            assert!(!app.develop.working().profile_xy_white);
            app.redo();
            assert!(!app.develop.working().adaptive_tone);
        }
    }

    #[test]
    fn panel_and_full_resets_preserve_rendering_process() {
        let (mut app, _) = app_in_develop();
        assert!(app.develop.working_mut().upgrade_process());
        app.commit_edit();
        for target in [Some(Side::Right), Some(Side::Versions), None] {
            app.develop.working_mut().contrast = 42.;
            app.develop
                .working_mut()
                .set_profile(rpe_core::Profile::Dcp(
                    rpe_core::dcp::ProfileId::from_sha256([4; 32]),
                ));
            app.develop.working_mut().dcp_camera_tone = true;
            reset(&mut app, target, None);
            assert_eq!(app.develop.working().contrast, 0.);
            assert_eq!(app.develop.working().profile, rpe_core::Profile::Camera);
            assert!(!app.develop.working().dcp_camera_tone);
            assert!(app.develop.working().smooth_camera_highlights);
            assert!(app.develop.working().bounded_sharpen);
            assert!(app.develop.working().sharpen_before_output);
            assert!(app.develop.working().limit_color_spread);
            assert!(app.develop.working().normalize_short_neutral);
            assert!(app.develop.working().profile_xy_white);
            assert_eq!(
                app.develop.working().process_version,
                rpe_core::ProcessVersion::V2
            );
        }
        let ctx = Context::default();
        availability(&app, &ctx);
        assert!(!ctx
            .data(|d| d.get_temp::<bool>(key().with(Side::Versions)))
            .unwrap());
    }

    #[test]
    fn rate_reset_preserves_edits_and_can_be_undone_in_the_gallery() {
        let (mut app, _) = app_in_develop();
        let id = app.session.active_id().unwrap();
        app.set_rating(id, 4);
        app.set_flag(id, Flag::Pick);
        app.set_label(id, ColorLabel::Red);
        let previous = app.asset(id).unwrap().cull.clone();
        reset(&mut app, Some(Side::Bottom), None);
        let a = &app.asset(id).unwrap().cull;
        assert_eq!(
            (a.rating, a.flag, a.label),
            (0, Flag::Unflagged, ColorLabel::None)
        );
        app.session.enter_module(Module::Library);
        crate::v2_library::gallery_action(&mut app, Side::Undo);
        assert_eq!(app.asset(id).unwrap().cull, previous);
    }
    #[test]
    fn reset_all_clears_masks_and_global_edits() {
        let (mut app, _) = app_in_develop();
        app.develop.working_mut().exposure = 1.;
        app.enter_mask_mode();
        app.add_brush_mask();
        assert!(!app.develop.working().masks.is_empty());
        reset(&mut app, None, None);
        assert_eq!(app.develop.working(), &DevelopSettings::default());
        assert!(app.mask_edit().is_none());
    }
}
