//! `impl RpeApp` methods for update-install pump, settings apply/persist and the tag editor.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;

impl RpeApp {
    /// Absorbs a finished install download: on success, flushes state and hands
    /// off to the OS installer, then requests the app to exit; on failure,
    /// reports the error and leaves the current install untouched.
    pub(crate) fn pump_update_install(&mut self, ctx: &egui::Context) {
        let Some(outcome) = self.update_flow.installer.poll() else {
            return;
        };
        let path = match outcome {
            InstallOutcome::Verified(path) => path,
            InstallOutcome::Failed(e) => {
                self.status = format!("Update install failed: {e}");
                return;
            }
        };

        // Build the installer command before we start tearing down: if the
        // platform can't be handed off to, report it and keep the app open
        // rather than exiting with nothing launched.
        let command = match rpe_update::InstallCommand::for_current_platform(&path) {
            Ok(command) => command,
            Err(e) => {
                self.status = format!("Update install failed: {e}");
                return;
            }
        };

        // Clean exit before hand-off: flush settings/update-state to disk and
        // let the catalog's SQLite connection close (dropped on app exit,
        // checkpointing the WAL) so the installer never races an open handle
        // to the app's own files. Edits already commit to the catalog
        // synchronously as they're made, so there's nothing else to flush.
        let _ = self.persist_settings();
        let _ = self.update_flow.state.save();

        if let Err(e) = command.spawn_detached() {
            // The installer never started, so the current install is intact —
            // surface the error and stay open instead of exiting into nothing.
            self.status = format!("Update install failed: {e}");
            return;
        }

        self.status = format!(
            "Update installer launched — closing {}…",
            branding::APP_NAME
        );
        logging::log_line(format!(
            "handed off to installer {}; exiting for update",
            path.display()
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Persists `version` as the dismissed/skipped version so the passive
    /// toast stops nagging about it (#181) — a later check that finds a newer
    /// version still notifies, per `settings::is_dismissed`.
    pub(crate) fn dismiss_update(&mut self, version: &rpe_update::Version) {
        self.update_flow.state.skipped_version = Some(version.to_string());
        let _ = self.update_flow.state.save();
    }

    /// Applies and saves every dirty part of the Settings overlay (keybinding
    /// edits, general settings). Mirrors keybindings' own save-error surfacing:
    /// a failure sets `overlay.error`, shown in red under the active tab.
    /// Save the open Settings overlay's edits. Reads the overlay out of
    /// `self.overlays` rather than taking it by reference so it can re-borrow
    /// around the `&mut self` saves it interleaves; the overlay stays in its
    /// field throughout, so a failing save cannot lose it.
    pub(crate) fn apply_settings_overlay(&mut self) -> bool {
        macro_rules! overlay {
            () => {
                match &mut self.overlays.settings {
                    Some(o) => o,
                    None => return false,
                }
            };
        }
        let keymap = {
            let overlay = overlay!();
            overlay.error = None;
            overlay.message = None;
            match overlay.to_keymap() {
                Ok(keymap) => keymap,
                Err(e) => {
                    overlay.error = Some(e);
                    return false;
                }
            }
        };

        let mut messages = Vec::new();

        let save_keymap = self.settings_flow.save_keymap(&keymap);

        match save_keymap {
            Ok(path) => {
                self.settings_flow.keymap = keymap;
                messages.push(format!("Saved keybindings to {}", path.display()));
            }
            Err(e) => {
                overlay!().error = Some(e);
                return false;
            }
        }

        let (auto_check_updates, clip_overlay_flash, scroll_reverse) = {
            let overlay = overlay!();
            (
                overlay.auto_check_updates,
                overlay.clip_overlay_flash,
                overlay.scroll_reverse,
            )
        };
        if auto_check_updates != self.settings_flow.settings.auto_check_updates
            || clip_overlay_flash != self.settings_flow.settings.clip_overlay_flash
            || scroll_reverse != self.settings_flow.settings.scroll_reverse
        {
            let mut settings = self.settings_flow.settings.clone();
            settings.auto_check_updates = auto_check_updates;
            settings.clip_overlay_flash = clip_overlay_flash;
            settings.scroll_reverse = scroll_reverse;
            let previous = std::mem::replace(&mut self.settings_flow.settings, settings);
            match self.persist_settings() {
                Ok(path) => {
                    messages.push(format!("Saved settings to {}", path.display()));
                }
                Err(e) => {
                    self.settings_flow.settings = previous;
                    overlay!().error = Some(e);
                    return false;
                }
            }
        }

        let message = messages.join("; ");
        self.status = message.clone();
        overlay!().message = Some(message);
        true
    }
    /// Writes the app's settings to its construction-time destination.
    pub(crate) fn persist_settings(&self) -> Result<PathBuf, String> {
        self.settings_flow.persist()
    }

    /// Renders `id`'s tags as removable chips plus an add field with
    /// autocomplete, shared by the Develop sidebar and the Library metadata
    /// panel (#299) so the two placements can't drift out of sync. Adds/
    /// removes apply to the whole multi-selection via
    /// [`Self::add_tag_to_targets`]/[`Self::remove_tag_from_targets`], which
    /// both target [`Self::cull_targets`] rather than `id` directly -
    /// `id` **must** be `cursor::photo`, or the displayed chips and the
    /// photos actually mutated by Add/Remove would silently disagree.
    pub(crate) fn tag_editor(&mut self, ui: &mut egui::Ui, id: AssetId) {
        debug_assert_eq!(
            Some(id),
            v2_library::cursor::photo(self),
            "tag_editor's chips must reflect the same photo cull_targets() mutates"
        );
        let gallery = v2::enabled(ui.ctx());
        if !gallery {
            ui.label(egui::RichText::new("Tags").strong());
        }

        let tags = self
            .asset(id)
            .map(|a| a.cull.tags.clone())
            .unwrap_or_default();
        let mut to_remove = None;
        if gallery && tags.is_empty() {
            crate::v2::note(ui, "No tags on this photo.");
        }
        ui.horizontal_wrapped(|ui| {
            for tag in &tags {
                if gallery {
                    egui::Frame::NONE
                        .fill(ui.visuals().widgets.inactive.weak_bg_fill)
                        .corner_radius(20)
                        .inner_margin(egui::Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(tag);
                                if v2::icon(ui, &format!("Remove {tag}"), "close").clicked() {
                                    to_remove = Some(tag.clone());
                                }
                            });
                        });
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.label(tag);
                    // Plain ASCII, not "✕" - the default egui font has no
                    // glyph for it and renders a blank box (matches the
                    // proven-working "x" idiom in settings_binding_cell).
                    if ui.small_button("x").on_hover_text("Remove tag").clicked() {
                        to_remove = Some(tag.clone());
                    }
                });
            }
        });
        if let Some(tag) = to_remove {
            self.remove_tag_from_targets(&tag);
        }

