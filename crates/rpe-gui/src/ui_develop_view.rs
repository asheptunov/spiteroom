//! Develop view, embedded preview framing and scroll zoom.
use std::time::Instant;

use super::*;

impl RpeApp {
    pub(crate) fn develop_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(active_id) = self.session.active_id() else {
            self.preview_state.filmstrip_mut().set_fullscreen(false);
            self.session.enter_module(Module::Library);
            return;
        };

        // A shortcut can hide Detail during a drag. Only its live rail can
        // request the sharpening mask again this frame.
        self.preview_state.set_sharpen_mask_view(false);
        // Fullscreen shows only the image: skip the filmstrip and the controls
        // sidebar so the CentralPanel below fills the window.
        if !self.preview_state.filmstrip().fullscreen() {
            // Laid out first so the strip spans the window's full width, running
            // under both the preview and the sidebar (Lightroom's filmstrip).
            // Resizable (#323): dragging the top edge changes the strip's
            // height between FILMSTRIP_MIN_HEIGHT and FILMSTRIP_MAX_HEIGHT.
            // `default_size` only seeds the very first render — egui then
            // tracks the dragged size itself — but we also mirror the live
            // rect back into `filmstrip_height` every frame so `filmstrip()`
            // can derive cell sizing from it and the value survives photo
            // switches and fullscreen toggles without relying on egui's
            // internal panel memory.
            let filmstrip_response = egui::Panel::bottom("filmstrip")
                .resizable(true)
                .default_size(self.preview_state.filmstrip().height())
                .size_range(FILMSTRIP_MIN_HEIGHT..=FILMSTRIP_MAX_HEIGHT)
                .show_inside(ui, |ui| {
                    // `Panel::show_inside` persists its content response rect
                    // as the next panel size. The horizontal ScrollArea only
                    // asks for its content's natural height, so without this
                    // fill constraint every frame shrinks the panel back to
                    // the minimum and discards a resize drag.
                    ui.set_min_height(ui.max_rect().height());
                    self.filmstrip(ui);
                });
            self.preview_state.filmstrip_mut().set_height(
                filmstrip_response
                    .response
                    .rect
                    .height()
                    .clamp(FILMSTRIP_MIN_HEIGHT, FILMSTRIP_MAX_HEIGHT),
            );

            egui::Panel::right("develop_panel")
                .resizable(true)
                .default_size(360.0)
                .size_range(300.0..=560.0)
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        self.develop_controls(ui, active_id);
                    });
                });
        } else {
            // The Basic tone panel (source of alt-drag clip previews) doesn't
            // run in fullscreen, so a drag that was live when fullscreen was
            // entered can't be tracked anymore - treat it as released rather
            // than leaving stale `true` values from the last real frame.
            self.preview_state.clip_mut().clear_alt();
        }

        // Resolved unconditionally (fullscreen or not) so the hold hotkey and
        // sticky toggle/triangle state keep working even with the Basic panel
        // hidden - only the alt-drag inputs go away in fullscreen (above).
        let clip_hold = ctx.input(|i| {
            self.settings_flow
                .keymap
                .action_active(InputContext::Develop, i, Action::ClipHold)
        });
        self.preview_state.clip_mut().resolve(clip_hold);

        let image_area = egui::CentralPanel::default()
            .show_inside(ui, |ui| self.photo_surface(ui, ctx, active_id, false))
            .response
            .rect;

        // Outside the CentralPanel closure so a cull keystroke gets feedback on
        // every Develop path — the missing-original notice and the
        // still-rendering frame included — but positioned against the panel's
        // own rect, which excludes the sidebar and filmstrip.
        self.cull_toast_ui(ctx, image_area);

        // Crop-mode edits land in `working` immediately…
        self.write_through_crop();
        // …and, like a slider edit, snapshot for undo once the drag settles.
        self.record_history(ctx);
    }

    /// Both shells share the exact same preview pipeline and gesture handling.
    pub(crate) fn photo_surface(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        active_id: AssetId,
        gallery: bool,
    ) {
        crate::ui_screen::poll(&mut self.preview_state, ctx);
        let managed = self.preview_state.screen.active();
        let Some((path, original_missing)) = self
            .asset(active_id)
            .map(|a| (a.path.clone(), effective_missing(a)))
        else {
            return;
        };
        if original_missing {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.heading("Original file not found");
                    ui.label(path.display().to_string());
                    ui.add_space(8.0);
                    if ui.button("Find missing photo...").clicked() {
                        self.relink_missing_asset_from_file(active_id);
                    }
                    if ui.button("Find missing folder...").clicked() {
                        self.relink_missing_asset_from_folder(active_id);
                    }
                });
            });
            return;
        }
        // Disable the crop in the renderer while its overlay edits the full
        // frame. Request an explicit zoom only once we know native dimensions.
        // A fallback version must never alias another Develop version (#276).
        let version = self.develop.working_version.unwrap_or(-1);
        let cropping = self.crop_edit().is_some();
        let full_frame;
        let downsample = self
            .preview_state
            .preview()
            .full_size_for(active_id, version, &path)
            .and(self.preview_state.zoom().render_downsample());
        let settings = if cropping {
            full_frame = DevelopSettings {
                crop: None,
                ..self.develop.working().clone()
            };
            &full_frame
        } else {
            self.develop.working()
        };
        // While the Masking slider is alt-dragged, show the edge-mask
        // overlay in place of the photo (never during crop mode, which
        // needs the real frame under its rect).
        let mask_view = self.preview_state.sharpen_mask_view() && !cropping;
        let mask_overlay = (!cropping && !mask_view)
            .then(|| {
                self.mask_edit()
                    .and_then(crate::ui_masking_list::display_index)
            })
            .flatten();
        // The one gate for #245: a comparison shell reaches the renderer
        // only from Edit/Versions. See [`Self::comparison`].
        let compare = self.comparison();
        // Comparison panes and interactive overlays use whole-frame coordinates.
        // Keep both participants on their original matching render path.
        let visible = if cropping
            || self.mask_edit().is_some()
            || compare.needs_before()
            || self.preview_state.clip().any_visible()
        {
            None
        } else {
            self.preview_state.zoom().visible_window()
        };
        self.preview_state.preview_mut().update(
            ctx,
            active_id,
            version,
            &path,
            settings,
            PreviewOptions {
                visible,
                catalog: self.session.catalog.path(),
                downsample,
                sharpen_mask: mask_view,
                mask_overlay,
            },
        );

        let mask_before_settings = self.mask_before_settings();
        let before_settings =
            mask_before_settings.unwrap_or_else(|| before_compare_settings(self.develop.working()));
        if compare.needs_before() {
            // Comparison views always show the photo, never coverage tint.
            // In Mask mode this recipe omits only the active mask; generic
            // Develop comparison still renders the as-shot baseline.
            self.preview_state.before_preview_mut().update(
                ctx,
                active_id,
                version,
                &path,
                &before_settings,
                PreviewOptions {
                    catalog: self.session.catalog.path(),
                    downsample,
                    ..Default::default()
                },
            );
        }

        let showing_mask =
            crate::develop_preview::native::showing_sharpening_mask(self.preview_state.preview());
        let rendering = self.preview_state.preview().is_rendering()
            || (compare.needs_before() && self.preview_state.before_preview().is_rendering());
        let err = self
            .preview_state
            .preview()
            .error()
            .or_else(|| {
                compare
                    .needs_before()
                    .then(|| self.preview_state.before_preview().error())
                    .flatten()
            })
            .map(str::to_string);
        // Never present an old texture or the embedded JPEG as a failed DCP edit.
        let profile_needed = managed
            || matches!(settings.profile, Profile::Dcp(_))
            || (compare.needs_before() && matches!(before_settings.profile, Profile::Dcp(_)));
        if let Some(e) = err.as_deref().filter(|_| profile_needed) {
            ui.centered_and_justified(|ui| ui.colored_label(egui::Color32::LIGHT_RED, e));
            return;
        }
        // Show the embedded preview while the first render is in flight.
        let fallback = if managed {
            None
        } else {
            self.images.preview(ctx, active_id, &path)
        };
        let after_tex = self
            .preview_state
            .preview()
            .texture_for(active_id, version, &path)
            .cloned()
            .or(fallback);
        // An embedded JPEG has no edits and would be stretched into the
        // cropped rectangle. Only After has an embedded-preview framing pass.
        let before_tex = compare.needs_before().then(|| {
            crate::develop_preview::native::comparison_texture(self.preview_state.before_preview())
                .cloned()
        });

        let area = ui.max_rect();
        if let Some(after_tex) = after_tex {
            let full = self
                .preview_state
                .preview()
                .full_size_for(active_id, version, &path)
                .or_else(|| {
                    self.asset(active_id).map(|asset| {
                        let mut full = asset_preview_full_size(asset);
                        if gallery && !cropping {
                            let recipe = self.develop.working();
                            if recipe
                                .orientation
                                .is_some_and(Orientation::swaps_dimensions)
                            {
                                full = egui::vec2(full.y, full.x);
                            }
                            if let Some(c) = recipe.crop {
                                return full * egui::vec2(c.width, c.height);
                            }
                        }
                        full
                    })
                })
                .unwrap_or_else(|| after_tex.size_vec2());
            // Black and white mask weights are not clipped photo pixels.
            // Keep sticky warnings armed for the first photo frame.
            let clip_source = (!showing_mask && self.preview_state.clip().any_visible())
                .then_some((active_id, version, path.as_path()));
            let clip_generation = self.preview_state.preview().shown_generation();
            self.paint_photo(
                gallery,
                ui,
                ctx,
                PreviewFrame {
                    full,
                    after_tex: &after_tex,
                    before_tex: before_tex.flatten(),
                    compare,
                    clip_source,
                    clip_generation,
                },
            );
        } else if let Some(e) = &err {
            ui.centered_and_justified(|ui| {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("render failed: {e}"))
            });
        } else {
            ui.centered_and_justified(|ui| ui.label("Rendering…"));
        }

        if managed && !showing_mask {
            self.preview_state.screen.badge(ui, area);
        }
        if rendering && !gallery {
            egui::Area::new(egui::Id::new("render_status"))
                .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, 12.0))
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("rendering…");
                        });
                    });
                });
        }
    }

    /// The transient rating/color-label confirmation, centered under the image
    /// (#411). Deliberately painted on every Develop path, including while a
    /// render is still in flight and in fullscreen — fullscreen culling, where
    /// the filmstrip is hidden, is the case that most needs the feedback.
    ///
    /// Non-interactive: it must never take clicks or hover away from the photo
    /// underneath it during a cull pass.
    ///
    /// `image_area` is the Develop CentralPanel's rect, and the toast is placed
    /// against *that* rather than anchored to the context. An anchored `Area`
    /// resolves against the whole window, which in the default layout would put
    /// this over the filmstrip and off-center from the image, since the sidebar
    /// and filmstrip have already claimed their edges.
    pub(crate) fn cull_toast_ui(&mut self, ctx: &egui::Context, image_area: egui::Rect) {
        let now = Instant::now();
        // Without this the toast would linger on screen until some unrelated
        // input happened to wake the next frame.
        if let Some(remaining) = self.cull_toast.remaining_at(now) {
            ctx.request_repaint_after(remaining);
        }
        let Some(message) = self.cull_toast.visible_at(now).cloned() else {
            return;
        };
        egui::Area::new(egui::Id::new("cull_toast"))
            .fixed_pos(image_area.center_bottom() - egui::vec2(0.0, 32.0))
            // The fixed position is the toast's bottom center, not its top-left.
            .pivot(egui::Align2::CENTER_BOTTOM)
            // Deliberately *not* `constrain_to(image_area)`: with a CENTER_BOTTOM
            // pivot that clamps the layout width to the gap between the pivot and
            // the rect's edge, which wrapped the label to one or two characters
            // per line. The Area sizes to its content instead, and the pivot
            // keeps it centered over the image.
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    // An Area gives its content the *remaining* width to the
                    // right of the pivot, which under a CENTER_BOTTOM pivot is
                    // a few pixels — enough to wrap a word to one letter per
                    // line. Turning wrapping off lets the toast size to its own
                    // content instead, so it is exactly as wide as its longest
                    // line and no wider (no fixed width to keep in sync).
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.vertical_centered(|ui| {
                        // The glyph line: stars as text, or a square in the
                        // label's own color — the same palette the thumbnail
                        // borders use, so the toast and the grid agree.
                        if let Some(label) = message.swatch {
                            let size = egui::vec2(28.0, 28.0);
                            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            ui.painter().rect_filled(
                                rect,
                                4.0,
                                crate::widgets_thumbs::label_color(label),
                            );
                        } else if !message.glyph.is_empty() {
                            ui.label(egui::RichText::new(&message.glyph).size(24.0).strong());
                        }
                        ui.label(egui::RichText::new(&message.text).size(14.0));
                    });
                });
            });
    }

    /// Ctrl+scroll (or pinch) zoom about the pointer, while `resp` is
    /// hovered. Shared by the ordinary preview gesture set and crop mode,
    /// which otherwise routes pointer interaction through its own overlay.
    pub(crate) fn zoom_on_scroll(&mut self, ui: &egui::Ui, resp: &egui::Response) {
        // Crop and mask overlays own the drag response on this same layer.
        // contains_pointer still excludes panels and popups on higher layers.
        if !resp.contains_pointer() {
            return;
        }
        let factor = ui.input(|i| i.zoom_delta());
        if factor != 1.0 {
            self.preview_state
                .zoom_mut()
                .zoom_by(factor, ui.ctx().pointer_hover_pos());
        }
    }
}
