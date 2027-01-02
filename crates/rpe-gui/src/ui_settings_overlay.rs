#[path = "ui_settings_page.rs"]
mod full;
pub(crate) use full::heading;
#[path = "ui_full_page.rs"]
mod surface;
pub(crate) use surface::page_with_action;
#[cfg(test)]
#[path = "ui_settings_gallery_tests.rs"]
mod gallery_tests;
#[path = "ui_settings_scroll.rs"]
mod scrolling;
#[path = "ui_settings_search.rs"]
mod search;
pub(crate) use search::jump_target;

use super::*;
use crate::ui_update_notice;
impl RpeApp {
    pub(crate) fn settings_overlay_ui(&mut self, ctx: &egui::Context) {
        let Some(mut overlay) = self.overlays.settings.take() else {
            if self.import_flow.overlay.is_none() {
                v2::depart(ctx);
            }
            return;
        };
        crate::widgets_misc::capture::update(ctx, &mut overlay);
        let gallery = v2::enabled(ctx);
        let debug_overlay = self.debug_overlay;
        let mut classic = false;
        let mut diagnostics = false;
        let mut keep_open = true;
        let mut apply = false;
        let mut done = false;
        let mut cancel = false;
        let mut reset = false;
        let mut toggle_debug: Option<bool> = None;
        let mut check_for_updates = false;
        let mut install_update: Option<rpe_update::Release> = None;
        let binding_width = (overlay.max_binding_chars() as f32 * 8.0).max(216.0);

        let body = |ui: &mut egui::Ui| {
            let old = overlay.tab;
            search::show(
                ui,
                &mut overlay,
                gallery,
                self.session.catalog.path().is_some(),
            );

            let mut detail = if gallery {
                full::sections(ui, &mut overlay.tab)
            } else {
                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (SettingsTab::Interface, "Interface"),
                        (SettingsTab::Performance, "Performance"),
                        (SettingsTab::Agents, "AI agents"),
                        (SettingsTab::Keybindings, "Keybindings"),
                        (SettingsTab::Updates, "Updates"),
                        (SettingsTab::Support, "Support"),
                    ] {
                        ui.selectable_value(&mut overlay.tab, tab, label);
                    }
                });
                ui.separator();

