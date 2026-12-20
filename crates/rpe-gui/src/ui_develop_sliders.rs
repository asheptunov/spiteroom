//! `impl RpeApp` methods for the develop histogram, profile, white-balance, tone and detail sliders.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
#[path = "ui_denoise_controls.rs"]
mod denoise;

impl RpeApp {
    /// Live-render histogram with per-channel clip summary and sticky toggles.
    pub(crate) fn develop_histogram(&mut self, ui: &mut egui::Ui, id: AssetId) {
        ui.horizontal(|ui| {
            ui.label("Histogram");
            ui.selectable_value(
                self.preview_state.hist_view_mut(),
                HistogramView::Luma,
                "Luma",
            );
            ui.selectable_value(
                self.preview_state.hist_view_mut(),
                HistogramView::Rgb,
                "RGB",
            );
        });
        // Keyed on the active Develop version too, so the histogram never
        // shows a stale read from the previously-active version (#276).
        let version = self.develop.working_version.unwrap_or(-1);
        let hist = self
            .asset(id)
            .and_then(|a| self.preview_state.preview().histogram(id, version, &a.path));
        if let Some(hist) = hist {
            let summary = crate::widgets_thumbs::clip_summary(hist);
            if let Some(end) = draw_histogram(ui, hist, self.preview_state.hist_view(), summary) {
                match end {
                    ClipEnd::High => self.preview_state.clip_mut().toggle_sticky_high(),
                    ClipEnd::Low => self.preview_state.clip_mut().toggle_sticky_low(),
                }
            }
        } else {
            // No render yet — keep the layout stable with an empty frame.
            let (rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 96.0), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 4.0, egui::Color32::from_gray(20));
        }
    }

    /// Built-in profiles and the local V2 camera profile picker.
    pub(crate) fn develop_profile_controls(&mut self, ui: &mut egui::Ui) {
        crate::ui_process::controls(self, ui);
        crate::ui_dcp::controls(self, ui, platform::pick_camera_profile);
        crate::ui_screen::controls(&mut self.preview_state, ui, platform::pick_rgb_profile);
    }

    /// White balance: As-shot / Custom with Temp and Tint sliders.
    pub(crate) fn develop_wb_controls(&mut self, ui: &mut egui::Ui, id: AssetId, fine: bool) {
        // The camera's as-shot WB as a Lightroom-scale (temperature, tint)
        // label, so the panel can show the numbers in As-shot mode and seed
        // Custom from them (#38). Uses `Calibration::default()` to match the
        // preview renderer (`CpuRenderer::default()`); feeding this label into a
        // Custom WB reproduces the As-shot render exactly (see
        // `render::effective_wb` and its `as_shot_equals_custom_at_calibrated_label`
        // test).
        let (label_temp, label_tint) = self
            .asset(id)
            .map(|a| {
                let c = a.metadata.wb_coeffs;
                let (t0, tint0) = rpe_core::color::estimate_temp_tint(
                    &a.metadata.color_matrix,
                    [c[0], c[1], c[2]],
                );
                rpe_core::calibration::Calibration::default().as_shot_wb_label(t0, tint0)
            })
            .unwrap_or((5500.0, 0.0));

        let mut changed = false;
        let (mut is_custom, mut temp, mut tint) = match self.develop.working().white_balance {
            WhiteBalance::AsShot => (false, label_temp, label_tint),
            WhiteBalance::Custom { temperature, tint } => (true, temperature, tint),
        };
        if crate::v2::enabled(ui.ctx()) {
            ui.horizontal(|ui| {
                ui.label("White balance");
                // Reserve a trailing group for the picker and two segments.
                let gap = ui.available_width() - 32. - ui.spacing().item_spacing.x - 180.;
                if gap > 0. {
                    ui.add_space(gap);
                }
                crate::v2_develop::picker::button(ui, id);
                if let Some(next) = crate::v2::segment(
                    ui,
                    ui.id().with("wb"),
                    is_custom,
                    &[(false, "As shot"), (true, "Custom")],
                ) {
                    changed = next != is_custom;
                    is_custom = next;
                }
            });
        } else {
            ui.horizontal(|ui| {
                ui.label("White balance");
                if ui.selectable_label(!is_custom, "As shot").clicked() && is_custom {
                    is_custom = false;
                    changed = true;
                }
                if ui.selectable_label(is_custom, "Custom").clicked() && !is_custom {
                    is_custom = true;
                    changed = true;
                }
            });
        }
        // Temp/tint show in both modes (Lightroom always shows the numbers); in
        // As-shot they display the camera's reading. Editing either converts to
        // Custom, seeded from the as-shot label already loaded into temp/tint.
        // The slider helper maps the wide Kelvin range logarithmically so
        // mid-drag sensitivity stays usable near daylight; double-click resets
        // to the as-shot value.
        let temp_changed = slider(
            ui,
            "Temp (K)",
            &mut temp,
            2000.0..=50000.0,
            label_temp,
            fine,
        );
        let tint_changed = slider(ui, "Tint", &mut tint, -150.0..=150.0, label_tint, fine);
        if (temp_changed || tint_changed) && !is_custom {
            is_custom = true; // editing WB while As-shot converts to Custom, like Lightroom
        }
        changed |= temp_changed || tint_changed;
        if changed {
            self.develop.working_mut().white_balance = if is_custom {
                WhiteBalance::Custom {
                    temperature: temp,
                    tint,
                }
            } else {
                WhiteBalance::AsShot
            };
            self.stage_working(DevelopAction::Auto);
        }
    }

    /// Tone/colour sliders (exposure, contrast, HSL-ish, colour grading).
    /// Returns whether any control changed, for the caller to stage once.
    pub(crate) fn develop_tone_controls(&mut self, ui: &mut egui::Ui, fine: bool) -> bool {
        self.light_controls(ui, fine) | self.color_controls(ui, fine)
    }
    pub(crate) fn light_controls(&mut self, ui: &mut egui::Ui, fine: bool) -> bool {
        let d = DevelopSettings::default();
        let w = self.develop.working_mut();
        let mut edited = false;
        let (exposure_changed, exposure_resp) = slider_with_response(
            ui,
            "Exposure",
            &mut w.exposure,
            -5.0..=5.0,
            d.exposure,
            fine,
        );
        edited |= exposure_changed;
        if w.process_version == rpe_core::ProcessVersion::V2 {
            let response = crate::v2::toggle(ui, &mut w.adaptive_tone, "Adaptive tone");
            edited |= response.changed();
            let help = "Use the whole photo’s brightness to adjust Highlights and Shadows before bright colors clip.";
            if response.has_focus() {
                ui.weak(help);
            }
            response.on_hover_text(help);
        }
        edited |= slider(
            ui,
            "Contrast",
            &mut w.contrast,
            -100.0..=100.0,
            d.contrast,
            fine,
        );
        edited |= slider(
            ui,
            "Highlights",
            &mut w.highlights,
            -100.0..=100.0,
            d.highlights,
            fine,
        );
        edited |= slider(
            ui,
            "Shadows",
            &mut w.shadows,
            -100.0..=100.0,
            d.shadows,
            fine,
        );
        let (whites_changed, whites_resp) =
            slider_with_response(ui, "Whites", &mut w.whites, -100.0..=100.0, d.whites, fine);
        edited |= whites_changed;
        let (blacks_changed, blacks_resp) =
            slider_with_response(ui, "Blacks", &mut w.blacks, -100.0..=100.0, d.blacks, fine);
        edited |= blacks_changed;

        // Alt-drag Whites/Blacks/Exposure previews the clipping overlay
        // (Lightroom-style): Whites -> highlight only, Blacks -> shadow only,
        // Exposure -> both (it can push either end). Transient, recomputed
        // every frame this panel runs - stored in `ClipOverlayState`'s alt inputs
        // (not resolved into final visibility here) because this panel is
        // skipped entirely in Develop fullscreen mode (no sidebar), while the
        // hold hotkey and sticky toggle must still work there; the final
        // `ClipOverlayState::resolve` call happens unconditionally in
        // `develop_view` instead, reading these as inputs.
        let clip_gesture = ui.input(|i| {
            self.settings_flow
                .keymap
                .gesture_active(MouseGesture::ClippingPreview, i.modifiers)
        });
        let exposure_dragging = clip_gesture && exposure_resp.is_pointer_button_down_on();
        self.preview_state.clip_mut().set_alt(
            (clip_gesture && whites_resp.is_pointer_button_down_on()) || exposure_dragging,
            (clip_gesture && blacks_resp.is_pointer_button_down_on()) || exposure_dragging,
        );
        ui.separator();
        edited
    }
    pub(crate) fn color_controls(&mut self, ui: &mut egui::Ui, fine: bool) -> bool {
        let w = self.develop.working_mut();
        let d = DevelopSettings::default();
        let mut edited = false;
        // Vibrance/Saturation span −100..+100 — −100 fully desaturates (the
        // standard Lightroom/Capture One convention), not a 0 floor.
        edited |= slider(
            ui,
            "Vibrance",
            &mut w.vibrance,
            -100.0..=100.0,
            d.vibrance,
            fine,
        );
        edited |= slider(
            ui,
            "Saturation",
            &mut w.saturation,
            -100.0..=100.0,
            d.saturation,
            fine,
        );
        if w.process_version == rpe_core::ProcessVersion::V2 {
            let response = crate::v2::toggle(ui, &mut w.spatial_dehaze, "Adaptive Dehaze");
            edited |= response.changed();
            let help = "Adjust Dehaze to the amount of haze in each area of the photo, including inside masks.";
            if response.has_focus() {
                ui.weak(help);
            }
            response.on_hover_text(help);
        }
        edited |= slider(ui, "Dehaze", &mut w.dehaze, -100.0..=100.0, d.dehaze, fine);

        ui.separator();
        let mut grade = |ui: &mut egui::Ui| {
            edited |= color_grading_controls(
                ui,
                &mut w.color_grade,
                self.preview_state.grade_band_mut(),
                fine,
            );
        };
        if crate::v2::enabled(ui.ctx()) {
            crate::v2::section(ui, "Color grading", true, grade)
        } else {
            ui.strong("Color Grading");
            grade(ui);
        }

        edited
    }

    /// Detail panel: AI denoise, sharpening, and manual noise reduction.
    /// Returns whether any control changed, for the caller to stage once.
    pub(crate) fn develop_detail_controls(&mut self, ui: &mut egui::Ui, fine: bool) -> bool {
        let gallery = crate::v2::enabled(ui.ctx());
        let (denoise_status, mut edited) = denoise::show(self, ui, fine);
        edited |= crate::ui_process::recover_detail(self, ui);
        // --- Detail (sharpening) ---
        // Lightroom's Detail panel, with its raw-file defaults pre-applied
        // (capture sharpening). Holding the mask-preview modifier (Alt) while
        // dragging Masking swaps the preview for the edge-mask overlay:
        // white = sharpened, black = suppressed.
        let d = DevelopSettings::default();
        let w = self.develop.working_mut();
        let group = |ui: &mut egui::Ui, title: &str, body: &mut dyn FnMut(&mut egui::Ui)| {
            if gallery {
                crate::v2::section(ui, title, true, body)
            } else {
                body(ui)
            }
        };
        self.preview_state.set_sharpen_mask_view(false);
        group(ui, "Manual noise reduction", &mut |ui| {
            ui.add_enabled_ui(
                denoise_status != crate::denoise_preview::DenoiseStatus::Applied,
                |ui| {
                    let tuning =
                        |ui: &mut egui::Ui, enabled, controls: [(&str, &mut f32, f32); 2]| {
                            if w.process_version != rpe_core::ProcessVersion::V2 {
                                return false;
                            }
                            ui.add_enabled_ui(enabled, |ui| {
                                // Leave room beside the Classic rails for the full labels.
                                if !gallery {
                                    ui.spacing_mut().slider_width =
                                        (ui.available_width() - SLIDER_LABEL_RESERVE - 42.)
                                            .max(48.);
                                }
                                let mut changed = false;
                                for (label, value, default) in controls {
                                    changed |= noise_tuning_slider(ui, label, value, default, fine);
                                }
                                changed
                            })
                            .inner
                        };
                    edited |= slider(ui, "Color", &mut w.color_nr, 0.0..=100.0, d.color_nr, fine);
                    edited |= tuning(
                        ui,
                        w.color_nr > 0.,
                        [
                            ("Color Detail", &mut w.color_detail, d.color_detail),
                            (
                                "Color Smoothness",
                                &mut w.color_smoothness,
                                d.color_smoothness,
                            ),
                        ],
                    );
                    edited |= slider(
                        ui,
                        "Luminance",
                        &mut w.luma_nr,
                        0.0..=100.0,
                        d.luma_nr,
                        fine,
                    );
                    edited |= tuning(
                        ui,
                        w.luma_nr > 0.,
                        [
                            ("Luminance Detail", &mut w.luma_detail, d.luma_detail),
                            ("Luminance Contrast", &mut w.luma_contrast, d.luma_contrast),
                        ],
                    );
                },
            );
        });
        group(ui, "Sharpening", &mut |ui| {
            edited |= crate::ui_process::precision_sharpening(ui, w);
            edited |= slider(
                ui,
                "Amount",
                &mut w.sharpen.amount,
                0.0..=150.0,
                d.sharpen.amount,
                fine,
            );
            edited |= slider(
                ui,
                "Radius",
                &mut w.sharpen.radius,
                0.5..=3.0,
                d.sharpen.radius,
                fine,
            );
            edited |= slider(
                ui,
                "Detail",
                &mut w.sharpen.detail,
                0.0..=100.0,
                d.sharpen.detail,
                fine,
            );
            let (masking_changed, masking_resp) = slider_with_response(
                ui,
                "Masking",
                &mut w.sharpen.masking,
                0.0..=100.0,
                d.sharpen.masking,
                fine,
            );
            edited |= masking_changed;
            let mask_gesture = ui.input(|i| {
                self.settings_flow
                    .keymap
                    .gesture_active(MouseGesture::SharpenMaskPreview, i.modifiers)
            });
            self.preview_state
                .set_sharpen_mask_view(mask_gesture && masking_resp.is_pointer_button_down_on());
        });
        edited
    }
}
