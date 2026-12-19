#[path = "ui_settings_page.rs"]
mod full;
pub(crate) use full::{heading, page};
#[cfg(test)]
#[path = "ui_settings_gallery_tests.rs"]
mod gallery_tests;

use super::*;

use crate::{ui_update_notice, update_notice};

impl RpeApp {
    pub(crate) fn settings_overlay_ui(&mut self, ctx: &egui::Context) {
        let Some(mut overlay) = self.overlays.settings.take() else {
            return;
        };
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
        // Defer installation until we release the update flow borrow.

        let mut install_update: Option<rpe_update::Release> = None;
        let binding_width = (overlay.max_binding_chars() as f32 * 8.0).max(150.0);

        let body = |ui: &mut egui::Ui| {
            let old = overlay.tab;

            let mut detail = if gallery {
                full::sections(ui, &mut overlay.tab)
            } else {
                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (SettingsTab::Interface, "Interface"),
                        (SettingsTab::Keybindings, "Keybindings"),
                        (SettingsTab::Updates, "Updates"),
                        (SettingsTab::Developer, "Developer"),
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
                            SettingsTab::Catalog => "Catalog",
                            SettingsTab::Updates => "Updates",
                            SettingsTab::Developer => "Developer",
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
                            v2::lens_settings(ui);
                            ui.weak("Appearance and size changes save automatically.");
                            ui.add_space(12.);
                            full::clipping(ui, &mut overlay.clip_overlay_flash);
                        }
                    }
                    SettingsTab::Catalog => self.catalog_preferences(ui),
                    SettingsTab::Keybindings => full::keyboard(ui, &mut overlay, binding_width),
                    SettingsTab::Updates => {
                        let UpdateFlow {
                            checker,
                            installer,
                            state: update_state,
                            last_check,
                            last_notes_summary,
                            ..
                        } = &mut self.update_flow;

                        if gallery {
                            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                        }
                        ui.add_space(6.);
                        ui.horizontal_wrapped(|ui| {
                            ui.weak(format!(
                                "Last checked: {}",
                                update_state.last_check.as_deref().unwrap_or("never")
                            ));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    check_for_updates = ui
                                        .add_enabled(
                                            !checker.is_busy(),
                                            egui::Button::new("Check now"),
                                        )
                                        .clicked();
                                    if checker.is_busy() {
                                        ui.spinner();
                                    }
                                },
                            );
                        });
                        ui.add_space(8.);
                        v2::toggle(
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
                            ui.add_space(8.0);
                            match outcome {
                                UpdateCheckOutcome::UpToDate => {
                                    ui.label(format!(
                                        "{} v{} is up to date.",
                                        branding::APP_NAME,
                                        rpe_update::Version::current()
                                    ));
                                }
                                UpdateCheckOutcome::Available { version, release } => {
                                    // The result is a callout, not another line
                                    // of settings prose: a framed group with a
                                    // headline, the version, and the actions,
                                    // so the one part of this tab that asks for
                                    // a decision reads as one block.
                                    egui::Frame::group(ui.style()).show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.colored_label(
                                                update_notice::accent(ui.visuals()),
                                                egui::RichText::new(format!(
                                                    "Update available: v{version}"
                                                ))
                                                .strong(),
                                            );
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "You have v{}.",
                                                    rpe_update::Version::current()
                                                ))
                                                .weak(),
                                            );
                                            if let Some(summary) = &*last_notes_summary {
                                                ui.add_space(4.0);
                                                ui.label(summary);
                                            }
                                            ui.add_space(8.0);
                                            ui.horizontal(|ui| {
                                                let (install, release_page) =
                                                    ui_update_notice::update_actions(
                                                        ui,
                                                        installer.is_busy(),
                                                        "settings_updates",
                                                    );
                                                if install {
                                                    install_update = Some(release.clone());
                                                }
                                                if release_page {
                                                    if let Err(e) =
                                                        platform::open_url(&release.html_url)
                                                    {
                                                        overlay.error = Some(e);
                                                    }
                                                }
                                            });
                                            installer.render_status(ui);
                                        });
                                    });
                                }
                                UpdateCheckOutcome::Failed(e) => {
                                    ui.colored_label(
                                        ui.visuals().error_fg_color,
                                        format!("Check failed: {e}"),
                                    );
                                }
                            }
                        }
                    }

                    SettingsTab::Developer => {
                        if gallery {
                            diagnostics = full::action(ui, true, "Export Diagnostic Bundle…");
                        }
                        let mut show_debug = debug_overlay;
                        if v2::toggle(ui, &mut show_debug, "Show debug overlay").changed() {
                            toggle_debug = Some(show_debug);
                        }
                        if gallery {
                            full::crash_reports(
                                ui,
                                &mut self.support_flow.panic_recovery,
                                &mut overlay.error,
                            );
                        }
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
                    egui::ScrollArea::vertical()
                        .id_salt(("settings", section as u8))
                        .auto_shrink([false, false])
                        .show(&mut view, draw);
                }
                ui.allocate_space(egui::vec2(ui.available_width(), height));
            } else {
                ui.scope(draw);
            }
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
                    if ui.button("Done").clicked() {
                        done = true;
                    }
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
            let back = page(ctx, "Settings", body);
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
            egui::Window::new("Settings")
                .collapsible(false)
                .resizable(true)
                .default_size(egui::vec2(860.0, 560.0))
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .open(&mut keep_open)
                .show(ctx, body);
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

        // Everything below runs after the window closure, so the overlay is
        // re-borrowed from its field between the `&mut self` calls above.
        let mut close_overlay = false;
        if reset {
            if let Some(overlay) = &mut self.overlays.settings {
                overlay.confirm = Some(SettingsConfirm::ResetDefaults);
            }
        } else if apply || done {
            if self.apply_settings_overlay() {
                if let Some(overlay) = &mut self.overlays.settings {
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
            egui::Window::new(egui::RichText::new(title).color(egui::Color32::LIGHT_RED))
                .frame(
                    egui::Frame::window(&ctx.global_style())
                        .stroke(egui::Stroke::new(1., egui::Color32::LIGHT_RED)),
                )
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(message);
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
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
        }

        if close_overlay {
            self.overlays.settings = None;
        }
    }
}
