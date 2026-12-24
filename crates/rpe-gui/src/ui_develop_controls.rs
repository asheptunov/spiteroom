//! `impl RpeApp` methods for the develop controls shell: header, comparison and crop workspace.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
#[path = "ui_crop_icons.rs"]
mod icons;

impl RpeApp {
    pub(crate) fn develop_controls(&mut self, ui: &mut egui::Ui, id: AssetId) {
        self.develop_header_controls(ui, id);

        ui.separator();
        ui.label(egui::RichText::new("Develop tools").strong());
        ui.horizontal(|ui| {
            for (mode, label) in [
                (DevelopToolMode::Edit, "Edit"),
                (DevelopToolMode::Crop, "Crop"),
                (DevelopToolMode::Mask, "Mask"),
                (DevelopToolMode::Versions, "Versions"),
            ] {
                if ui
                    .selectable_label(self.tool_mode() == mode, label)
                    .clicked()
                {
                    self.set_develop_tool_mode(mode);
                }
            }
        });
        ui.small("Edits live-render immediately and save when each action settles.");

        if self.tool_mode() == DevelopToolMode::Versions {
            self.versions_controls(ui);
            return;
        }

        self.develop_compare_controls(ui);
        self.develop_crop_controls(ui);

        if self.tool_mode() != DevelopToolMode::Edit {
            if self.tool_mode() == DevelopToolMode::Mask {
                self.masking_controls(ui);
            }
            return;
        }

        self.develop_histogram(ui, id);

        // Holding Shift slows every slider for fine adjustment; double-clicking
        // a slider resets it to its default.
        let fine = ui.input(|i| {
            self.settings_flow
                .keymap
                .gesture_active(MouseGesture::FineAdjust, i.modifiers)
        });

        // Make slider rails fill the (resizable) pane, leaving room for the value
        // box and label that egui lays out to their right.
        ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_LABEL_RESERVE).max(80.0);

        self.develop_profile_controls(ui);
        crate::ui_screen::controls(&mut self.preview_state, ui, platform::pick_rgb_profile);
        self.develop_wb_controls(ui, id, fine);

        let mut edited = self.develop_tone_controls(ui, fine);
        edited |= self.develop_detail_controls(ui, fine);
        if edited {
            self.stage_working(DevelopAction::Auto);
        }

