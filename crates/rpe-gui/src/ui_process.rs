//! V2 is opt-in, once for a whole catalog or for one photo. Never stage a
//! switch as a live edit: record_history would retry a failed save.
use crate::{egui, v2, DevelopVersionId, Module, RpeApp};
use egui::{Context, Id, Ui};
use rpe_catalog::{compatibility::needs_process_upgrade, v2_choice};
use rpe_core::{develop::offers_v2_switch, ProcessVersion};

#[path = "ui_v2_invite.rs"]
pub(crate) mod invite;
#[path = "ui_v2_switch.rs"]
mod switch;
#[path = "ui_v2_upgrade.rs"]
mod upgrade;

pub(crate) struct Prompt {
    /// The photo version this was opened from, which switches too.
    version: Option<DevelopVersionId>,
    /// That version has edits, so it stays and a new one is made.
    edited: bool,
    opener: Id,
    first_save: bool,
    opening: bool,
    error: Option<String>,
    job: Option<upgrade::Job>,
}

impl Prompt {
    pub(crate) fn upgrading(&self) -> bool {
        self.job.is_some()
    }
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

const HELP: &str = "See what V2 changes before you upgrade.";
const HELP_NOW: &str = "Use V2 for this photo. An edited photo gets a new version.";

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
        crate::v2::note(ui, help);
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
            let agreed = switch::agreed(app);
            let (label, help) = if agreed {
                (UPGRADE_NOW, HELP_NOW)
            } else {
                (UPGRADE, HELP)
            };
            let button = ui
                .add_enabled(version.is_some(), egui::Button::new(label))
                .on_hover_text(help)
                .on_disabled_hover_text("Save your current edits before you upgrade.");
            // Only a rendered control can appear as focus in Windows' accessibility tree.
            let restore = button.id.with("process return");
            if ui.data_mut(|d| d.remove_temp::<u64>(restore))
                == Some(ui.ctx().cumulative_frame_nr())
            {
                button.request_focus();
            }
            if version.is_none() || !button.clicked() {
                return;
            }
            if agreed {
                if let Err(error) = switch::photo(app) {
                    app.status = format!("Couldn’t upgrade this photo to V2. {error}");
                }
            } else {
                open(app, version, button.id);
            }
        });
    });
}

fn modal(ctx: &Context, body: impl FnOnce(&mut Ui)) -> egui::ModalResponse<()> {
    let frame = egui::Frame::window(&ctx.global_style())
        .inner_margin(18)
        .corner_radius(v2::rounding(ctx, 22))
        .fill(v2::glass_color(ctx, 247));
    let modal = egui::Modal::new(Id::new("process upgrade"))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(180., 410.));
            body(ui);
        });
    if let Some(pointer) = ctx.pointer_hover_pos().filter(|_| v2::enabled(ctx)) {
        let mut shapes = Vec::new();
        crate::v2_glass::rim(&mut shapes, modal.response.rect, pointer, 0.5);
        ctx.layer_painter(modal.response.layer_id).extend(shapes);
    }
    modal
}

/// Ask before using V2. With a `version`, that photo can switch on its own.
/// Focus returns to `opener`.
pub(crate) fn open(app: &mut RpeApp, version: Option<DevelopVersionId>, opener: Id) {
    app.develop.process_prompt = Some(Prompt {
        version,
        edited: version.is_some() && !app.develop.working().is_identity(),
        opener,
        first_save: needs_process_upgrade(&app.session.catalog).unwrap_or(true),
        opening: true,
        error: None,
        job: None,
    });
}

/// Answer the question with no. The catalog isn't asked about again.
fn not_now(app: &mut RpeApp) {
    keep_v1(app, "To upgrade to V2 later, open the catalog settings.");
}

/// Use V1 for new photos.
fn keep_v1(app: &mut RpeApp, done: &str) {
    app.status = match v2_choice::turn_off(&app.session.catalog) {
        Ok(()) => done.into(),
        Err(error) => format!("Couldn’t save your choice. {error}"),
    };
}

