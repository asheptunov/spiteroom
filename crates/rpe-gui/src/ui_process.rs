//! A process change is opt-in for the active Develop version only. Never
//! stage it as a live edit: record_history would retry a failed save.
use crate::{egui, v2, DevelopVersionId, Module, RpeApp};
use egui::{Context, Id, Ui};
use rpe_core::{develop::offers_v2_switch, ProcessVersion};

#[path = "ui_v2_invite.rs"]
pub(crate) mod invite;

pub(crate) struct Prompt {
    version: DevelopVersionId,
    opener: Id,
    first_save: bool,
    opening: bool,
    error: Option<String>,
    /// Opened by the invitation, which stops asking once the photo switches.
    invited: bool,
}

pub(crate) fn target(app: &RpeApp) -> Option<DevelopVersionId> {
    let state = &app.develop;
    if app.session.module() == Module::Develop
        && state.working_id.is_some()
        && state.working_id == app.session.active_id()
        && state.working_version == state.history.version
        && state.working_id == state.history.asset
        && state.working() == &state.history.settled
        && state.working().process_version == ProcessVersion::V1
    {
        state.working_version
    } else {
        None
    }
}

/// Says where this interface keeps the diagnostic bundle. Short enough for the
/// Classic UI status line at the default window size.
fn switched(ctx: &Context) -> String {
    let route = if v2::enabled(ctx) {
        "Settings > Developer"
    } else {
        "File"
    };
    format!(
        "Switched 1 photo to V2. \
         To report a problem, use {route} > Export Diagnostic Bundle."
    )
}

const HELP: &str = "See what V2 changes before you switch this photo.";

pub(crate) fn recover_detail(app: &mut RpeApp, ui: &mut Ui) -> bool {
    let w = app.develop.working();
    if !offers_v2_switch(w, w.edge_demosaic) {
        return false;
    }
    let supported = app
        .develop
        .working_id
        .and_then(|id| app.asset(id))
        .is_some_and(|asset| rpe_core::render::demosaic::supported(&asset.metadata));
    let ai = crate::denoise_preview::requested(app.develop.working());
    let detail = app.develop.working().ai_denoise.detailed_input();
    let help = if !supported {
        "Choose a Bayer or X-Trans RAW photo to use this setting."
    } else if ai && detail {
        "Denoise recovers fine detail automatically. Turn off Denoise to choose this setting."
    } else if ai {
        "Turn off Denoise to recover fine detail."
    } else {
        "Rebuild fine edges from the original RAW samples. The first preview can take longer."
    };
    let mut enabled = supported
        && if ai {
            detail
        } else {
            app.develop.working().edge_demosaic
        };
    let label = "Recover fine detail";
    let available = supported && !ai;
    if !available && v2::enabled(ui.ctx()) {
        // Keep the reason focusable even when the switch itself is disabled.
        ui.horizontal(|ui| {
            ui.label(label).on_hover_text(help);
            v2::info(ui, help);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(false, |ui| {
                    v2::switch(ui, &mut enabled, label).on_disabled_hover_text(help)
                });
            });
        });
        return false;
    }
    let response = ui
        .add_enabled_ui(available, |ui| v2::toggle(ui, &mut enabled, label))
        .inner;
    if response.changed() {
        app.develop.working_mut().set_edge_demosaic(enabled);
    }
    if !available {
        ui.small(help);
    }
    v2::help(response, help).changed()
}

fn process_toggle(ui: &mut Ui, offered: bool, value: &mut bool, label: &str, help: &str) -> bool {
    if !offered {
        return false;
    }
    let response = v2::toggle(ui, value, label);
    if response.has_focus() && !response.hovered() {
        response.show_tooltip_text(help);
    }
    response.on_hover_text(help).changed()
}

const VIBRANCE_HELP: &str =
    "Increase Vibrance more gently to protect strong colors. Applies above zero.";

pub(crate) fn smooth_vibrance(ui: &mut Ui, enabled: &mut bool) -> bool {
    v2::help(v2::toggle(ui, enabled, "Smooth Vibrance"), VIBRANCE_HELP).changed()
}

/// The photo's own Smooth Vibrance switch, for edits that still have one.
pub(crate) fn photo_vibrance(ui: &mut Ui, settings: &mut rpe_core::DevelopSettings) -> bool {
    rpe_core::develop::supports_smooth_vibrance(settings)
        && offers_v2_switch(settings, settings.smooth_vibrance)
        && smooth_vibrance(ui, &mut settings.smooth_vibrance)
}

pub(crate) fn precision_sharpening(ui: &mut Ui, settings: &mut rpe_core::DevelopSettings) -> bool {
    process_toggle(
        ui,
        offers_v2_switch(settings, settings.float_sharpen),
        &mut settings.float_sharpen,
        "Precision sharpening",
        "Sharpen fine texture in the photo and masks while limiting halos around edges.",
    )
}

