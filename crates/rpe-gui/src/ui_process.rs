//! A process change is opt-in for the active Develop version only. Never
//! stage it as a live edit: record_history would retry a failed save.
use crate::{egui, v2, DevelopVersionId, Module, RpeApp};
use egui::{Context, Id, Ui};
use rpe_core::ProcessVersion;

pub(crate) struct Prompt {
    version: DevelopVersionId,
    opener: Id,
    first_save: bool,
    opening: bool,
    error: Option<String>,
}

fn target(app: &RpeApp) -> Option<DevelopVersionId> {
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

const HELP: &str = "Review V2 noise reduction, DNG brightness and local camera profiles.";

pub(crate) fn recover_detail(app: &mut RpeApp, ui: &mut Ui) -> bool {
    if app.develop.working().process_version != ProcessVersion::V2 {
        return false;
    }
    let supported = app
        .develop
        .working_id
        .and_then(|id| app.asset(id))
        .is_some_and(|asset| rpe_core::render::demosaic::supported(&asset.metadata));
    let ai = crate::denoise_preview::requested(app.develop.working());
    let help = if !supported {
        "Choose a Bayer or X-Trans RAW photo to use this setting."
    } else if ai {
        "Turn off Denoise to recover fine detail."
    } else {
        "Rebuild fine edges from the original RAW samples. The first preview can take longer."
    };
    let response = ui
        .add_enabled_ui(supported && !ai, |ui| {
            v2::toggle(
                ui,
                &mut app.develop.working_mut().edge_demosaic,
                "Recover fine detail",
            )
        })
        .inner;
    if !supported || ai {
        // Disabled controls are skipped by keyboard navigation.
        ui.small(help);
    } else if response.has_focus() && !response.hovered() {
        response.show_tooltip_text(help);
    }
    response
        .on_hover_text(help)
        .on_disabled_hover_text(help)
        .changed()
}

fn process_toggle(
    ui: &mut Ui,
    version: ProcessVersion,
    value: &mut bool,
    label: &str,
    help: &str,
) -> bool {
    if version != ProcessVersion::V2 {
        return false;
    }
    let response = v2::toggle(ui, value, label);
    if response.has_focus() && !response.hovered() {
        response.show_tooltip_text(help);
    }
    response.on_hover_text(help).changed()
}

pub(crate) fn precision_sharpening(ui: &mut Ui, settings: &mut rpe_core::DevelopSettings) -> bool {
    process_toggle(
        ui,
        settings.process_version,
        &mut settings.float_sharpen,
        "Precision sharpening",
        "Sharpen fine texture in the photo and masks while limiting halos around edges.",
    )
}

pub(crate) fn adaptive_dehaze(ui: &mut Ui, settings: &mut rpe_core::DevelopSettings) -> bool {
    process_toggle(
        ui,
        settings.process_version,
        &mut settings.spatial_dehaze,
        "Adaptive Dehaze",
        "Adjust Dehaze to the amount of haze in each area of the photo, including inside masks.",
    )
}

pub(crate) fn controls(app: &mut RpeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        match app.develop.working().process_version {
            ProcessVersion::V2 => {
                ui.label("Process V2").on_hover_text(
                    "Use V2 noise reduction, DNG brightness and local camera profiles.",
                );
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
            if button.clicked() {
                app.develop.process_prompt = version.map(|version| Prompt {
                    version,
                    opener: button.id,
                    first_save: rpe_catalog::compatibility::needs_process_upgrade(
                        &app.session.catalog,
                    )
                    .unwrap_or(true),
                    opening: true,
                    error: None,
                });
            }
        });
    });
}

const CLOSE_OLDER: &str = "Close older versions of Spiteroom first.";