        // Autocomplete candidates: existing tags matching the typed text
        // (case-insensitive substring), excluding ones `id` already has.
        // Computed up front so both the text field (arrow-key highlight,
        // Enter) and the suggestion row below share one list and one
        // highlighted index.
        // Unsubmitted text belongs to whichever photo it was typed for -
        // switching photos (Develop nav, a different Library selection) must
        // not carry it over and silently tag the wrong photo, which
        // `buffer_for` enforces by resetting on an owner mismatch.
        let needle = self.tag_input.buffer_for(id).clone();
        let known = self.distinct_tags();
        let suggestions = tag_input::suggestions(&needle, &known, &tags);
        self.tag_input.clamp_suggestion_index(suggestions.len());

        ui.horizontal(|ui| {
            // A fixed literal is safe only because Library and Develop are
            // rendered by mutually-exclusive top-level branches, so this
            // function's two call sites never both run in the same frame -
            // if that ever changes, this needs to become per-module/per-asset
            // scoped or the two TextEdits will collide on one Id.
            let field_id = egui::Id::new("tag_add_field");
            let resp = ui.add(
                crate::v2::field(ui, self.tag_input.buffer_for(id))
                    .id(field_id)
                    .hint_text("Add tag…")
                    .desired_width(160.0),
            );
            if self.tag_input.take_focus_request() {
                resp.request_focus();
            }
            if resp.changed() {
                self.tag_input.clear_suggestion_index();
            }
            // `TextEdit` claims Up/Down itself (single-line cursor move, a
            // no-op here) before egui's own focus-navigation ever sees them,
            // so reaching the suggestion list needs its own highlight index
            // rather than relying on real keyboard focus moving there. This
            // is in addition to Tab/Shift+Tab, which DO reach the suggestion
            // buttons via egui's normal focus order.
            if resp.has_focus() && !suggestions.is_empty() {
                if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    self.tag_input.highlight_next(suggestions.len());
                } else if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    self.tag_input.highlight_prev(suggestions.len());
                }
            }
            let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let add_clicked = if crate::v2::enabled(ui.ctx()) {
                crate::v2::icon(ui, "Add tag", "plus").clicked()
            } else {
                ui.button("Add").clicked()
            };
            if submitted {
                if let Some(i) = self.tag_input.suggestion_index() {
                    let s = suggestions[i].clone();
                    self.tag_input.clear();
                    self.add_tag_to_targets(&s);
                } else {
                    let raw = self.tag_input.take();
                    self.add_tag_to_targets(&raw);
                }
            } else if add_clicked {
                let raw = self.tag_input.take();
                self.add_tag_to_targets(&raw);
            }
        });

        // Suggestion row: each is also a plain click target, and the
        // arrow-highlighted one (if any) is drawn selected.
        if !suggestions.is_empty() {
            let mut picked = None;
            ui.horizontal_wrapped(|ui| {
                for (i, s) in suggestions.iter().enumerate() {
                    let highlighted = self.tag_input.suggestion_index() == Some(i);
                    if ui.selectable_label(highlighted, s).clicked() {
                        picked = Some(s.clone());
                    }
                }
            });
            if let Some(s) = picked {
                self.tag_input.clear();
                self.add_tag_to_targets(&s);
            }
        }
    }
}
