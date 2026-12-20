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

pub(crate) fn header(ui: &mut Ui, side: Side) {
    if matches!(side, Side::Right | Side::Detail | Side::Masks | Side::Crop)
        && ui.button(v2::destructive(ui, "Reset")).clicked()
    {
        ui.ctx()
            .data_mut(|d| d.insert_temp(key().with("request"), side));
    }
}

pub(crate) fn photo_menu(app: &mut RpeApp, ui: &mut Ui, id: AssetId) {
    v2::menu(ui);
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
                "Reset sharpening and noise reduction for this version.",
            ),
            Some(Side::Right) if local.is_some() => (
                "Reset mask adjustments?",
                "Reset light and color on the selected mask.",
            ),
            Some(Side::Right) => (
                "Reset light and color?",
                "Detail settings, crop and masks will stay unchanged.",
            ),
            _ => (
                "Reset all adjustments?",
                "Remove every edit from this version, including crop, rotation and masks.",
            ),
        };
        let mut cancel = false;
        let closed = dialog::surface(ctx, title, |ui| {
            ui.label(description);
            ui.weak("You can undo this change.");
            ui.add_space(12.);
            ui.horizontal(|ui| {
                cancel = dialog::cancel(ui);
                apply = ui.button(v2::destructive(ui, "Confirm reset")).clicked();
            });
        });
        closed || cancel || apply
    };
    if close {
        ctx.data_mut(|d| d.remove::<Pending>(key()));
        if apply {
            reset(app, p.side, local);
        }
    }
}

pub(super) fn reset(app: &mut RpeApp, side: Option<Side>, local: Option<usize>) {
    let mut next = app.develop.working().clone();
    let defaults = DevelopSettings::default();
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
                ai_denoise: next.ai_denoise,
                color_nr: next.color_nr,
                luma_nr: next.luma_nr,
                crop: next.crop,
                orientation: next.orientation,
                masks: next.masks,
                ..defaults
            }
        }
        Some(Side::Detail) => {
            next.sharpen = defaults.sharpen;
            next.ai_denoise = defaults.ai_denoise;
            next.color_nr = defaults.color_nr;
            next.luma_nr = defaults.luma_nr;
        }
        Some(Side::Crop) => {
            next.crop = None;
            next.orientation = None;
        }
        Some(Side::Masks) => next.masks.clear(),
        None => next = defaults,
        _ => return,
    }
    if side.is_none() || side == Some(Side::Masks) {
        app.exit_mask_mode();
    }
    app.develop.replace_working(next, &mut app.canvas);
    app.stage_working(DevelopAction::Reset);
    app.commit_edit();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smoke_helpers::app_in_develop;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn panel_reset_requires_confirmation_and_keeps_other_sections() {
        let (mut app, _) = app_in_develop();
        app.develop.working_mut().exposure = 1.;
        app.develop.working_mut().luma_nr = 12.;
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                header(ui, Side::Right);
                confirm(app, ui.ctx());
            },
            app,
        );
        h.run();
        for choice in ["Cancel", "Confirm reset"] {
            h.get_by_label("Reset").click();
            h.run();
            assert_eq!(h.state().develop.working().exposure, 1.);
            h.get_by_label(choice).click();
            h.run();
        }
        assert_eq!(h.state().develop.working().exposure, 0.);
        assert_eq!(h.state().develop.working().luma_nr, 12.);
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