                ui.new_child(egui::UiBuilder::new().max_rect(ui.available_rect_before_wrap()))
            };
            if old != overlay.tab && overlay.tab == SettingsTab::Catalog {
                self.refresh_catalog_backups();
            }
            let host = ui;
            let ui = &mut detail;
            full::begin(ui, overlay.tab);
            let keyboard = overlay.tab == SettingsTab::Keybindings;
            let section = overlay.tab;
            let error = overlay.error.is_some() || overlay.message.is_some();
            let mut draw = |ui: &mut egui::Ui| {
                if gallery {
                    ui.heading(
                        egui::RichText::new(match section {
                            SettingsTab::Interface => "Interface",
                            SettingsTab::Performance => "Performance",
                            SettingsTab::Catalog => "Catalog",
                            SettingsTab::Agents => "AI agents",
                            SettingsTab::Updates => "Updates",
                            SettingsTab::Support => "Support",
                            SettingsTab::Keybindings => "Keyboard",
                        })
                        .size(26.)
                        .strong(),
                    );
                    ui.add_space(10.);
                }
                match section {
                    SettingsTab::Interface => {
                        classic = crate::ui_preview_choice::controls(self, ui, !overlay.is_dirty());
                        if gallery {
                            full::heading(ui, "Appearance");
                            v2::appearance(ui);
                            v2::interface_size(ui);
                            ui.add_space(12.);
                            v2::lens_settings(ui, |ui| {
                                full::clipping(ui, &mut overlay.clip_overlay_flash)
                            });
                        }
                        scrolling::controls(ui, &mut overlay);
                    }
                    SettingsTab::Catalog => self.catalog_preferences(ui),
                    SettingsTab::Agents => crate::ui_agents::page(self, ui),
                    SettingsTab::Performance => {
                        crate::graphics::Edit::show(ui, &mut overlay.performance)
                    }
                    SettingsTab::Keybindings => full::keyboard(ui, &mut overlay, binding_width),
                    SettingsTab::Updates => {
                        let UpdateFlow {
                            checker,
                            installer,
                            state: update_state,
                            last_check,
                            last_notes,
                            ..
                        } = &mut self.update_flow;

                        check_for_updates = crate::ui_catalog::updates(
                            ui,
                            checker.is_busy(),
                            update_state.last_check.as_deref(),
                            matches!(last_check, Some(UpdateCheckOutcome::UpToDate)),
                        );
                        search::toggle(
                            ui,
                            &mut overlay.auto_check_updates,
                            "Automatically check for updates",
                        );
                        if !gallery {
                            full::clipping(ui, &mut overlay.clip_overlay_flash);
                        }
                        ui.horizontal(|ui| {
                            ui.label(if gallery { "Channel" } else { "Channel:" });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    // Only one update channel exists.
                                    ui.label(overlay.channel.label());
                                },
                            );
                        });
                        if let Some(outcome) = &*last_check {
                            match outcome {
                                UpdateCheckOutcome::UpToDate => {}
                                UpdateCheckOutcome::Available { version, release } => {
                                    ui.add_space(if gallery { 12.0 } else { 8.0 });
                                    let choice = ui_update_notice::update_callout(
                                        ui,
                                        version,
                                        last_notes.as_deref(),
                                        installer,
                                    );
                                    if choice.install {
                                        install_update = Some(release.clone());
                                    }
                                    if choice.release_page {
                                        if let Err(e) = platform::open_url(&release.html_url) {
                                            overlay.error = Some(e);
                                        }
                                    }
                                }
                                UpdateCheckOutcome::Failed(e) => {
                                    ui.add_space(8.0);
                                    ui.colored_label(
                                        ui.visuals().error_fg_color,
                                        format!("Check failed: {e}"),
                                    );
                                }
                            }
                        }
                    }

                    SettingsTab::Support => {
                        full::heading(ui, "Feedback");
                        crate::diagnostics::feedback::settings_row(
                            &mut self.support_flow.feedback,
                            ui,
                        );
                        ui.add_space(18.);
                        full::heading(ui, "Diagnostics");
                        ui.horizontal(|ui| {
                            search::label(ui, "Diagnostic bundle");
                            diagnostics = full::action(ui, true, "Export Diagnostic Bundle…");
                        });
                        let mut show_debug = debug_overlay;
                        if crate::ui_settings_overlay::jump_target(
                            "Show debug overlay",
                            v2::toggle(ui, &mut show_debug, "Show debug overlay"),
                        )
                        .changed()
                        {
                            toggle_debug = Some(show_debug);
                        }
                        full::crash_reports(
                            ui,
                            &mut self.support_flow.panic_recovery,
                            &mut overlay.error,
                        );
                    }
                }
            };

            if gallery {
                let height = (ui.available_height() - if error { 115. } else { 60. }).max(65.);
                let mut view =
                    ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                        ui.cursor().min,
                        egui::vec2(ui.available_width(), height),
                    )));
                if keyboard {
                    draw(&mut view);
                } else {
                    let scrolled = egui::ScrollArea::vertical()
                        .id_salt(("settings", section as u8))
                        .auto_shrink([false, false])
                        .show(&mut view, draw);
                    crate::v2::settle_scroll(ctx, scrolled);
                }
                ui.allocate_space(egui::vec2(ui.available_width(), height));
            } else {
                full::classic_detail(ui, section, keyboard, draw);
            }
            search::clear_target(ctx);
            if let Some(error) = &overlay.error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            } else if let Some(message) = &overlay.message {
                ui.label(message);
            }

            ui.separator();
            ui.horizontal(|ui| {
                if overlay.tab == SettingsTab::Keybindings
                    && ui.button(v2::destructive(ui, "Reset Defaults")).clicked()
                {
                    reset = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui_import_overlay::dialog::cancel(ui) {
                        cancel = true;
                    }
                    let done_button = ui.button("Done");
                    done |= if overlay.is_dirty() {
                        done_button.clicked()
                    } else {
                        crate::mouse_click::clicked(&done_button)
                    };
                    if overlay.is_dirty() && ui.button("Apply").clicked() {
                        apply = true;
                    }
                });
            });
            if !gallery {
                host.advance_cursor_after_rect(detail.min_rect());
            }
        };
        if gallery {
            let back = surface::page(ctx, "Settings", body);
            if back
                && self.support_flow.diagnostics_dialog.is_none()
                && self.overlays.integrity.is_none()
            {
                if overlay.confirm.is_some() {
                    overlay.confirm = None;
                } else {
                    cancel = true;
                }
            }
        } else {
            let window = egui::Window::new("Settings")
                .collapsible(false)
                .resizable(true)
                .default_size(egui::vec2(860.0, 560.0))
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .open(&mut keep_open)
                .show(ctx, body);
            crate::v2_focus::hold(&window);
            if crate::input_owner::escape_dialog(ctx) {
                match &mut overlay.confirm {
                    Some(_) => overlay.confirm = None,
                    None => cancel = true,
                }
            }
        }
        if classic {
            crate::ui_preview_choice::switch(self, ctx);
            return;
        }
        self.overlays.settings = Some(overlay);
        if diagnostics {
            self.open_diagnostics_overlay();
        }
        if let Some(show) = toggle_debug {
            self.debug_overlay = show;
        }
        if check_for_updates {
            self.start_update_check(ctx, false);
        }
        if let Some(release) = install_update {
            self.start_update_install(ctx, release);
        }

        let mut close_overlay = false;
        if reset {
            if let Some(overlay) = &mut self.overlays.settings {
                overlay.confirm = Some(SettingsConfirm::ResetDefaults);
            }
        } else if apply || done {
            if self.apply_settings_overlay() {
                if let Some(overlay) = &mut self.overlays.settings {
                    if let Some(edit) = &mut overlay.performance {
                        if let Err(error) = edit.apply(ctx) {
                            overlay.error =
                                Some(format!("Could not save performance settings. {error}"));
                            return;
                        }
                    }
                    overlay.mark_saved();
                }
                if done {
                    close_overlay = true;
                }
            }
        } else if cancel || !keep_open {
            if let Some(overlay) = &mut self.overlays.settings {
                if overlay.is_dirty() {
                    overlay.confirm = Some(SettingsConfirm::DiscardChanges);
                } else {
                    close_overlay = true;
                }
            }
        }

        let confirm = self.overlays.settings.as_ref().and_then(|o| o.confirm);
        if let Some(confirm) = confirm {
            let overlay = match &mut self.overlays.settings {
                Some(o) => o,
                None => return,
            };
            let (title, message, action) = match confirm {
                SettingsConfirm::ResetDefaults => (
                    "Reset keybindings?",
                    "Restore every binding in the editor to its default value? Choose Apply or Done afterwards to save.",
                    "Reset Defaults",
                ),
                SettingsConfirm::DiscardChanges => (
                    "Discard changes?",
                    "Close Settings and discard unapplied changes?",
                    "Discard",
                ),
            };
            let mut heading = egui::RichText::new(title);
            let mut frame = egui::Frame::window(&ctx.global_style());
            if gallery {
                heading = heading.color(egui::Color32::LIGHT_RED);
                frame = frame.stroke(egui::Stroke::new(1., egui::Color32::LIGHT_RED));
            }
            let window = egui::Window::new(heading)
                .frame(frame)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(message);
                    ui.separator();
                    ui.horizontal(|ui| {
                        if crate::mouse_click::button(ui, "Cancel") {
                            overlay.confirm = None;
                        }
                        if ui.button(v2::destructive(ui, action)).clicked() {
                            match confirm {
                                SettingsConfirm::ResetDefaults => {
                                    overlay.reset_defaults();
                                    overlay.confirm = None;
                                }
                                SettingsConfirm::DiscardChanges => {
                                    close_overlay = true;
                                }
                            }
                        }
                    });
                });
            crate::v2_focus::hold(&window);
        }

        if close_overlay {
            if gallery {
                full::closed(ctx);
            }
            self.overlays.settings = None;
        }
    }
}
