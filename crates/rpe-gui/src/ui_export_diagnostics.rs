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
        let mut cancel = false;
        egui::Window::new("Export")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 56.).clamp(180., 400.));
                ui.horizontal(|ui| {
                    ui.heading("Export");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if v2::icon(ui, "Close export", "close").clicked() {
                            keep_open = false;
                        }
                    });
                });
                egui::Grid::new("export_options")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(if dialog.assets.len() == 1 {
                            "Image"
                        } else {
                            "Images"
                        });
                        ui.label(subject);
                        ui.end_row();

                        ui.label("Format");
                        ui.label("JPEG");
                        ui.end_row();
                    });
                crate::v2_develop::adjustment_row(
                    ui,
                    "Quality",
                    egui::Slider::new(&mut dialog.quality, 1..=100),
                );
                // A combo can close while painting. This Escape belongs to it.
                let popup_open = egui::Popup::is_any_open(ctx);
                dialog.output.controls(
                    ui,
                    self.preview_state.screen.proof(),
                    platform::pick_rgb_profile,
                );
                if !popup_open
                    && !egui::Popup::is_any_open(ctx)
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                {
                    cancel = true;
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!busy && dialog.output.ready(), egui::Button::new("Export…"))
                        .on_hover_text("Choose a destination and render the full-resolution file")
                        .clicked()
                    {
                        do_export = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    if busy {
                        ui.spinner();
                        ui.label("exporting…");
                    }
                });
            });

        // The dialog borrow ends here; `start_export` needs all of `self`.
        // `assets` is cloned only on the frame the user actually clicks
        // Export, not every frame the dialog is open.
        let format = dialog.format();
        let assets = if do_export {
            dialog.assets.clone()
        } else {
            Vec::new()
        };
        if do_export {
            // Hand the jobs to the exporter; keep the overlay open if the user
            // backs out of the destination picker so their options survive.
            let ctx = ctx.clone();
            let profile = dialog.output.selected.clone();
            if self.start_export(&ctx, &assets, format, profile) {
                self.export_flow.dialog = None;
            }
        } else if !keep_open || cancel {
            self.export_flow.dialog = None;
        }
    }

    /// The develop settings to export `id` with: the live in-editor edits for
    /// the active photo (so a single export renders exactly what's on screen),
    /// otherwise the asset's saved settings (batch exports apply each photo's
    /// own recipe).
    pub(crate) fn export_settings_for(&self, id: AssetId) -> Option<DevelopSettings> {
        if self.session.active_id() == Some(id) {
            Some(self.develop.working().clone())
        } else {
            self.asset(id).map(|a| a.develop.clone())
        }
    }

    /// Prompt for a destination and kick off a full-res export of `ids` in
    /// `format`. A single image prompts for a save-as path; several prompt for a
    /// destination folder and land as `<stem>.jpg` (uniquified so nothing is
    /// overwritten). Returns whether a job was actually started (false if the
    /// user cancelled the picker or nothing resolved).
    fn start_export(
        &mut self,
        ctx: &egui::Context,
        ids: &[AssetId],
        format: ExportFormat,
        profile: Option<ui_export_profile::Output>,
    ) -> bool {
        let jobs = match ids {
            [] => return false,
            [only] => {
                let Some((src, settings, default_name)) = self.asset(*only).and_then(|a| {
                    Some((
                        a.path.clone(),
                        self.export_settings_for(*only)?,
                        export_filename(&a.filename, format),
                    ))
                }) else {
                    return false;
                };
                let Some(dest) = platform::pick_save_file(&default_name) else {
                    return false; // cancelled
                };
                vec![ExportJob {
                    catalog: self.session.catalog.path().map(Path::to_owned),
                    src,
                    settings,
                    dest,
                }]
            }
            many => {
                let Some(dir) = platform::pick_folder() else {
                    return false; // cancelled
                };
                let mut used = std::collections::HashSet::new();
                many.iter()
                    .filter_map(|&id| {
                        let a = self.asset(id)?;
                        let settings = self.export_settings_for(id)?;
                        let dest = unique_export_path(
                            &dir,
                            &export_filename(&a.filename, format),
                            &mut used,
                        );
                        Some(ExportJob {
                            catalog: self.session.catalog.path().map(Path::to_owned),
                            src: a.path.clone(),
                            settings,
                            dest,
                        })
                    })
                    .collect()
            }
        };
        if jobs.is_empty() {
            return false;
        }
        self.status = format!("exporting {} image(s)…", jobs.len());
        let gate = develop_preview::denoise_gate(self.preview_state.preview());
        self.export_flow
            .exporter
            .start(ctx, jobs, format, profile, gate);
        true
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
        let modal = egui::Modal::new(egui::Id::new("diagnostic preview"))
            .show(ctx, |ui| {
                ui.set_width((bounds.width() - 60.).clamp(280., 510.));
                ui.horizontal(|ui| {
                    ui.heading("Diagnostic Bundle Preview");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        cancel = crate::v2::icon(ui, "Close diagnostic preview", "close").clicked();
                    });
                });
                ui.label(
                    "Review the privacy-redacted information below. Nothing is uploaded; Save locally writes only the checked sections.",
                );
                ui.label(format!(
                    "Bundle schema v{} · {} selected",
                    dialog.preview.schema_version,
                    dialog.included.len()
                ));
                ui.separator();

                egui::ScrollArea::vertical()
                    .id_salt("diagnostics_preview_sections")
                    .max_height((bounds.height()-270.).clamp(80.,420.))
                    .show(ui, |ui| {
                        for section in &dialog.preview.sections {
                            let available = section.contents.is_some();
                            let mut included = dialog.included.contains(&section.name);
                            ui.horizontal(|ui| {
                                let width=(ui.available_width()-136.).max(160.);
                                if ui.add_enabled_ui(available,|ui|{
                                    if crate::v2::enabled(ui.ctx()){ui.set_width(width);}
                                    crate::v2::toggle(ui,&mut included,section.archive_name)
                                }).inner.changed()
                                {
                                    if included {
                                        dialog.included.insert(section.name);
                                    } else {
                                        dialog.included.remove(&section.name);
                                    }
                                }
                                match section.uncompressed_bytes {
                                    Some(bytes) => {
                                        ui.weak(format!("{} bytes", bytes));
                                    }
                                    None => {
                                        ui.weak(
                                            section
                                                .omitted_reason
                                                .as_deref()
                                                .unwrap_or("not available"),
                                        );
                                    }
                                }
                            });
                            if let Some(contents) = &section.contents {
                                egui::CollapsingHeader::new(format!(
                                    "Preview {}",
                                    section.archive_name
                                ))
                                .id_salt(("diagnostics_section", section.name))
                                .show(ui, |ui| {
                                    let mut visible = contents.clone();
                                    ui.add(
                                        egui::TextEdit::multiline(&mut visible)
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows(7)
                                            .interactive(false),
                                    );
                                });
                            }
                            ui.separator();
                        }
                    });

                if let Some(error) = &dialog.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.horizontal(|ui| {
                    if ui.button("Save locally…").clicked() {
                        save = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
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