        ui.separator();
        if ui.button("Reset develop").clicked() {
            let mut next = self.develop.working().clone();
            next.reset();
            self.develop.replace_working(next, &mut self.canvas);
            self.stage_working(DevelopAction::Reset);
            self.commit_edit();
        }
    }

    /// Header/cull block: metadata heading, rating, flag, colour label, tags.
    pub(crate) fn develop_header_controls(&mut self, ui: &mut egui::Ui, id: AssetId) {
        // --- header / cull ---
        if let Some(a) = self.asset(id) {
            ui.heading(truncate(&a.display_name(), 28));
            ui.label(format!("{} {}", a.metadata.make, a.metadata.model));
            if let Some(iso) = a.metadata.iso {
                ui.label(format!(
                    "{} · f/{} · ISO {} · {}mm",
                    a.metadata.shutter_display().unwrap_or_default(),
                    a.metadata
                        .aperture
                        .map(|x| format!("{x:.1}"))
                        .unwrap_or_default(),
                    iso,
                    a.metadata
                        .focal_length
                        .map(|x| format!("{x:.0}"))
                        .unwrap_or_default(),
                ));
            }
        }
        ui.separator();

        // Rating
        let cur_rating = self.asset(id).map(|a| a.cull.rating).unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label("Rating");
            for s in 1..=5u8 {
                let filled = s <= cur_rating;
                if ui.selectable_label(filled, "★").clicked() {
                    self.toggle_rating(id, s);
                }
            }
        });

        // Flag
        let cur_flag = self
            .asset(id)
            .map(|a| a.cull.flag)
            .unwrap_or(Flag::Unflagged);
        ui.horizontal(|ui| {
            ui.label("Flag");
            if ui
                .selectable_label(cur_flag == Flag::Pick, "Pick")
                .clicked()
            {
                crate::v2_library::mark_photos(self, &[id], Action::Flag(Flag::Pick));
            }
            if ui
                .selectable_label(cur_flag == Flag::Reject, "Reject")
                .clicked()
            {
                crate::v2_library::mark_photos(self, &[id], Action::Flag(Flag::Reject));
            }
            if ui
                .selectable_label(cur_flag == Flag::Unflagged, "None")
                .clicked()
            {
                crate::v2_library::mark_photos(self, &[id], Action::Flag(Flag::Unflagged));
            }
        });

        // Color label
        let cur_label = self
            .asset(id)
            .map(|a| a.cull.label)
            .unwrap_or(ColorLabel::None);
        ui.horizontal(|ui| {
            ui.label("Color");
            crate::v2::dropdown("label_combo")
                .selected_text(cur_label.as_str())
                .show_ui(ui, |ui| {
                    for l in [
                        ColorLabel::None,
                        ColorLabel::Red,
                        ColorLabel::Yellow,
                        ColorLabel::Green,
                        ColorLabel::Blue,
                        ColorLabel::Purple,
                    ] {
                        if ui.selectable_label(cur_label == l, l.as_str()).clicked() {
                            crate::v2_library::mark_photos(self, &[id], Action::Label(l));
                        }
                    }
                });
        });

        ui.separator();
        self.tag_editor(ui, id);
    }

    /// Before/after comparison controls (Single/Wipe/Split shells).
    pub(crate) fn develop_compare_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        let comparison_enabled = self.tool_mode() == DevelopToolMode::Edit;
        ui.add_enabled_ui(comparison_enabled, |ui| {
            ui.label(egui::RichText::new("Compare").strong());
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(
                        self.preview_state.before_after().shell == ComparisonShell::Single,
                        "Single",
                    )
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Single);
                }
                if ui
                    .selectable_label(
                        self.preview_state.before_after().shell == ComparisonShell::Wipe,
                        "Wipe",
                    )
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Wipe);
                }
                if ui
                    .selectable_label(
                        self.preview_state.before_after().shell == ComparisonShell::Split,
                        "Split",
                    )
                    .clicked()
                {
                    self.set_comparison_shell(ComparisonShell::Split);
                }
            });
            if self.preview_state.before_after().shell == ComparisonShell::Single {
                let label = if self.preview_state.before_after().toggled_before {
                    "Show after"
                } else {
                    "Show before"
                };
                if ui
                    .button(label)
                    .on_hover_text("Compare the photo before and after editing")
                    .clicked()
                {
                    self.toggle_before();
                }
            } else if self.preview_state.before_after().toggled_before {
                self.preview_state.before_after_mut().toggled_before = false;
            }
            if self.preview_state.before_after().shell == ComparisonShell::Wipe {
                ui.add(
                    egui::Slider::new(&mut self.preview_state.before_after_mut().wipe, 0.0..=1.0)
                        .show_value(false),
                );
            }
        });
    }

    /// Crop workspace: enter/apply/cancel/reset, orientation, aspect ratio.
    pub(crate) fn develop_crop_controls(&mut self, ui: &mut egui::Ui) {
        // --- Crop workspace ---
        if self.tool_mode() == DevelopToolMode::Crop {
            if !crate::v2::enabled(ui.ctx()) {
                ui.horizontal(|ui| {
                    ui.label("Crop");
                    if self.crop_edit().is_some() {
                        if ui
                            .button("Apply")
                            .on_hover_text("Apply the crop and exit crop mode")
                            .clicked()
                        {
                            self.set_develop_tool_mode(DevelopToolMode::Edit);
                        }
                        if ui
                            .add(
                                egui::Button::new("Cancel")
                                    .stroke(egui::Stroke::new(1.0, egui::Color32::LIGHT_RED)),
                            )
                            .on_hover_text("Restore the previous crop and exit")
                            .clicked()
                        {
                            self.cancel_crop();
                        }
                        if ui
                            .button("Reset")
                            .on_hover_text("Reset the crop to the full frame")
                            .clicked()
                        {
                            self.reset_crop_edit();
                        }
                    } else if ui.button("Crop").on_hover_text("Enter crop mode").clicked() {
                        self.set_develop_tool_mode(DevelopToolMode::Crop);
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("Orient");
                if ui
                    .button("⟲")
                    .on_hover_text("Rotate 90° counter-clockwise")
                    .clicked()
                {
                    self.apply_orientation_delta(Orientation::Rotate270);
                }
                if ui
                    .button("⟳")
                    .on_hover_text("Rotate 90° clockwise")
                    .clicked()
                {
                    self.apply_orientation_delta(Orientation::Rotate90);
                }
                if icons::control(ui, "Mirror horizontally", None).clicked() {
                    self.apply_orientation_delta(Orientation::MirrorHorizontal);
                }
                if icons::control(ui, "Mirror vertically", None).clicked() {
                    self.apply_orientation_delta(Orientation::MirrorVertical);
                }
            });

            // Aspect-ratio row (crop mode only): padlock + preset picker + flip. The
            // widgets only record an action so the nested combo box doesn't borrow
            // `self`; it's applied once the row closes.
            if let Some((ratio, locked)) = self.crop_edit().map(|e| (e.ratio, e.locked)) {
                let mut action = None;
                ui.horizontal(|ui| {
                    ui.label("Aspect");
                    if icons::control(
                        ui,
                        if locked {
                            "Unlock aspect ratio"
                        } else {
                            "Lock aspect ratio"
                        },
                        Some(locked),
                    )
                    .clicked()
                    {
                        action = Some(RatioAction::ToggleLock);
                    }
                    let selected = if locked {
                        ratio.label()
                    } else {
                        "Free".to_string()
                    };
                    crate::v2::dropdown("crop_ratio")
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(!locked, "Free").clicked() {
                                action = Some(RatioAction::Unlock);
                            }
                            for r in crop::AspectRatio::PRESETS {
                                if ui
                                    .selectable_label(locked && r == ratio, r.label())
                                    .clicked()
                                {
                                    action = Some(RatioAction::Set(r));
                                }
                            }
                        });
                    if ui
                        .add_enabled(ratio.is_flippable(), egui::Button::new("Flip"))
                        .on_hover_text("Switch between portrait and landscape")
                        .clicked()
                    {
                        action = Some(RatioAction::Flip);
                    }
                });
                match action {
                    Some(RatioAction::Unlock) => self.unlock_crop(),
                    Some(RatioAction::ToggleLock) => self.toggle_crop_lock(),
                    Some(RatioAction::Set(r)) => self.set_crop_ratio(r),
                    Some(RatioAction::Flip) => self.flip_crop_ratio(),
                    None => {}
                }
            }
        }
    }
}
