//! `impl RpeApp` methods for the Settings overlay window.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

use crate::{ui_update_notice, update_notice};

impl RpeApp {
    pub(crate) fn settings_overlay_ui(&mut self, ctx: &egui::Context) {
        // Same borrow split as the import and export overlays: the window body
        // needs `&mut` the overlay plus the update-flow fields and
        // `debug_overlay`, all distinct fields of `self`. Destructuring names
        // them disjointly, so the overlay renders in place rather than being
        // cloned every frame.
        let UpdateFlow {
            checker,
            installer,
            state: update_state,
            last_check,
            last_notes_summary,
            ..
        } = &mut self.update_flow;
        let debug_overlay = self.debug_overlay;
        let Some(overlay) = self.overlays.settings.as_mut() else {
            return;
        };

        let mut keep_open = true;
        let mut apply = false;
        let mut done = false;
        let mut cancel = false;
        let mut reset = false;
        let mut toggle_debug: Option<bool> = None;
        let mut check_for_updates = false;
        // The release to install, set by the Updates tab's "Install update"
        // button. Acted on after the Settings window closure so it isn't
        // borrowing `self.update_flow.last_check` immutably at the same time.
        let mut install_update: Option<rpe_update::Release> = None;
        let binding_width = (overlay.max_binding_chars() as f32 * 8.0).max(150.0);

        egui::Window::new("Settings")
            .collapsible(false)
            .resizable(true)
            .default_size(egui::vec2(860.0, 560.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(overlay.tab == SettingsTab::Keybindings, "Keybindings")
                        .clicked()
                    {
                        overlay.tab = SettingsTab::Keybindings;
                    }
                    if ui
                        .selectable_label(overlay.tab == SettingsTab::Updates, "Updates")
                        .clicked()
                    {
                        overlay.tab = SettingsTab::Updates;
                    }
                    if ui
                        .selectable_label(overlay.tab == SettingsTab::Developer, "Developer")
                        .clicked()
                    {
                        overlay.tab = SettingsTab::Developer;
                    }
                });
                ui.separator();

                match overlay.tab {
                    SettingsTab::Keybindings => {
                        let scroll_height = (ui.available_height() - 78.0).max(180.0);
                        egui::ScrollArea::vertical()
                            .max_height(scroll_height)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for context in overlay.contexts() {
                                    ui.add_space(4.0);
                                    ui.heading(context);
                                    ui.separator();
                                    egui::Grid::new(format!("settings_keybindings_{context}"))
                                        .num_columns(5)
                                        .striped(true)
                                        .spacing([14.0, 6.0])
                                        .show(ui, |ui| {
                                            ui.strong("Action");
                                            ui.strong("Binding");
                                            ui.strong("Alternate");
                                            ui.strong("Default");
                                            ui.strong("Id");
                                            ui.end_row();

                                            let mut i = 0;
                                            while i < overlay.rows.len() {
                                                if overlay.rows[i].context != context
                                                    || overlay.rows[i].is_alternate
                                                {
                                                    i += 1;
                                                    continue;
                                                }

                                                let alt_idx = overlay
                                                    .rows
                                                    .iter()
                                                    .enumerate()
                                                    .skip(i + 1)
                                                    .find_map(|(idx, row)| {
                                                        (row.context == context
                                                            && row.action == overlay.rows[i].action
                                                            && row.is_alternate)
                                                            .then_some(idx)
                                                    });

                                                if let Some(alt_idx) = alt_idx {
                                                    let (left, right) =
                                                        overlay.rows.split_at_mut(alt_idx);
                                                    let primary = &mut left[i];
                                                    let alternate = &mut right[0];
                                                    ui.label(&primary.action);
                                                    settings_binding_cell(
                                                        ui,
                                                        primary,
                                                        binding_width,
                                                    );
                                                    settings_binding_cell(
                                                        ui,
                                                        alternate,
                                                        binding_width,
                                                    );
                                                    ui.monospace(&primary.default_chord);
                                                    ui.monospace(&primary.id);
                                                    ui.end_row();
                                                } else {
                                                    let row = &mut overlay.rows[i];
                                                    ui.label(&row.action);
                                                    settings_binding_cell(ui, row, binding_width);
                                                    ui.label("");
                                                    ui.monospace(&row.default_chord);
                                                    ui.monospace(&row.id);
                                                    ui.end_row();
                                                }

                                                i += 1;
                                            }
                                        });
                                }
                            });
                    }
                    SettingsTab::Updates => {
                        ui.checkbox(
                            &mut overlay.auto_check_updates,
                            "Automatically check for updates",
                        );
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);
                        ui.checkbox(
                            &mut overlay.clip_overlay_flash,
                            "Flash Develop clipping overlay",
                        )
                        .on_hover_text(
                            "Pulses the highlight/shadow clipping warning instead of a static tint.",
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label("Channel:");
                            // Read-only: only one channel exists today, so a
                            // working switcher has nothing to switch between.
                            // Revisit once a second channel (e.g. nightly, #185)
                            // actually ships.
                            ui.add_enabled_ui(false, |ui| {
                                egui::ComboBox::new("settings_update_channel", "")
                                    .selected_text(overlay.channel.label())
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut overlay.channel,
                                            settings::Channel::Stable,
                                            settings::Channel::Stable.label(),
                                        );
                                    });
                            });
                        });
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !checker.is_busy(),
                                    egui::Button::new("Check now"),
                                )
                                .clicked()
                            {
                                check_for_updates = true;
                            }
                            if checker.is_busy() {
                                ui.spinner();
                                ui.label("Checking…");
                            }
                        });
                        match update_state.last_check.as_deref() {
                            Some(when) => ui.label(
                                egui::RichText::new(format!("Last checked: {when}")).weak(),
                            ),
                            None => ui.label(egui::RichText::new("Last checked: never").weak()),
                        };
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
                        let mut show_debug = debug_overlay;
                        if ui.checkbox(&mut show_debug, "Show debug overlay").changed() {
                            toggle_debug = Some(show_debug);
                        }
                    }
                }

                if let Some(error) = &overlay.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                } else if let Some(message) = &overlay.message {
                    ui.label(message);
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if overlay.tab == SettingsTab::Keybindings
                        && ui.button("Reset Defaults").clicked()
                    {
                        reset = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                        if ui.button("Done").clicked() {
                            done = true;
                        }
                        if ui.button("Apply").clicked() {
                            apply = true;
                        }
                    });
                });
            });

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
                    "Close Settings and discard unapplied keybinding changes?",
                    "Discard",
                ),
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(message);
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Keep Editing").clicked() {
                            overlay.confirm = None;
                        }
                        if ui.button(action).clicked() {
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