/// The catalog's choice, in its settings.
pub(crate) fn setting(app: &mut RpeApp, ui: &mut Ui) {
    crate::ui_settings_overlay::heading(ui, "Image processing");
    let mut on = switch::chosen(app);
    let toggle = v2::help(v2::toggle(ui, &mut on, "Use V2 for new photos"), SCOPE);
    if toggle.changed() {
        if on {
            open(app, None, toggle.id);
        } else {
            keep_v1(app, "New photos will use V1.");
        }
    }
}

const SCOPE: &str = "Use V2 for new photos and photos without edits in this catalog. Upgrade edited photos one at a time in Develop.";
const CLOSE_OLDER: &str = concat!(
    "Close older versions of ",
    env!("RPE_BRAND_DISPLAY_NAME"),
    " first."
);
const UPGRADE: &str = "Upgrade to V2…";
const UPGRADE_NOW: &str = "Upgrade to V2";
const CATALOG: &str = "Upgrade catalog";
const PHOTO: &str = "Only this photo";

fn explanation(ui: &mut Ui, prompt: &Prompt) {
    ui.label("V2 shows more fine detail and changes how the light, color and noise sliders work. Some DNG photos may look brighter or darker. You can also import DCP camera profiles.");
    ui.add_space(8.);
    ui.label(SCOPE);
    if prompt.edited {
        ui.add_space(8.);
        ui.label("This photo has edits, so it will get a new version for V2.");
    }
    if prompt.first_save {
        ui.add_space(8.);
        ui.strong(CLOSE_OLDER);
        ui.label(concat!(
            env!("RPE_BRAND_DISPLAY_NAME"),
            " will back up and update this catalog. Older versions won’t be able to open it, even if you go back to V1."
        ));
    }
    if let Some(error) = &prompt.error {
        ui.add_space(8.);
        ui.strong("Couldn’t save the change.");
        ui.collapsing("Show details", |ui| ui.label(error));
    }
}

pub(crate) fn dialog(app: &mut RpeApp, ctx: &Context) {
    let Some(mut prompt) = app.develop.process_prompt.take() else {
        return;
    };
    if let Some(job) = &mut prompt.job {
        match job.poll() {
            None => job.show(ctx),
            Some(Ok(done)) => {
                switch::finish(app, done);
                ctx.request_repaint();
                return;
            }
            Some(Err(error)) => {
                prompt.error = Some(error);
                prompt.job = None;
                ctx.request_repaint();
            }
        }
        app.develop.process_prompt = Some(prompt);
        return;
    }
    if prompt.version.is_some() && target(app) != prompt.version {
        return;
    }
    let mut confirm = false;
    let mut only_photo = false;
    let mut cancel = false;
    let response = modal(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.heading("Upgrade to V2 image processing?");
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
        ui.horizontal_wrapped(|ui| {
            let neutral = ui.button("Cancel");
            if prompt.opening {
                neutral.request_focus();
                prompt.opening = false;
            }
            cancel |= neutral.clicked();
            if prompt.version.is_some() {
                only_photo = ui.button(PHOTO).clicked();
            }
            confirm = ui.button(CATALOG).clicked();
        });
    });
    if cancel || response.should_close() {
        let next = ctx.cumulative_frame_nr() + 1;
        ctx.data_mut(|d| d.insert_temp(prompt.opener.with("process return"), next));
        ctx.request_repaint();
        return;
    }
    if confirm || only_photo {
        ctx.request_repaint();
        prompt.error = None;
        let task = match app.develop.working_id.filter(|_| only_photo) {
            Some(photo) => {
                invite::hide_for_session(ctx);
                upgrade::Task {
                    catalog: false,
                    photo: Some(photo),
                }
            }
            None => upgrade::Task {
                catalog: true,
                photo: app.develop.working_id.filter(|_| prompt.version.is_some()),
            },
        };
        app.commit_edit();
        match upgrade::start(&app.session.catalog, task) {
            Ok(upgrade::Started::Done(done)) => return switch::finish(app, *done),
            Ok(upgrade::Started::Running(job)) => prompt.job = Some(job),
            Err(error) => prompt.error = Some(error),
        }
    }
    app.develop.process_prompt = Some(prompt);
}

#[cfg(test)]
#[path = "ui_process_tests.rs"]
mod tests;
