//! Frame, input and debug overlay dispatch for RpeApp.

use super::*;

#[path = "classic_grid.rs"]
pub(crate) mod classic_grid;

impl RpeApp {
    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        crate::settings::appearance::sync(self, &ctx);
        crate::slider_run::begin_frame(self, &ctx);
        self.sync_working();
        crate::agent_watch::poll(self, &ctx);
        let gallery = v2::enabled(&ctx);
        if gallery && crate::agent_requests::versions::show(self, ui) {
            return;
        }
        if !gallery {
            self.preview_state.agent_pair = None;
        }
        if !gallery {
            crate::version_compare::close(self);
            self.review.grid = Default::default();
        }
        if gallery {
            crate::ui_develop_sliders::denoise::settle(self, &ctx);
            crate::ui_import_overlay::drop_files(self, &ctx);
        }
        crate::diagnostics::feedback::step_aside(self);
        let screen =
            gallery && (self.overlays.settings.is_some() || self.import_flow.overlay.is_some());
        let modal = self.catalog_flow.upgrade.is_some()
            || self.develop.process_prompt.is_some()
            || crate::transfer::open(&ctx)
            || screen
            || self.overlays.asking_about_originals()
            || gallery && self.overlays.delete_prompt.is_some();
        let blocked = crate::input_owner::blocks_shortcuts(self, &ctx);
        if blocked {
            self.preview_state.before_after_mut().holding_before = false;
        }
        if !modal
            && !blocked
            && !(gallery
                && ctx.input(|i| i.key_pressed(egui::Key::Escape))
                && (egui::Popup::is_any_open(&ctx)
                    || ctx.any_popup_open()
                    || crate::v2::rename::cancel(&ctx)
                    || crate::v2_develop::picker::cancel(&ctx)
                    || crate::ui_masking_list::cancel_rename(self)
                    || crate::v2_develop::leave_comparison(self)
                    || v2_library::grid_keys::strip_escape(self, &ctx)
                    || (!self.preview_state.filmstrip().fullscreen()
                        && self.crop_edit().is_none()
                        && v2_glass::escape(&ctx))
                    || (self.mask_edit().is_some()
                        && !self.preview_state.filmstrip().fullscreen()
                        && {
                            if self.mask_edit().is_some_and(|m| {
                                m.painting || m.handle_drag.is_some() || m.body_drag.is_some()
                            }) {
                                let entered = self.develop.history.settled.clone();
                                self.develop.replace_working(entered, &mut self.canvas);
                                self.commit_edit();
                            }
                            self.exit_mask_mode();
                            true
                        })
                    || (self.session.module() == Module::Library
                        && self.review.pair.take().is_some())
                    || (self.session.module() == Module::Library && {
                        v2_library::deselect(self);
                        true
                    })))
        {
            self.handle_keys(&ctx);
        }
        self.maybe_start_auto_check(&ctx);

        crate::repaint::sync_title(self, &ctx);
        if !gallery {
            self.top_bar(ui);
            crate::ui_preview_choice::toast(self, &ctx);
        } else if !modal {
            crate::ui_progress::show(self, &ctx);
        }
        self.update_toast_ui(&ctx);
        self.support_flow.ui(&ctx, &mut self.status, !screen);

        if gallery {
            if !screen {
                v2::workspace(self, ui);
            }
        } else {
            match self.session.module() {
                Module::Library => self.library_view(ui, &ctx),
                Module::Develop => self.develop_view(ui, &ctx),
            }
        }

