use super::super::tablet::controls::local_adjustment;
use super::*;
use eframe::egui::{vec2, Button, Color32, ScrollArea, Ui};
use rpe_core::develop::LocalAdjustments;

const TOUCH: f32 = 44.0;

impl Masking {
    pub(in crate::app) fn show(
        &mut self,
        ui: &mut Ui,
        history: &mut EditHistory,
        worker: Option<&RenderWorker>,
        side_by_side: bool,
    ) -> bool {
        let Some(worker) = worker else { return false };
        if self.draft.is_some() || self.shape_draft.is_some() {
            return ui
                .add_enabled_ui(false, |ui| {
                    self.show_controls(ui, history, worker, side_by_side)
                })
                .inner;
        }
        self.show_controls(ui, history, worker, side_by_side)
    }

    fn show_controls(
        &mut self,
        ui: &mut Ui,
        history: &mut EditHistory,
        worker: &RenderWorker,
        side_by_side: bool,
    ) -> bool {
        let mut changed = false;
        let mut dragging = false;
        ui.horizontal(|ui| {
            let width = ui.available_width() - 2.0 * ui.spacing().item_spacing.x;
            if ui
                .add_enabled_ui(self.pending.is_none(), |ui| {
                    ui.add_sized(
                        [width * 0.26, TOUCH],
                        Button::new("Brush").selected(self.brush_target == Some(BrushTarget::New)),
                    )
                })
                .inner
                .on_hover_text("Create a brush mask")
                .clicked()
            {
                self.cancel_brush();
                self.cancel_shape();
                self.selected = None;
                self.shape_target = None;
                self.brush_target = Some(BrushTarget::New);
                self.brush.erase = false;
                self.invalidate_texture();
                self.overlay = true;
            }
            for (label, target, fraction) in [
                ("Subject", Target::Subject, 0.31),
                ("Background", Target::Background, 0.43),
            ] {
                let response = ui
                    .add_enabled_ui(self.pending.is_none(), |ui| {
                        ui.add_sized([width * fraction, TOUCH], Button::new(label).truncate())
                    })
                    .inner;
                let description = if target == Target::Subject {
                    "Select Subject"
                } else {
                    "Select Background"
                };
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        self.pending.is_none(),
                        description,
                    )
                });
                if response
                    .on_hover_text("Create a mask on this iPad")
                    .clicked()
                {
                    self.start(worker, history, target);
                }
            }
        });
        self.shape_creation(ui, history.working());
        if let Some((_, target)) = self.pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match target {
                    Target::Subject => "Selecting subject…",
                    Target::Background => "Selecting background…",
                });
            });
            if ui
                .add_sized(
                    [ui.available_width(), TOUCH],
                    Button::new("Cancel")
                        .stroke(egui::Stroke::new(1.0, Color32::from_rgb(230, 90, 90))),
                )
                .clicked()
            {
                self.cancel(Some(worker));
            }
        } else {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled_ui(history.can_undo(), |ui| {
                        ui.add_sized([54.0, TOUCH], Button::new("Undo"))
                    })
                    .inner
                    .clicked()
                {
                    self.cancel_brush();
                    self.cancel_shape();
                    changed |= history.undo();
                    self.sync_selection(history.working());
                    self.invalidate_texture();
                }
                if ui
                    .add_enabled_ui(history.can_redo(), |ui| {
                        ui.add_sized([54.0, TOUCH], Button::new("Redo"))
                    })
                    .inner
                    .clicked()
                {
                    self.cancel_brush();
                    self.cancel_shape();
                    changed |= history.redo();
                    self.sync_selection(history.working());
                    self.invalidate_texture();
                }
                if ui
                    .add_sized([44.0, TOUCH], Button::selectable(self.fine, "Fine"))
                    .on_hover_text("Adjust in small steps")
                    .clicked()
                {
                    self.fine = !self.fine;
                }
            });
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        // A child panel's layout may expand beyond its clipped glass surface.
        // Bound the scroller by that surface so lower controls remain reachable.
        let visible_height = (ui.clip_rect().bottom() - ui.cursor().top()).max(0.0);
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            ui.spacing_mut().scroll.floating = false;
            ScrollArea::vertical()
                .id_salt("masking-scroll")
                .max_height(visible_height)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let count = history.working().masks.len();
                    if self.brush_target != Some(BrushTarget::New)
                        && !matches!(self.shape_target, Some(ShapeTarget::New(_)))
                        && self.selected.is_none_or(|index| index >= count)
                    {
                        self.selected = count.checked_sub(1);
                        if let Some(index) = self.selected {
                            self.select_component(history.working(), index, 0);
                            self.overlay = true;
                        }
                        self.invalidate_texture();
                    }
                    for (index, mask) in history.working().masks.iter().enumerate() {
                        let title = format!("{} · {}", index + 1, super::mask_label(mask));
                        if ui
                            .add_sized(
                                [ui.available_width(), TOUCH],
                                Button::selectable(self.selected == Some(index), title).truncate(),
                            )
                            .clicked()
                        {
                            self.selected = Some(index);
                            self.select_component(history.working(), index, 0);
                            self.overlay = true;
                            self.invalidate_texture();
                        }
                    }
                    if self.brush_active() {
                        self.brush_controls(ui, side_by_side);
                    }
                    let Some(index) = self.selected else { return };
                    if self.component_controls(ui, history, index) {
                        changed = true;
                        return;
                    }
                    let mask = &history.working().masks[index];
                    let has_overlay = super::coverage_available(mask);
                    let mut values = mask.adjustments;
                    let previous = values;
                    let reset = LocalAdjustments {
                        color_grade: values.color_grade,
                        smooth_vibrance: values.smooth_vibrance,
                        blend_noise: values.blend_noise,
                        ..Default::default()
                    };
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled_ui(has_overlay, |ui| {
                                ui.add_sized(
                                    [88.0, TOUCH],
                                    Button::selectable(self.overlay && has_overlay, "Overlay"),
                                )
                            })
                            .inner
                            .on_disabled_hover_text("Coverage preview unavailable for this mask")
                            .clicked()
                        {
                            self.overlay = !self.overlay;
                        }
                        let delete = Button::new("Delete mask")
                            .stroke(egui::Stroke::new(1.0, Color32::from_rgb(230, 90, 90)));
                        if ui
                            .add_sized([96.0, TOUCH], delete)
                            .on_hover_text("Delete mask and its adjustments. Undo to restore it.")
                            .clicked()
                        {
                            self.cancel_brush();
                            self.cancel_shape();
                            self.brush_target = None;
                            self.shape_target = None;
                            self.selected_component = 0;
                            history.working_mut().masks.remove(index);
                            history.commit();
                            self.selected = history
                                .working()
                                .masks
                                .len()
                                .checked_sub(1)
                                .map(|last| index.min(last));
                            if let Some(index) = self.selected {
                                self.select_component(history.working(), index, 0);
                            }
                            self.invalidate_texture();
                            changed = true;
                        }
                    });
                    if history.working().masks.len() != count {
                        return;
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.strong("Adjustments");
                        if ui
                            .add_enabled_ui(values != reset, |ui| {
                                ui.add_sized([65.0, TOUCH], Button::new("Reset"))
                            })
                            .inner
                            .clicked()
                        {
                            // Only clear the sliders offered here. Retain color grading and response choices.
                            values = reset;
                        }
                    });
                    let width = ui.available_width();
                    let columns = if side_by_side { 2 } else { 1 };
                    let column_width = (width - 12.0 * (columns - 1) as f32) / columns as f32;
                    let mut row = egui::Rect::NOTHING;
                    for (index, (label, value, range, description)) in [
                        (
                            "Exposure",
                            &mut values.exposure,
                            -5.0..=5.0,
                            "Brightness in stops.",
                        ),
                        (
                            "Contrast",
                            &mut values.contrast,
                            -100.0..=100.0,
                            "Contrast between light and dark tones.",
                        ),
                        (
                            "Highlights",
                            &mut values.highlights,
                            -100.0..=100.0,
                            "Brightness of highlights.",
                        ),
                        (
                            "Shadows",
                            &mut values.shadows,
                            -100.0..=100.0,
                            "Brightness of shadows.",
                        ),
                        (
                            "Whites",
                            &mut values.whites,
                            -100.0..=100.0,
                            "White clipping point.",
                        ),
                        (
                            "Blacks",
                            &mut values.blacks,
                            -100.0..=100.0,
                            "Black clipping point.",
                        ),
                        (
                            "Temp",
                            &mut values.temp,
                            -300.0..=300.0,
                            "Warmer or cooler colors in the mask.",
                        ),
                        (
                            "Tint",
                            &mut values.tint,
                            -300.0..=300.0,
                            "Green to magenta color shift.",
                        ),
                        (
                            "Hue",
                            &mut values.hue,
                            -100.0..=100.0,
                            "Rotate colors around the hue wheel.",
                        ),
                        (
                            "Vibrance",
                            &mut values.vibrance,
                            -100.0..=100.0,
                            "Intensity of muted colors.",
                        ),
                        (
                            "Saturation",
                            &mut values.saturation,
                            -100.0..=100.0,
                            "Intensity of all colors.",
                        ),
                        (
                            "Dehaze",
                            &mut values.dehaze,
                            -100.0..=100.0,
                            "Cut atmospheric haze or add haze.",
                        ),
                        (
                            "Local Sharpness",
                            &mut values.sharpness,
                            0.0..=100.0,
                            "Extra sharpening within this mask.",
                        ),
                        (
                            "Local Noise",
                            &mut values.noise,
                            0.0..=100.0,
                            "Noise reduction within this mask.",
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if index % columns == 0 {
                            row = ui
                                .allocate_exact_size(vec2(width, 88.0), egui::Sense::hover())
                                .0;
                        }
                        let column = egui::Rect::from_min_size(
                            row.min + vec2((index % columns) as f32 * (column_width + 12.0), 0.0),
                            vec2(column_width, 88.0),
                        );
                        dragging |= local_adjustment(
                            ui,
                            column,
                            label,
                            value,
                            range,
                            description,
                            self.fine,
                        );
                    }
                    if previous != values {
                        let noise_changed = previous.noise != values.noise;
                        history.working_mut().masks[index].adjustments = values;
                        if noise_changed {
                            rpe_core::develop::use_current_noise_filters(history.working_mut());
                        }
                        self.overlay = false;
                        changed = true;
                    }
                });
        });
        self.dragging = dragging;
        if !self.dragging {
            history.commit();
        }
        changed
    }
}
