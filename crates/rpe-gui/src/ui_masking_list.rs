//! `impl RpeApp` methods for the masking panel shell and mask layer list.
//!
//! A `#[path]` sibling of `main.rs` (see #386): same compilation unit, same
//! privacy, split out only to keep any one file and `impl` block under the
//! architecture budgets.

use super::*;
#[path = "ui_mask_overlay.rs"]
mod overlay;
pub(crate) use overlay::{display_index, paint_proxy, prepare, MaskReview};
#[path = "ui_mask_rows.rs"]
mod rows;

pub(crate) fn cancel_rename(app: &mut RpeApp) -> bool {
    app.mask_edit_mut()
        .and_then(|edit| edit.review.rename.take())
        .is_some()
}

impl RpeApp {
    /// The Masking panel section: enter/leave the tool, pick/add/delete masks,
    /// tune the brush, and edit the active mask's local adjustments. Painting
    /// itself happens over the preview (see [`Self::mask_interact_and_paint`]).
    pub(crate) fn masking_controls(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Masking").strong());
            if self.mask_edit().is_some() {
                if ui
                    .button("Done")
                    .on_hover_text("Leave masking (M)")
                    .clicked()
                {
                    self.set_develop_tool_mode(DevelopToolMode::Edit);
                }
            } else {
                // Cold entry: start any mask type in one click. Brush opens a
                // paintable session (mask created on the first stroke); Linear
                // and Radial enter masking *and* drop that gradient in place, so
                // creating a gradient no longer requires a Brush detour first.
                let crop_free = self.crop_edit().is_none();
                if ui
                    .add_enabled(crop_free, egui::Button::new("Brush"))
                    .on_hover_text("Start a painted brush mask (M)")
                    .clicked()
                {
                    self.enter_mask_mode();
                }
                if ui
                    .add_enabled(crop_free, egui::Button::new("Linear"))
                    .on_hover_text("Start a linear gradient mask — drag its handles on the photo")
                    .clicked()
                {
                    self.start_geometry_mask(default_linear_geometry());
                }
                if ui
                    .add_enabled(crop_free, egui::Button::new("Radial"))
                    .on_hover_text("Start a radial gradient mask — drag its handles on the photo")
                    .clicked()
                {
                    self.start_geometry_mask(default_radial_geometry());
                }
            }
        });
        if self.mask_edit().is_none() {
            return;
        }
        ui.small("Brush masks paint on drag; gradient masks drag their handles. Ctrl+wheel zooms.");

        let has_active_mask = self
            .mask_edit()
            .as_ref()
            .and_then(|edit| edit.active)
            .is_some_and(|index| index < self.develop.working().masks.len());
        let showing_mask_before = self.mask_before_preview_active();
        let before_label = if showing_mask_before {
            "Show mask after"
        } else {
            "Show mask before"
        };
        if ui
            .add_enabled(has_active_mask, egui::Button::new(before_label))
            .on_hover_text(
                "Compare without the active mask; hold the configured Hold before shortcut for a momentary preview",
            )
            .clicked()
        {
            self.toggle_mask_before_preview();
        }

        self.mask_sections(ui, true, true);
    }
    pub(crate) fn mask_sections(&mut self, ui: &mut egui::Ui, list: bool, editor: bool) {
        // Select Subject needs the active photo's file to render for the
        // model; captured here so the row closures below stay borrow-simple.
        let subject_input = self
            .session
            .active_id()
            .and_then(|id| self.asset(id).map(|a| (id, a.path.clone())));
        let subject_busy = self.subject.is_busy();

        // --- mask list (layer rows; overlap order matters) ---
        let count = self.develop.working().masks.len();
        let active = self.mask_edit().and_then(|e| e.active);
        let mut mask_action: Option<MaskAction> = None;
        let gallery = crate::v2::enabled(ui.ctx());
        if list && gallery {
            rows::list(self, ui, active, editor, &subject_input, &mut mask_action);
        } else if list {
            self.masking_mask_list(
                ui,
                count,
                active,
                &subject_input,
                subject_busy,
                &mut mask_action,
            );
        }
        if editor && !(list && gallery) {
            if let Some(idx) = active.filter(|&i| i < count) {
                self.masking_active_mask_editor(
                    ui,
                    idx,
                    &subject_input,
                    subject_busy,
                    &mut mask_action,
                );
            } else if !list {
                ui.small("Use the left panel to add a mask.");
            } else if !gallery {
                ui.small("No mask yet — add a Brush, Linear, or Radial mask above.");
            }
        }
        if gallery
            && matches!(
                mask_action,
                Some(MaskAction::Select(_) | MaskAction::AddGeometry(_))
            )
        {
            self.enter_mask_mode();
        }
        match mask_action {
            Some(MaskAction::Select(i)) => {
                if let Some(edit) = self.mask_edit_mut() {
                    if gallery {
                        edit.show_overlay = true;
                        edit.preview_before = false;
                        edit.body_drag = None;
                    }
                    edit.active = Some(i);
                    edit.active_component = 0;
                    edit.handle_drag = None;
                    edit.overlay = None;
                }
            }
            Some(MaskAction::Add) => self.add_brush_mask(),
            Some(MaskAction::AddGeometry(g)) => self.add_geometry_mask(g),
            Some(MaskAction::Delete) => self.delete_active_mask(),
            Some(MaskAction::Move(from, to)) => self.move_mask(from, to),
            None => {}
        }
    }

    /// The mask layer list, Add/AI-Select row, subject status, and coverage
    /// overlay toggle. Records any pick/add/reorder into `mask_action`.
    #[allow(clippy::type_complexity)]
    fn masking_mask_list(
        &mut self,
        ui: &mut egui::Ui,
        count: usize,
        active: Option<usize>,
        subject_input: &Option<(AssetId, std::path::PathBuf)>,
        subject_busy: bool,
        mask_action: &mut Option<MaskAction>,
    ) {
        if count > 1 {
            ui.small("Masks apply top-to-bottom; a lower row paints over the ones above it where they overlap.");
        }
        for i in 0..count {
            ui.horizontal(|ui| {
                let kind = mask_kind_label(&self.develop.working().masks[i]);
                if ui
                    .selectable_label(active == Some(i), format!("{} · {kind}", i + 1))
                    .clicked()
                {
                    *mask_action = Some(MaskAction::Select(i));
                }
                // Reorder controls: ▲ moves a mask earlier (painted under), ▼
                // later (painted on top). Disabled at the ends.
                if ui
                    .add_enabled(i > 0, egui::Button::new("▲").small())
                    .on_hover_text("Move up (apply earlier / under)")
                    .clicked()
                {
                    *mask_action = Some(MaskAction::Move(i, i - 1));
                }
                if ui
                    .add_enabled(i + 1 < count, egui::Button::new("▼").small())
                    .on_hover_text("Move down (apply later / on top)")
                    .clicked()
                {
                    *mask_action = Some(MaskAction::Move(i, i + 1));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Add:");
            if ui
                .button("Brush")
                .on_hover_text("A painted brush mask")
                .clicked()
            {
                *mask_action = Some(MaskAction::Add);
            }
            if ui
                .button("Linear")
                .on_hover_text("A linear gradient — drag its handles on the photo")
                .clicked()
            {
                *mask_action = Some(MaskAction::AddGeometry(default_linear_geometry()));
            }
            if ui
                .button("Radial")
                .on_hover_text("A radial (elliptical) gradient — drag its handles on the photo")
                .clicked()
            {
                *mask_action = Some(MaskAction::AddGeometry(default_radial_geometry()));
            }
            if let Some((id, path)) = &subject_input {
                // One menu for every AI selection (#236), rather than a button
                // per target — the Add row is already wide, and this is the
                // shape Lightroom's "Create Mask" list uses.
                ui.menu_button(
                    if crate::v2::enabled(ui.ctx()) {
                        "AI Select"
                    } else {
                        "AI Select ⏷"
                    },
                    |ui| {
                        crate::v2::menu(ui);
                        crate::ui_progress::mask_info(ui);
                        for ai in subject_select::AiTarget::ALL {
                            if ui
                                .add_enabled(!subject_busy, egui::Button::new(ai.label()))
                                .on_hover_text(ai.tooltip())
                                .clicked()
                            {
                                self.subject_error = None;
                                self.subject.start(
                                    ui.ctx(),
                                    path.clone(),
                                    self.session.catalog.path(),
                                    self.develop.working().clone(),
                                    subject_select::SubjectTarget {
                                        asset: *id,
                                        kind: subject_select::SubjectTargetKind::NewMask,
                                        // A new mask's single component is the base; op is ignored.
                                        op: CombineOp::Add,
                                        ai,
                                        anchor: self.develop.working().crop.unwrap_or_default(),
                                    },
                                );
                                ui.close();
                            }
                        }
                    },
                );
            }
        });

        // Select Subject progress/error, next to the buttons that start it.
        if let Some(status) = self.subject.status() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                ui.label(status);
            });
        }
        if let Some(err) = &self.subject_error {
            ui.colored_label(ui.visuals().error_fg_color, format!("AI Select: {err}"));
        }

        // Overlay toggle.
        let mut show_overlay = self.mask_edit().is_some_and(|e| e.show_overlay);
        if crate::v2::toggle(ui, &mut show_overlay, "Show coverage overlay").changed() {
            if let Some(edit) = self.mask_edit_mut() {
                edit.show_overlay = show_overlay;
            }
        }
    }
}