pub(crate) fn adaptive_dehaze(ui: &mut Ui, settings: &mut rpe_core::DevelopSettings) -> bool {
    let mut enabled = settings.spatial_dehaze;
    let changed = process_toggle(
        ui,
        offers_v2_switch(settings, enabled),
        &mut enabled,
        "Adaptive Dehaze",
        "Adjust Dehaze to the amount of haze in each area of the photo, including inside masks.",
    );
    if changed {
        rpe_core::develop::set_spatial_dehaze(settings, enabled);
    }
    changed
}

pub(crate) fn controls(app: &mut RpeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        match app.develop.working().process_version {
            ProcessVersion::V2 => {
                let help = "Use newer color, noise and detail processing on this photo.";
                ui.label("Processing").on_hover_text(help);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("V2").on_hover_text(help);
                });
                return;
            }
            ProcessVersion::V1 => ui.label("Process V1").on_hover_text(HELP),
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let version = target(app);
            let button = ui
                .add_enabled(version.is_some(), egui::Button::new("Use V2…"))
                .on_hover_text(HELP)
                .on_disabled_hover_text("Save your current edits before switching to V2.");
            // Only a rendered control can appear as focus in Windows' accessibility tree.
            let restore = button.id.with("process return");
            if ui.data_mut(|d| d.remove_temp::<u64>(restore))
                == Some(ui.ctx().cumulative_frame_nr())
            {
                button.request_focus();
            }
            if let Some(version) = version.filter(|_| button.clicked()) {
                open(app, version, button.id);
            }
        });
    });
}

/// Ask before switching `version` to V2. Focus returns to `opener`.
pub(crate) fn open(app: &mut RpeApp, version: DevelopVersionId, opener: Id) {
    app.develop.process_prompt = Some(Prompt {
        version,
        opener,
        first_save: rpe_catalog::compatibility::needs_process_upgrade(&app.session.catalog)
            .unwrap_or(true),
        opening: true,
        error: None,
        invited: false,
    });
}

const CLOSE_OLDER: &str = "Close older versions of Spiteroom first.";

fn explanation(ui: &mut Ui, prompt: &Prompt) {
    ui.label(
        "Switch only this version of the current photo to V2 without changing the slider values.",
    );
    ui.label("V2 shows more fine detail and changes how the light, color and noise sliders work. Some DNG photos may look brighter or darker.");
    ui.label("You can also import DCP camera profiles.");
    if prompt.first_save {
        ui.add_space(8.);
        ui.strong(CLOSE_OLDER);
        ui.label("Spiteroom will back up and update this catalog. Older versions won’t be able to open it, even if you undo the photo edit.");
    } else {
        ui.label("You can undo this change.");
    }
    if let Some(error) = &prompt.error {
        ui.add_space(8.);
        ui.strong("Couldn’t save the change. This photo still uses V1.");
        ui.collapsing("Show details", |ui| ui.label(error));
    }
}

pub(crate) fn dialog(app: &mut RpeApp, ctx: &Context) {
    let Some(mut prompt) = app.develop.process_prompt.take() else {
        return;
    };
    if target(app) != Some(prompt.version) {
        return;
    }
    let mut confirm = false;
    let mut cancel = false;
    let frame = egui::Frame::window(&ctx.global_style())
        .inner_margin(18)
        .corner_radius(v2::rounding(ctx, 22))
        .fill(v2::glass_color(ctx, 247));
    let modal = egui::Modal::new(Id::new("process upgrade"))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(180., 410.));
            ui.horizontal(|ui| {
                ui.heading("Use V2 for this photo?");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    cancel = v2::icon(ui, "Close", "close").clicked();
                });
            });
            ui.add_space(8.);
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 165.).max(65.))
                .auto_shrink([false, true])
                .show(ui, |ui| explanation(ui, &prompt));
            ui.add_space(12.);
            ui.horizontal(|ui| {
                let neutral = ui.button("Cancel");
                if prompt.opening {
                    neutral.request_focus();
                    prompt.opening = false;
                }
                cancel |= neutral.clicked();
                confirm = ui.button("Use V2").clicked();
            });
        });
    if let Some(pointer) = ctx.pointer_hover_pos().filter(|_| v2::enabled(ctx)) {
        let mut shapes = Vec::new();
        crate::v2_glass::rim(&mut shapes, modal.response.rect, pointer, 0.5);
        ctx.layer_painter(modal.response.layer_id).extend(shapes);
    }
    if cancel || modal.should_close() {
        let next = ctx.cumulative_frame_nr() + 1;
        ctx.data_mut(|d| d.insert_temp(prompt.opener.with("process return"), next));
        ctx.request_repaint();
        return;
    }
    if confirm {
        match app.session.catalog.upgrade_process(prompt.version) {
            Ok(Some(entry)) => {
                app.accept_saved_edit(entry);
                app.status = switched(ctx);
                if prompt.invited {
                    invite::accepted(app);
                }
                ctx.request_repaint();
                return;
            }
            Ok(None) => {
                app.status = "This photo already uses V2. Reopen it to refresh the preview.".into();
                return;
            }
            Err(error) => {
                prompt.error = Some(error.to_string());
                ctx.request_repaint();
            }
        }
    }
    app.develop.process_prompt = Some(prompt);
}

#[cfg(test)]
#[path = "ui_process_tests.rs"]
mod tests;
