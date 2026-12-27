//! Invites people to try V2 image processing on a photo still using V1. It only
//! opens the confirmation in [`crate::ui_process`], which does the switch.
use crate::{effective_missing, egui, input_owner, ui_preview_choice, ui_process, v2, RpeApp};
use egui::{accesskit::Live, pos2, Context, Id, Rect, Sense, Ui, UiBuilder};
use rpe_core::ProcessVersion;

/// Saved permanently by "Never show again", and once an accepted invitation
/// has switched a photo.
const DISMISS: &str = "v2_invite_dismissed";
const TITLE: &str = "V2 image processing";
const BODY: &str = "V2 has newer color, noise and detail processing. \
                    It will become the default in version 1.0.";
const TRY: &str = "Try it on this photo";

fn session() -> Id {
    Id::new("v2 invite hidden this session")
}

/// The version whose invitation was drawn last.
fn drawn() -> Id {
    Id::new("v2 invite drawn")
}

fn hide_for_session(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(session(), true));
}

fn dismissed(app: &RpeApp, ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(session()).unwrap_or(false))
        || app.settings_flow.settings.extra.get(DISMISS) == Some(&true.into())
}

fn busy(app: &RpeApp, ctx: &Context) -> bool {
    app.crop_edit().is_some()
        || app.mask_edit().is_some()
        || app.preview_state.filmstrip().fullscreen()
        || app.develop.process_prompt.is_some()
        || app.catalog_flow.upgrade.is_some()
        || app.overlays.asking_about_originals()
        || app.support_flow.diagnostics_dialog.is_some()
        || crate::transfer::open(ctx)
        || input_owner::dialog_open(app, ctx)
        || ui_preview_choice::pending(app, ctx)
}

/// Whether to invite, and whether V2 can be chosen on this frame.
fn offer(app: &RpeApp, ctx: &Context) -> Option<bool> {
    let version = app.develop.working_version?;
    if dismissed(app, ctx) || busy(app, ctx) {
        return None;
    }
    let ready = ui_process::target(app).is_some();
    // Hold still while a drag is making an edit that is not saved yet.
    let dragging = ctx.input(|i| i.pointer.any_down())
        && ctx.data(|d| d.get_temp(drawn())) == Some(version)
        && app.develop.working().process_version == ProcessVersion::V1;
    let missing = app
        .develop
        .working_id
        .and_then(|id| app.asset(id))
        .is_none_or(effective_missing);
    // A catalog that has never stored V2 has no V2 photo, and nobody has
    // confirmed the switch in it.
    ((ready || dragging)
        && !missing
        && rpe_catalog::compatibility::needs_process_upgrade(&app.session.catalog).unwrap_or(false))
    .then_some(ready)
}

/// Draw over the top left of the photo, where no control lives. Panels and
/// menus open above it.
pub(crate) fn show(app: &mut RpeApp, ui: &mut Ui, photo: Rect) {
    let ctx = ui.ctx().clone();
    let room = photo.shrink(12.);
    // Too small a photo would be hidden behind the card.
    let fits = room.width() >= 240. && room.height() >= 190.;
    let Some(ready) = offer(app, &ctx).filter(|_| fits) else {
        return;
    };
    ctx.data_mut(|d| {
        if let Some(version) = app.develop.working_version {
            d.insert_temp(drawn(), version);
        }
    });
    let corner = pos2(room.left() + room.width().min(340.), room.bottom());
    let mut card = ui.new_child(
        UiBuilder::new()
            .id_salt("v2 invitation")
            .max_rect(Rect::from_min_max(room.min, corner))
            // A click on the card must not zoom the photo behind it.
            .sense(Sense::CLICK | Sense::DRAG),
    );
    egui::Frame::popup(card.style())
        .inner_margin(12)
        .corner_radius(v2::rounding(&ctx, 16))
        .fill(v2::glass_color(&ctx, 241))
        .show(&mut card, |ui| {
            ui.set_width(ui.available_width());
            let title = ui.strong(TITLE);
            let body = ui.add(egui::Label::new(BODY).wrap());
            for id in [title.id, body.id] {
                ctx.accesskit_node_builder(id, |node| node.set_live(Live::Polite));
            }
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(ready, egui::Button::new(TRY)).clicked() {
                    accept(app, &ctx, ui.id());
                }
                if ui.button("Not now").clicked() {
                    hide_for_session(&ctx);
                }
                if ui.button("Never show again").clicked() {
                    ui_preview_choice::save(app, DISMISS, true);
                }
            });
        });
}

fn accept(app: &mut RpeApp, ctx: &Context, opener: Id) {
    let Some(version) = ui_process::target(app) else {
        return;
    };
    // Someone who cancels the dialog is asked again after a restart.
    hide_for_session(ctx);
    ui_process::open(app, version, opener);
    if let Some(prompt) = &mut app.develop.process_prompt {
        prompt.invited = true;
    }
    ctx.request_repaint();
}

/// The invited photo now uses V2.
pub(super) fn accepted(app: &mut RpeApp) {
    ui_preview_choice::save(app, DISMISS, true);
}

#[cfg(test)]
#[path = "ui_v2_invite_tests.rs"]
mod tests;
