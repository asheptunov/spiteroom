//! `impl RpeApp` methods for integrity, manage-tags overlays and update-check pumps.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Runs the deep integrity check (on-demand — not the quick check that
    /// already ran at open) and opens the results as a modal.
    pub(crate) fn open_integrity_overlay(&mut self) {
        let report = match self.session.catalog.check_deep() {
            Ok(report) => report,
            Err(e) => {
                self.status = format!("integrity check failed: {e}");
                return;
            }
        };
        self.overlays.integrity = Some(report);
    }

    pub(crate) fn integrity_overlay_ui(&mut self, ctx: &egui::Context) {
        let Some(report) = &self.overlays.integrity else {
            return;
        };

        let mut close = false;
        let modal = crate::v2::utility_dialog(ctx, "Catalog Integrity").show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(200., 520.));
            ui.horizontal(|ui| {
                ui.heading("Catalog Integrity");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = v2::icon(ui, "Close", "close").clicked()
                });
            });
            if report.is_clean() {
                ui.label("No integrity issues found.");
            } else {
                ui.label(format!("{} finding(s):", report.findings.len()));
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for f in &report.findings {
                        let color = match f.severity {
                            Severity::Error => egui::Color32::LIGHT_RED,
                            Severity::Warning => egui::Color32::YELLOW,
                        };
                        let text = match f.asset_id {
                            Some(id) => format!("asset {id}: {}", f.message),
                            None => f.message.clone(),
                        };
                        ui.colored_label(color, text);
                    }
                });
            }
        });

        if close || modal.should_close() {
            self.overlays.integrity = None;
        }
    }

    /// Opens "Manage tags…" (#300), seeded with the catalog's current tags.
    pub(crate) fn open_manage_tags_overlay(&mut self) {
        self.overlays.manage_tags = Some(ManageTagsOverlay::from_catalog(&self.session.catalog));
    }

    /// "Manage tags" window (#300): every catalog tag with its asset count,
    /// with inline rename and confirmed delete. Mirrors `delete_overlay_ui`'s
    /// confirm-before-destroy pattern since deleting a tag here is
    /// catalog-wide, not scoped to a selection.
    pub(crate) fn manage_tags_overlay_ui(&mut self, ctx: &egui::Context) {
        if self.overlays.manage_tags.is_none() {
            return;
        }

        let mut keep_open = true;
        let mut rename_commit: Option<(String, String)> = None;
        let mut rename_cancel = false;
        let mut delete_request: Option<String> = None;
        let window = egui::Window::new("Manage tags")
            .collapsible(false)
            .movable(false)
            .resizable(false)
            .default_size(egui::vec2(420.0, 360.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .title_bar(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Manage tags");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        keep_open = !v2::icon(ui, "Close", "close").clicked();
                    });
                });
                let overlay = self.overlays.manage_tags.as_mut().unwrap();
                if let Some(err) = &overlay.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, err);
                    ui.add_space(4.0);
                }
                if overlay.rows.is_empty() {
                    crate::v2::note(ui, "No tags yet.");
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (name, count) in overlay.rows.clone() {
                        ui.horizontal(|ui| {
                            let is_renaming = overlay
                                .renaming
                                .as_ref()
                                .is_some_and(|(old, _)| old == &name);
                            if is_renaming {
                                let (_, text) = overlay.renaming.as_mut().unwrap();
                                let resp = ui.add(crate::v2::field(ui, text));
                                if resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    rename_commit = Some((name.clone(), text.clone()));
                                }
                                if ui.small_button("Save").clicked() {
                                    rename_commit = Some((name.clone(), text.clone()));
                                }
                                if ui.small_button("Cancel").clicked() {
                                    rename_cancel = true;
                                }
                            } else {
                                ui.label(format!(
                                    "{name} ({count} photo{})",
                                    if count == 1 { "" } else { "s" }
                                ));
                                if ui.small_button("Rename").clicked() {
                                    overlay.renaming = Some((name.clone(), name.clone()));
                                }
                                if ui.small_button("Delete").clicked() {
                                    delete_request = Some(name.clone());
                                }
                            }
                        });
                    }
                });
            });

        crate::v2_focus::hold(&window);
        if v2::enabled(ctx) {
            if let (Some(w), Some(p)) = (window, ctx.pointer_hover_pos()) {
                let mut shapes = Vec::new();
                v2_glass::rim(&mut shapes, w.response.rect, p, 1.);
                ctx.layer_painter(w.response.layer_id).extend(shapes);
            }
        }
        if rename_cancel {
            if let Some(overlay) = &mut self.overlays.manage_tags {
                overlay.renaming = None;
                overlay.error = None;
            }
        }
        if let Some((old, new)) = rename_commit {
            match self.rename_tag_globally(&old, &new) {
                Ok(()) => {
                    if let Some(overlay) = &mut self.overlays.manage_tags {
                        overlay.rows = self.session.catalog.list_tags().unwrap_or_default();
                        overlay.renaming = None;
                        overlay.error = None;
                    }
                }
                Err(e) => {
                    if let Some(overlay) = &mut self.overlays.manage_tags {
                        overlay.error = Some(e);
                    }
                }
            }
        }
        if let Some(name) = delete_request {
            if let Some(overlay) = &mut self.overlays.manage_tags {
                overlay.confirm_delete = Some(name);
            }
        }

        let escape_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if escape_pressed
            && self
                .overlays
                .manage_tags
                .as_ref()
                .is_some_and(|o| o.renaming.is_some())
        {
            // Esc while a rename is in progress cancels just the rename, not
            // the whole window - otherwise it's a jarring, easily-triggered
            // way to lose the window entirely when the user only meant to
            // back out of the inline edit (the row's own Cancel button
            // implies that's the expected Esc scope).
            if let Some(overlay) = &mut self.overlays.manage_tags {
                overlay.renaming = None;
                overlay.error = None;
            }
            return;
        }

        // Esc or the window's close button dismisses (a pending delete
        // confirmation is its own nested modal, handled below).
        if !keep_open || escape_pressed {
            self.overlays.manage_tags = None;
            return;
        }

        self.manage_tags_delete_confirm_ui(ctx);
    }

    /// Nested confirmation for deleting a tag catalog-wide - separated from
    /// [`Self::manage_tags_overlay_ui`] so the destructive click always goes
    /// through an explicit second step, matching [`Self::delete_overlay_ui`].
    fn manage_tags_delete_confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(name) = self
            .overlays
            .manage_tags
            .as_ref()
            .and_then(|o| o.confirm_delete.clone())
        else {
            return;
        };

        let mut choice: Option<bool> = None;
        let keep_open = !crate::ui_import_overlay::dialog::surface(ctx, "Delete tag", |ui| {
            ui.label(format!(
                "Delete the tag \"{name}\" from every photo that has it?"
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(crate::v2::destructive(ui, "Delete")).clicked() {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
                }
            });
        });

        if !keep_open {
            choice = choice.or(Some(false));
        }

        if let Some(confirmed) = choice {
            if confirmed {
                if let Err(e) = self.delete_tag_globally(&name) {
                    if let Some(overlay) = &mut self.overlays.manage_tags {
                        overlay.error = Some(e);
                    }
                } else if let Some(overlay) = &mut self.overlays.manage_tags {
                    overlay.rows = self.session.catalog.list_tags().unwrap_or_default();
                    overlay.error = None;
                }
            }
            if let Some(overlay) = &mut self.overlays.manage_tags {
                overlay.confirm_delete = None;
            }
        }
    }

    /// Spawns a background check against the GitHub releases feed for
    /// `self.settings_flow.settings.channel` (File > Check for Updates, the Updates tab's
    /// "Check now" button, or the throttled startup auto-check). A no-op
    /// while one is already running. `silent` marks a startup auto-check
    /// (#181): `pump_update_check` keeps a `Failed` outcome out of the status
    /// bar and Updates tab for these, since only manual checks should ever
    /// surface an error to the user.
    pub(crate) fn start_update_check(&mut self, ctx: &egui::Context, silent: bool) {
        if self.update_flow.checker.is_busy() {
            // A manual click racing an in-flight silent auto-check must still
            // surface that check's outcome (including a failure) once it
            // lands — never silently drop the click's intent.
            if !silent {
                self.update_flow.check_silent = false;
            }
            return;
        }
        self.update_flow.check_silent = silent;
        if !silent {
            self.status = "Checking for updates…".into();
            // An explicit "check for updates" re-asks the question the
            // dismissal answered, so it clears the skip: otherwise the check
            // finds the update, reports it in the status bar, and the notice
            // stays suppressed — which reads as a broken notice rather than as
            // a dismissal the user made once and forgot.
            self.update_flow.state.skipped_version = None;
            let _ = self.update_flow.state.save();
        }
        let feed = self.update_flow.feed();
        self.update_flow
            .checker
            .start(ctx, feed, rpe_update::Channel::Stable);
    }

    /// Runs once per launch, on the first frame: starts the throttled,
    /// silent startup auto-check (#181) if `auto_check_updates` is on and the
    /// last successful check was more than 24h ago (or never happened).
    pub(crate) fn maybe_start_auto_check(&mut self, ctx: &egui::Context) {
        if self.update_flow.auto_check_started {
            return;
        }
        self.update_flow.auto_check_started = true;
        if settings::should_auto_check(
            self.settings_flow.settings.auto_check_updates,
            self.update_flow.state.last_check.as_deref(),
            chrono::Utc::now(),
        ) {
            self.start_update_check(ctx, true);
        }
    }

    /// Absorbs a finished update check (if any) into `last_update_check`,
    /// updates the status bar, and persists the result to `update_state.json`.
    /// A silent (auto-check) failure updates neither — only manual checks show
    /// errors, and a failed check shouldn't clobber the last successful
    /// timestamp used for throttling.
    pub(crate) fn pump_update_check(&mut self) {
        let Some(outcome) = self.update_flow.checker.poll() else {
            return;
        };
        let silent = self.update_flow.check_silent;
        if silent && matches!(outcome, UpdateCheckOutcome::Failed(_)) {
            return;
        }
        self.status = match &outcome {
            UpdateCheckOutcome::UpToDate => format!("{} is up to date", branding::APP_NAME),
            UpdateCheckOutcome::Available { version, .. } => {
                format!("Update available: v{version}")
            }
            UpdateCheckOutcome::Failed(e) => format!("Update check failed: {e}"),
        };
        // Only a successful check (up to date or a newer version found) counts
        // as a "last check" for the Updates tab; a failed check leaves the
        // previous successful timestamp in place rather than overwriting it
        // with a check that told us nothing.
        if !matches!(outcome, UpdateCheckOutcome::Failed(_)) {
            self.update_flow.state.last_check = Some(chrono::Utc::now().to_rfc3339());
            let _ = self.update_flow.state.save();
        }
        self.update_flow.last_notes = match &outcome {
            UpdateCheckOutcome::Available { version, release } => {
                rpe_update::Notes::parse(&release.body, &version.to_string())
                    .map(std::sync::Arc::new)
            }
            _ => None,
        };
        self.update_flow.last_check = Some(outcome);
    }

    /// Spawns the one-click install download for `release` (the Updates tab's
    /// "Install update" button). Downloads the platform installer asset into a
    /// temp dir and verifies it; [`pump_update_install`] then hands off and
    /// exits. A no-op while a download is already running.
    ///
    /// [`pump_update_install`]: RpeApp::pump_update_install
    pub(crate) fn start_update_install(
        &mut self,
        ctx: &egui::Context,
        release: rpe_update::Release,
    ) {
        if self.update_flow.installer.is_busy() {
            return;
        }
        // Same repo/owner and feed base-URL override the check uses, so the
        // manual two-MSI QA (a stub feed via RPE_UPDATE_FEED_BASE_URL) drives
        // the download from the same server it served the release from.
        let feed = self.update_flow.feed();
        let dest_dir = app_paths::data_dir().join("updates");
        if let Err(e) = std::fs::create_dir_all(&dest_dir) {
            self.status = format!("Update install failed: couldn't create download dir: {e}");
            return;
        }
        self.status = "Downloading update…".into();
        self.update_flow
            .installer
            .start(ctx, feed, release, dest_dir);
    }
}