fn explanation(ui: &mut Ui, prompt: &Prompt) {
    ui.label("Only this version of the current photo will switch to V2. Your slider values will stay the same.");
    ui.label("V2 changes how manual noise reduction preserves detail. Some DNG photos may look brighter or darker.");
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
    let mut frame = egui::Frame::window(&ctx.global_style())
        .inner_margin(18)
        .corner_radius(22);
    if v2::enabled(ctx) {
        frame = frame.fill(v2::glass_color(ctx, 247));
    }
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
        ctx.memory_mut(|m| m.request_focus(prompt.opener));
        return;
    }
    if confirm {
        match app.session.catalog.upgrade_process(prompt.version) {
            Ok(Some(entry)) => {
                app.accept_saved_edit(entry);
                app.status = "This photo now uses V2.".into();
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
mod tests {
    use super::*;
    use crate::smoke_helpers::{app_in_develop, app_with_photos, fake_asset};
    use egui_kittest::{kittest::Queryable, Harness};

    fn harness(app: RpeApp) -> Harness<'static, RpeApp> {
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                app.develop_profile_controls(ui);
                app.record_history(ui.ctx());
                dialog(app, ui.ctx());
            },
            app,
        );
        h.set_size(egui::vec2(550., 490.));
        h.run();
        h
    }

    #[test]
    fn adaptive_dehaze_is_keyboard_accessible_and_undoable_in_v2() {
        let (app, _) = app_in_develop();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                if app.color_controls(ui, false) {
                    app.stage_working(rpe_catalog::DevelopAction::Auto);
                }
                app.record_history(ui.ctx());
            },
            app,
        );
        h.set_size(egui::vec2(480., 550.));
        h.run();
        assert!(h.query_by_label("Adaptive Dehaze").is_none());
        h.state_mut().develop.working_mut().upgrade_process();
        h.state_mut().commit_edit();
        h.run();
        h.get_by_label("Adaptive Dehaze").focus();
        h.run();
        h.key_press(egui::Key::Space);
        h.run();
        assert!(h.state().develop.working().uses_spatial_dehaze());
        h.state_mut().undo();
        assert!(!h.state().develop.working().uses_spatial_dehaze());
        assert_eq!(
            h.state().develop.working().process_version,
            ProcessVersion::V2
        );
    }

    #[test]
    fn adaptive_tone_is_an_undoable_v2_choice() {
        let (app, _) = app_in_develop();
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                if app.light_controls(ui, false) {
                    app.stage_working(rpe_catalog::DevelopAction::Auto);
                }
                app.record_history(ui.ctx());
            },
            app,
        );
        h.set_size(egui::vec2(420., 510.));
        h.run();
        assert!(h.query_by_label("Adaptive tone").is_none());
        h.state_mut().develop.working_mut().upgrade_process();
        h.state_mut().commit_edit();
        h.run();
        h.get_by_label("Adaptive tone").click();
        h.run();
        assert!(h.state().develop.working().uses_local_tone());
        h.state_mut().undo();
        assert!(!h.state().develop.working().uses_adaptive_tone());
        h.state_mut().redo();
        assert!(h.state().develop.working().uses_local_tone());
        assert_eq!(
            h.state().develop.working().process_version,
            ProcessVersion::V2
        );
    }

    #[test]
    fn keyboard_open_cancel_and_escape_leave_history_untouched() {
        let (app, _) = app_in_develop();
        let mut h = harness(app);
        let count = h.state().develop.develop_history.len();
        for key in [egui::Key::Escape, egui::Key::Enter] {
            h.get_by_label("Use V2…").focus();
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
            assert!(h.get_by_label("Cancel").is_focused());
            assert!(h.query_by_label(CLOSE_OLDER).is_some());
            h.key_press(key);
            h.run();
            assert!(h.state().develop.process_prompt.is_none());
            assert_eq!(
                h.state().develop.working().process_version,
                ProcessVersion::V1
            );
            assert_eq!(h.state().develop.develop_history.len(), count);
        }
    }

    #[test]
    fn confirm_changes_only_this_photo_and_undo_keeps_catalog_upgrade() {
        let (mut app, ids) = app_with_photos(2);
        app.develop.working_mut().shadows = 48.;
        app.commit_edit();
        let before = app.develop.working().clone();
        let mut h = harness(app);
        h.get_by_label("Use V2…").click();
        h.run();
        assert_eq!(h.state().develop.working(), &before);
        h.get_by_label("Use V2").click();
        h.run();
        assert!(h.query_by_label("Process V2").is_some());
        assert!(h.query_by_label("Use V2…").is_none());
        let after = h.state().develop.working().clone();
        assert_eq!(after.process_version, ProcessVersion::V2);
        assert_eq!(after.shadows, 48.);
        assert_eq!(h.state().asset(ids[0]).unwrap().develop, after);
        assert_eq!(
            h.state()
                .session
                .catalog
                .get(ids[1])
                .unwrap()
                .unwrap()
                .develop
                .process_version,
            ProcessVersion::V1
        );
        h.state_mut().undo();
        h.run();
        assert_eq!(h.state().develop.working(), &before);
        h.get_by_label("Use V2…").click();
        h.run();
        assert!(h.query_by_label(CLOSE_OLDER).is_none());
        h.get_by_label("Cancel").click();
        h.run();
        h.state_mut().redo();
        h.run();
        assert_eq!(h.state().develop.working(), &after);
    }

    #[test]
    fn photo_switch_discards_confirmation() {
        let (app, ids) = app_with_photos(2);
        let mut h = harness(app);
        h.get_by_label("Use V2…").click();
        h.run();
        assert!(h.state().develop.process_prompt.is_some());
        h.state_mut().session.set_active(ids[1]);
        h.state_mut().sync_working();
        h.run();
        assert!(h.state().develop.process_prompt.is_none());
        assert_eq!(
            h.state().develop.working().process_version,
            ProcessVersion::V1
        );
    }

    #[test]
    fn blocked_backup_leaves_no_pending_edit_for_a_later_frame() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("catalog.rpedb");
        let (cat, _) = rpe_catalog::management::create_catalog(&path).unwrap();
        let id = cat.insert_asset(&fake_asset()).unwrap();
        let mut app = RpeApp::new(cat);
        app.session.set_active(id);
        app.session.enter_module(Module::Develop);
        app.sync_working();
        let backups = rpe_catalog::backup::backups_dir(&path);
        if backups.exists() {
            std::fs::rename(&backups, temp.path().join("scheduled")).unwrap();
        }
        std::fs::write(&backups, b"occupied").unwrap();
        let mut h = harness(app);
        h.get_by_label("Use V2…").click();
        h.run();
        h.get_by_label("Use V2").click();
        h.run();
        assert!(h.query_by_label("Show details").is_some());
        std::fs::remove_file(&backups).unwrap();
        h.get_by_label("Cancel").click();
        h.run();
        h.state_mut().develop.working_mut().exposure = 0.5;
        h.run();
        let saved = h.state().session.catalog.get(id).unwrap().unwrap().develop;
        assert_eq!(saved.process_version, ProcessVersion::V1);
        assert_eq!(saved.exposure, 0.5);
        assert_eq!(h.state().develop.working(), &saved);
        assert_eq!(h.state().asset(id).unwrap().develop, saved);
        assert_eq!(h.state().develop.history.undo.len(), 1);
    }
}
