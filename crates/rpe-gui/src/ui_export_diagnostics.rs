//! `impl RpeApp` methods for the export and diagnostics overlays.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Draw the export-configuration overlay (File → Export): a modal window of
    /// tunable options plus Export/Cancel. New export options are added here.
    pub(crate) fn export_overlay(&mut self, ctx: &egui::Context) {
        let busy = self.export_flow.exporter.is_busy();
        let renaming = self.overlays.rename.is_busy();
        // What the "Images" row shows: the single filename, or "N images".
        // Resolved *before* the dialog is borrowed, because it reads
        // `self.assets` — computing it first is what lets the dialog be
        // borrowed in place below instead of cloned every frame.
        // `assets` (in `export_flow`) and the asset snapshot are disjoint
        // fields, so both are borrowed at once without cloning either.
        let snapshot = &self.assets;
        let Some(dialog) = self.export_flow.dialog.as_mut() else {
            return;
        };
        let subject = match dialog.assets.as_slice() {
            [only] => snapshot
                .get(*only)
                .map(|a| truncate(&a.filename, 32))
                .unwrap_or_default(),
            many => format!("{} images", many.len()),
        };

        let mut keep_open = true;
        let mut do_export = false;
        let mut save_as = false;
        let mut cancel = false;
        // Set the width on the window before egui computes its content clip rect.
        let width = (ctx.content_rect().width() - 56.).clamp(180., 400.);
        let window = egui::Window::new("Export")
            .min_width(width)
            .max_width(width)
            .frame(
                v2::workspace_frame(ctx)
                    .inner_margin(16)
                    .corner_radius(v2::rounding(ctx, 16)),
            )
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Export");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if v2::icon(ui, "Close export", "close").clicked() {
                            keep_open = false;
                        }
                    });
                });
                let popup_open = egui::Popup::is_any_open(ctx);
                egui::ScrollArea::vertical()
                    .id_salt("export body")
                    .max_height((ctx.content_rect().height() - 165.).max(80.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        let label = if dialog.assets.len() == 1 {
                            "Image"
                        } else {
                            "Images"
                        };
                        v2::setting_row(
                            ui,
                            label,
                            "Save the current edits for these photos.",
                            |ui| {
                                ui.add(egui::Label::new(subject).truncate());
                            },
                        );
                        v2::setting_row(ui, "Format", "Save full-resolution JPEGs.", |ui| {
                            ui.label("JPEG")
                        });
                        dialog.destination.controls(ui, platform::pick_folder);
                        let quality = egui::Slider::new(&mut dialog.quality, 1..=100);
                        if v2::enabled(ctx) {
                            crate::v2_develop::adjustment_row(ui, "Quality", quality);
                        } else {
                            ui.add(quality.text("Quality"));
                        }
                        // A combo can close while painting. This Escape belongs to it.
                        dialog.output.controls(
                            ui,
                            self.preview_state.screen.proof(),
                            platform::pick_rgb_profile,
                        );
                        if let Some(e) = &dialog.destination.error {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(e).color(ui.visuals().error_fg_color),
                                )
                                .wrap(),
                            );
                        }
                    });
                if !popup_open
                    && !egui::Popup::is_any_open(ctx)
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                {
                    cancel = true;
                }

                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !busy
                                && !renaming
                                && dialog.output.ready()
                                && dialog.destination.ready(),
                            egui::Button::new("Export"),
                        )
                        .on_hover_text("Save full-resolution JPEGs with unique names")
                        .clicked()
                    {
                        do_export = true;
                    }
                    if dialog.assets.len() == 1 && !dialog.destination.is_agent() {
                        save_as = ui
                            .add_enabled(
                                !busy && !renaming && dialog.output.ready(),
                                egui::Button::new("Save as…"),
                            )
                            .clicked();
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
                if busy {
                    if let Some((done, total)) = self
                        .export_flow
                        .exporter
                        .progress()
                        .filter(|&(_, total)| total > 0)
                    {
                        crate::denoise_preview::progress(ui, done as u64, total as u64, "%", 1.);
                    } else {
                        crate::tasks::pending(ui, "Exporting…");
                    }
                }
                if renaming {
                    ui.label(rename_flow::BUSY);
                }
            });

        crate::v2_focus::hold(&window);

        // The dialog borrow ends here; `start_export` needs all of `self`.
        // `assets` is cloned only on the frame the user actually clicks
        // Export, not every frame the dialog is open.
        let format = dialog.format();
        let assets = if do_export || save_as {
            dialog.assets.clone()
        } else {
            Vec::new()
        };
        if do_export {
            let profile = dialog.output.selected.clone();
            let choice = dialog.destination.clone();
            match export_destination::launch(self, ctx, &assets, format, profile, &choice) {
                Ok(()) => self.export_flow.dialog = None,
                Err(e) => {
                    if let Some(d) = self.export_flow.dialog.as_mut() {
                        d.destination.error = Some(e)
                    }
                }
            }
        } else if save_as {
            // Hand the jobs to the exporter; keep the overlay open if the user
            // backs out of the destination picker so their options survive.
            let ctx = ctx.clone();
            let profile = dialog.output.selected.clone();
            if self.start_export(&ctx, &assets, format, profile) {
                self.export_flow.dialog = None;
            }
        } else if !keep_open || cancel {
            export_destination::canceled(self);
            self.export_flow.dialog = None;
        }
    }

    pub(crate) fn open_diagnostics_overlay(&mut self) {
        self.open_diagnostics_with_input(diagnostics::collect(&self.settings_flow.settings));
    }

    pub(crate) fn open_diagnostics_with_input(&mut self, input: rpe_diagnostics::BundleInput) {
        match diagnostics::DiagnosticsDialog::new(input) {
            Ok(dialog) => self.support_flow.diagnostics_dialog = Some(dialog),
            Err(error) => self.status = format!("diagnostic preview failed: {error}"),
        }
    }

    fn diagnostics_destination(&mut self) -> Option<PathBuf> {
        #[cfg(test)]
        if self.support_flow.diagnostics_save_path.is_some() {
            return self.support_flow.diagnostics_save_path.take();
        }
        platform::pick_diagnostics_bundle(diagnostics::DEFAULT_BUNDLE_NAME)
    }

    pub(crate) fn diagnostics_overlay_ui(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.support_flow.diagnostics_dialog.take() else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let bounds = ctx.content_rect();
        let modal = crate::v2::utility_dialog(ctx,"diagnostic preview")
            .show(ctx, |ui| {
                ui.set_width((bounds.width() - 64.).clamp(230.,460.));
                ui.horizontal(|ui| {
                    ui.heading("Diagnostic bundle");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        cancel = crate::v2::icon(ui, "Close diagnostic preview", "close").clicked();
                    });
                });
                ui.add(egui::Label::new("Choose which diagnostic details to save in a ZIP file. Expand a section to review the redacted data.").wrap());
                ui.add_space(6.);
                egui::ScrollArea::vertical()
                    .id_salt("diagnostics_preview_sections")
                    .auto_shrink([false,true])
                    .max_height((bounds.height()-236.).clamp(80.,460.))
                    .show(ui, |ui| {
                        for section in &dialog.preview.sections {
                            let mut included = dialog.included.contains(&section.name);
                            diagnostic_section(ui,section,&mut included);
                            if included {dialog.included.insert(section.name);} else {dialog.included.remove(&section.name);}
                        }
                    });

                if let Some(error) = &dialog.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.weak(format!("{} selected", dialog.included.len()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui|{
                        save=ui.add_enabled(!dialog.included.is_empty(),egui::Button::new("Save locally…"))
                            .on_hover_text("Choose where to save the selected sections on this computer.").clicked();
                        cancel|=ui.button("Cancel").clicked();
                    });
                });
            });

        if cancel || modal.should_close() {
            return;
        }
        if save {
            if let Some(path) = self.diagnostics_destination() {
                let path = diagnostics::bundle_path(path);
                match dialog.build_selected().and_then(|bytes| {
                    rpe_diagnostics::write_bundle(&path, &bytes).map_err(|error| error.to_string())
                }) {
                    Ok(()) => {
                        self.status = format!("saved diagnostic bundle to {}", path.display());
                        return;
                    }
                    Err(error) => dialog.error = Some(format!("Could not save bundle: {error}")),
                }
            }
        }
        self.support_flow.diagnostics_dialog = Some(dialog);
    }

    pub(crate) fn open_settings_overlay(&mut self) {
        self.overlays.settings = Some(SettingsOverlay::from_state(
            &self.settings_flow.keymap,
            &self.settings_flow.settings,
        ));
    }
}