        // The modal overlays live at the top level, so they surface over whichever module is active.
        self.import_overlay_ui(&ctx);
        self.export_overlay(&ctx);
        self.settings_overlay_ui(&ctx);
        self.about_overlay_ui(&ctx);
        self.integrity_overlay_ui(&ctx);
        self.diagnostics_overlay_ui(&ctx);
        self.manage_tags_overlay_ui(&ctx);
        self.delete_overlay_ui(&ctx);
        crate::ui_originals::bursts(self, &ctx);
        crate::ui_originals::relink_choice(self, &ctx);
        crate::transfer::dialog(&ctx);
        crate::ui_rename::show(self, &ctx);
        crate::ui_process::dialog(self, &ctx);
        self.hide_folder_overlay_ui(&ctx);
        self.debug_overlay_ui(&ctx);
        self.catalog_settings_ui(&ctx);
        self.catalog_transition_ui(&ctx);
        if let Err(e) = catalog_flow::save_library(self) {
            self.status = format!("Library state could not be saved: {e}");
        }
        crate::repaint::pump(self, &ctx, gallery);
    }

    /// Dispatch keyboard shortcuts. `InputContext::App` actions (e.g. the
    /// debug-overlay toggle) fire regardless of module or active asset;
    /// Develop/Crop actions only fire in Develop with a photo selected.
    ///
    /// Develop and Library have independent undo stacks.
    pub(crate) fn handle_keys(&mut self, ctx: &egui::Context) {
        // A focused text box owns the keyboard: shortcuts must not fire while
        // the user is typing.
        if ctx.text_edit_focused() {
            self.preview_state.before_after_mut().holding_before = false;
            return;
        }

        for action in keymap::grid::asked(&self.settings_flow.keymap, InputContext::App, ctx) {
            cull_toast::shortcut(self, ctx, InputContext::App, action);
            if matches!(action, Action::InterfaceLarger | Action::InterfaceSmaller)
                && v2::enabled(ctx)
            {
                v2::step_size(ctx, action == Action::InterfaceLarger);
            }
            if self.session.module() == Module::Library
                && matches!(action, Action::Undo | Action::Redo)
            {
                v2_library::gallery_action(
                    self,
                    if action == Action::Undo {
                        v2_glass::Side::Undo
                    } else {
                        v2_glass::Side::Redo
                    },
                );
            }
            if matches!(action, Action::Back | Action::Forward) {
                v2::travel(self, ctx, action == Action::Forward);
            }
            if action == Action::ToggleDebugOverlay {
                self.debug_overlay = !self.debug_overlay;
            }
            crate::diagnostics::feedback::shortcut(self, action);
            if action == Action::OpenImport {
                self.open_import_overlay();
            }
            if action == Action::CheckForUpdates {
                self.start_update_check(ctx, false);
            }
            if v2::enabled(ctx) && matches!(action, Action::CopyEdits | Action::PasteEdits) {
                if let Some(id) = v2_library::cursor::photo(self) {
                    crate::transfer::run(self, ctx, id, action == Action::CopyEdits);
                }
            }
            if action == Action::SelectAll {
                let order = self.selection_order();
                self.session.select_all(&order);
            }
            if action == Action::DeletePhotos {
                self.open_delete_prompt();
            }
            if action == Action::FocusTagField && self.tag_editor_will_render() {
                self.tag_input.request_focus();
            }
        }

        if self.session.module() == Module::Library {
            if v2::enabled(ctx) {
                v2_library::grid_keys::marks(self, ctx);
            } else {
                classic_grid::keys(self, ctx);
            }
        }

        // Esc collapses a Library multi-selection back to the active photo.
        // Handled here rather than as a rebindable binding because Esc is an
        // overloaded modal exit (crop-cancel in Crop, fullscreen-exit in
        // Develop); an App-context Esc binding would collide with those in the
        // keymap's overlap check. Only consumes Esc while actually multi-selected.
        if self.session.module() == Module::Library
            && self.session.selection_len() > 1
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.session.clear_selection();
        }

        if self.session.module() != Module::Develop {
            return;
        }
        if v2::enabled(ctx) {
            v2_library::grid_keys::strip(self, ctx);
        }
        // Develop/Crop actions only make sense with a photo in focus; batch
        // cull targets are resolved per-action from the selection.
        let Some(active) = self.session.active_id() else {
            return;
        };

        let context = if self.crop_edit().is_some() {
            InputContext::Crop
        } else {
            InputContext::Develop
        };
        self.preview_state.before_after_mut().holding_before = ctx.input(|i| {
            self.settings_flow
                .keymap
                .action_active(context, i, Action::HoldBefore)
        });
        let actions = keymap::grid::asked(&self.settings_flow.keymap, context, ctx);
        let pointer = ctx.input(|i| i.pointer.latest_pos());
        for action in actions {
            if v2_library::grid_keys::is_mark(action) {
                let marked = (active, self.cull_targets().len());
                crate::v2_library::apply_mark(self, action);
                cull_toast::rating(self, ctx, context, action, marked);
                continue;
            }
            cull_toast::shortcut(self, ctx, context, action);
            match action {
                Action::CopyEdits | Action::PasteEdits => {}
                Action::Undo => self.undo(),
                Action::Redo => self.redo(),
                Action::CropCommit => {
                    v2_glass::dismiss(ctx, v2_glass::Side::Crop);
                    self.set_develop_tool_mode(DevelopToolMode::Edit)
                }
                Action::CropCancel => {
                    v2_glass::dismiss(ctx, v2_glass::Side::Crop);
                    self.cancel_crop();
                    self.set_develop_tool_mode(DevelopToolMode::Edit);
                }
                Action::CropFlipRatio => self.flip_crop_ratio(),
                Action::EnterCropMode => {
                    let target = if self.tool_mode() == DevelopToolMode::Crop {
                        DevelopToolMode::Edit
                    } else {
                        DevelopToolMode::Crop
                    };
                    self.set_develop_tool_mode(target);
                }
                Action::ToggleMaskMode => self.toggle_mask_mode(),
                Action::FinishMask => {
                    if self.mask_edit().is_some_and(|e| {
                        e.review.rename.is_none()
                            && !e.painting
                            && e.handle_drag.is_none()
                            && e.body_drag.is_none()
                    }) && !egui::Popup::is_any_open(ctx)
                        && !ctx.any_popup_open()
                    {
                        self.exit_mask_mode();
                        v2_glass::dismiss(ctx, v2_glass::Side::Masks);
                    }
                }
                Action::NavigatePrevious => self.navigate(-1),
                Action::NavigateNext => self.navigate(1),
                Action::ZoomIn => self.preview_state.zoom_mut().zoom_by(zoom::KEY_STEP, None),
                Action::ZoomOut => self
                    .preview_state
                    .zoom_mut()
                    .zoom_by(1.0 / zoom::KEY_STEP, None),
                Action::ToggleZoom => self.preview_state.zoom_mut().toggle(pointer),
                Action::ToggleBeforeAfter => self.toggle_before(),
                Action::HoldBefore => {}
                // A held modifier for the crop drag, read where the drag
                // starts (`crop_interact_and_paint`), not on key-press.
                Action::PanDrag => {}
                Action::ClipToggle => self.toggle_clip_sticky(),
                Action::ClipHold => {}
                Action::Rate(_) | Action::Label(_) | Action::Flag(_) => unreachable!(),
                Action::ToggleFullscreen => {
                    self.preview_state.filmstrip_mut().toggle_fullscreen();
                }
                Action::RotateLeft => self.apply_orientation_delta(Orientation::Rotate270),
                Action::RotateRight => self.apply_orientation_delta(Orientation::Rotate90),
                Action::MirrorHorizontal => {
                    self.apply_orientation_delta(Orientation::MirrorHorizontal)
                }
                Action::MirrorVertical => self.apply_orientation_delta(Orientation::MirrorVertical),
                // Dispatched above, unconditionally, before the Develop gate.
                Action::InterfaceLarger if !v2::enabled(ctx) => {
                    self.preview_state.zoom_mut().zoom_by(zoom::KEY_STEP, None)
                }
                Action::ToggleDebugOverlay
                | Action::Back
                | Action::Forward
                | Action::InterfaceLarger
                | Action::InterfaceSmaller
                | Action::OpenImport
                | Action::CheckForUpdates
                | Action::SendFeedback
                | Action::SelectAll
                | Action::DeletePhotos
                | Action::FocusTagField => {}
            }
        }

        // Esc dismisses fullscreen (a modal-style exit, so it's handled here
        // rather than as a rebindable binding — Esc is crop-cancel in Crop
        // context). Only consumes the key while actually fullscreen.
        if self.preview_state.filmstrip().fullscreen()
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            self.preview_state.filmstrip_mut().set_fullscreen(false);
        }
    }

    /// Top-left developer overlay: frame timing, build/version metadata, and
    /// memory use. Read-only (no interactive widgets), so it never steals
    /// focus/clicks from the photo.
    pub(crate) fn debug_overlay_ui(&mut self, ctx: &egui::Context) {
        if !self.debug_overlay {
            return;
        }
        // Without this, FPS/memory only update on input, not on a timer.
        // Throttled (not every frame) so the overlay doesn't pin the app to
        // continuous redraws for as long as it's open.
        ctx.request_repaint_after(std::time::Duration::from_millis(200));

        let rows = self.debug_overlay_rows(ctx);
        egui::Area::new(egui::Id::new("debug_overlay"))
            .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, 48.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    for (label, value) in rows {
                        if value.is_empty() {
                            ui.strong(label);
                        } else {
                            ui.horizontal(|ui| {
                                ui.label(label);
                                ui.monospace(value);
                            });
                        }
                    }
                });
            });
    }

    /// Metric rows for the debug overlay, grouped under section headers (a
    /// header row has an empty value). Adding a metric is just pushing another
    /// row here — no new abstraction needed.
    pub(crate) fn debug_overlay_rows(&self, ctx: &egui::Context) -> Vec<(String, String)> {
        let mut rows = Vec::new();

        rows.push(("Timing".into(), String::new()));
        let dt = ctx.input(|i| i.stable_dt);
        rows.push((
            "frame".into(),
            format!("{:.1} ms ({:.0} fps)", dt * 1000.0, 1.0 / dt),
        ));
        rows.push((
            "render".into(),
            match self.preview_state.preview().last_render_ms() {
                Some(ms) => format!("{ms:.1} ms"),
                None => "n/a".into(),
            },
        ));

        rows.push(("Build".into(), String::new()));
        rows.push(("version".into(), env!("CARGO_PKG_VERSION").into()));
        rows.push((
            "profile".into(),
            if cfg!(debug_assertions) {
                "debug".into()
            } else {
                "release".into()
            },
        ));
        rows.push((
            "git".into(),
            std::hint::black_box(GIT_SHA_MARKER)
                .strip_prefix("rpe-git-sha:")
                .unwrap_or(GIT_SHA_MARKER)
                .into(),
        ));

        rows.push(("Memory".into(), String::new()));
        rows.push((
            "mem".into(),
            match rpe_diagnostics::process_rss_bytes() {
                Some(bytes) => format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0)),
                None => "n/a".into(),
            },
        ));

        rows
    }
}