fn diagnostic_section(
    ui: &mut egui::Ui,
    section: &rpe_diagnostics::PreviewSection,
    included: &mut bool,
) {
    let name = section.archive_name;
    if let Some(contents) = &section.contents {
        crate::v2::section_action(
            ui,
            name,
            false,
            |ui| {
                let width = (ui.available_width() - 32.).max(44.);
                let row = if v2::enabled(ui.ctx()) {
                    34.
                } else {
                    ui.spacing().interact_size.y
                };
                ui.allocate_ui_with_layout(
                    egui::vec2(width, row),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        crate::v2::switch(ui, included, &format!("Include {name}"))
                            .on_hover_text(format!("Include {name} in the ZIP file"));
                        if let Some(bytes) = section.uncompressed_bytes {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{bytes} bytes")).weak().small(),
                                )
                                .truncate(),
                            );
                        }
                    },
                );
            },
            |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(contents.as_str()).monospace().small())
                        .wrap()
                        .selectable(true),
                );
            },
        );
    } else {
        let reason = section.omitted_reason.as_deref().unwrap_or("Unavailable");
        ui.add_enabled_ui(false, |ui| {
            ui.horizontal(|ui| {
                ui.label(name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(reason).truncate())
                        .on_disabled_hover_text(reason);
                });
            })
        });
    }
}
