use super::shape::ShapeKind;
use super::*;
use eframe::egui::{Button, Color32, Ui};
use rpe_core::develop::CombineOp;

const TOUCH: f32 = 44.;
const OPS: [(CombineOp, &str); 3] = [
    (CombineOp::Add, "Add"),
    (CombineOp::Subtract, "Subtract"),
    (CombineOp::Intersect, "Intersect"),
];

fn geometry_name(geometry: &MaskGeometry) -> &'static str {
    match geometry {
        MaskGeometry::Linear { .. } => "Linear gradient",
        MaskGeometry::Radial { .. } => "Radial gradient",
        MaskGeometry::Rect { .. } => "Rectangle",
        MaskGeometry::Brush { .. } => "Brush",
        MaskGeometry::Raster { source, .. } => source.unwrap_or(RasterSource::Subject).label(),
    }
}

impl Masking {
    pub(super) fn select_component(
        &mut self,
        edit: &DevelopSettings,
        index: usize,
        component: usize,
    ) {
        self.cancel_brush();
        self.cancel_shape();
        self.selected = Some(index);
        self.selected_component = component;
        self.brush_target = None;
        self.shape_target = None;
        if let Some(c) = edit
            .masks
            .get(index)
            .and_then(|mask| mask.components.get(component))
        {
            match c.geometry {
                MaskGeometry::Brush { .. } => {
                    self.brush_target = Some(BrushTarget::Existing(index, component))
                }
                MaskGeometry::Linear { .. }
                | MaskGeometry::Radial { .. }
                | MaskGeometry::Rect { .. } => {
                    self.shape_target = Some(ShapeTarget::Existing(index, component))
                }
                _ => {}
            }
        }
        self.invalidate_texture();
    }

    pub(super) fn sync_selection(&mut self, edit: &DevelopSettings) {
        self.cancel_shape();
        if let Some(index) = self.selected.filter(|&i| i < edit.masks.len()) {
            let component = self
                .selected_component
                .min(edit.masks[index].components.len().saturating_sub(1));
            self.select_component(edit, index, component);
        } else {
            self.selected = edit.masks.len().checked_sub(1);
            self.shape_target = None;
            self.sync_brush_selection(edit);
            if let Some(index) = self.selected {
                self.select_component(edit, index, 0);
            }
        }
    }

    pub(super) fn shape_creation(&mut self, ui: &mut Ui, edit: &DevelopSettings) {
        ui.add_enabled_ui(self.pending.is_none(), |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.;
                for (kind, label) in [
                    (ShapeKind::Linear, "Linear"),
                    (ShapeKind::Radial, "Radial"),
                    (ShapeKind::Rectangle, "Rectangle"),
                ] {
                    if ui
                        .add_sized(
                            [width.max(44.), TOUCH],
                            Button::new(label)
                                .selected(self.shape_target == Some(ShapeTarget::New(kind)))
                                .truncate(),
                        )
                        .clicked()
                    {
                        self.cancel_brush();
                        self.cancel_shape();
                        self.brush_target = None;
                        self.selected = None;
                        self.shape_target = Some(ShapeTarget::New(kind));
                        self.overlay = true;
                        self.invalidate_texture();
                    }
                }
            });
            let pending = match (self.shape_target, self.brush_target) {
                (Some(ShapeTarget::New(kind)), _) => Some(format!(
                    "New {}",
                    ShapeKind::ALL.iter().find(|(k, _)| *k == kind).unwrap().1
                )),
                (Some(ShapeTarget::Add(_, kind, op)), _) => Some(format!(
                    "{} {}",
                    OPS.iter().find(|(o, _)| *o == op).unwrap().1,
                    ShapeKind::ALL.iter().find(|(k, _)| *k == kind).unwrap().1
                )),
                (_, Some(BrushTarget::Add(_, op))) => Some(format!(
                    "{} brush",
                    OPS.iter().find(|(o, _)| *o == op).unwrap().1
                )),
                _ => None,
            };
            if let Some(label) = pending {
                ui.label(label);
                ui.label("Drag on the photo.");
                if ui
                    .add_sized(
                        [ui.available_width(), TOUCH],
                        Button::new("Cancel")
                            .stroke(egui::Stroke::new(1., Color32::from_rgb(230, 90, 90))),
                    )
                    .clicked()
                {
                    self.cancel_shape();
                    self.cancel_brush();
                    self.shape_target = None;
                    self.brush_target = None;
                    if let Some(index) = self.selected {
                        self.select_component(edit, index, self.selected_component);
                    }
                    self.invalidate_texture();
                }
            }
        });
    }

    pub(super) fn component_controls(
        &mut self,
        ui: &mut Ui,
        history: &mut EditHistory,
        index: usize,
    ) -> bool {
        let count = history.working().masks[index].components.len();
        self.selected_component = self.selected_component.min(count.saturating_sub(1));
        let mask_count = history.working().masks.len();
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    index > 0,
                    Button::new("Mask up").min_size(egui::vec2(60., TOUCH)),
                )
                .clicked()
            {
                history.working_mut().masks.swap(index, index - 1);
                self.select_component(history.working(), index - 1, self.selected_component);
                changed = true;
            }
            if ui
                .add_enabled(
                    index + 1 < mask_count,
                    Button::new("Mask down").min_size(egui::vec2(60., TOUCH)),
                )
                .clicked()
            {
                history.working_mut().masks.swap(index, index + 1);
                self.select_component(history.working(), index + 1, self.selected_component);
                changed = true;
            }
        });
        if changed {
            return self.commit_components(history);
        }
        let invert = history.working().masks[index].invert;
        if ui
            .add_sized(
                [ui.available_width(), TOUCH],
                Button::new("Invert mask").selected(invert),
            )
            .clicked()
        {
            history.working_mut().masks[index].invert = !invert;
            return self.commit_components(history);
        }
        ui.strong("Components");
        for component in 0..count {
            let c = &history.working().masks[index].components[component];
            let name = c
                .name
                .as_deref()
                .unwrap_or_else(|| geometry_name(&c.geometry));
            let label = if component == 0 {
                name.to_owned()
            } else {
                format!(
                    "{} · {name}",
                    OPS.iter().find(|(op, _)| *op == c.op).unwrap().1
                )
            };
            if ui
                .add_sized(
                    [ui.available_width(), TOUCH],
                    Button::selectable(component == self.selected_component, label).truncate(),
                )
                .clicked()
            {
                self.select_component(history.working(), index, component);
                self.overlay = true;
            }
        }
        ui.horizontal(|ui| {
            for (op, label) in OPS {
                ui.scope(|ui| {
                    ui.spacing_mut().interact_size = egui::vec2(44., TOUCH);
                    egui::containers::menu::MenuButton::from_button(
                        Button::new(label).min_size(egui::vec2(44., TOUCH)),
                    )
                    .ui(ui, |ui| {
                        if ui.add_sized([160., TOUCH], Button::new("Brush")).clicked() {
                            self.cancel_brush();
                            self.cancel_shape();
                            self.shape_target = None;
                            self.brush_target = Some(BrushTarget::Add(index, op));
                            self.brush.erase = false;
                            self.overlay = true;
                            self.invalidate_texture();
                            ui.close();
                        }
                        for (kind, name) in ShapeKind::ALL {
                            if ui.add_sized([160., TOUCH], Button::new(name)).clicked() {
                                self.cancel_brush();
                                self.cancel_shape();
                                self.brush_target = None;
                                self.shape_target = Some(ShapeTarget::Add(index, kind, op));
                                self.overlay = true;
                                self.invalidate_texture();
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
        let component = self.selected_component;
        let Some(c) = history.working().masks[index].components.get(component) else {
            return false;
        };
        let op = c.op;
        let inverted = c.invert;
        if component > 0 {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.;
                for (value, label) in OPS {
                    if ui
                        .add_sized(
                            [width, TOUCH],
                            Button::selectable(op == value, label).truncate(),
                        )
                        .clicked()
                    {
                        history.working_mut().masks[index].components[component].op = value;
                        changed = true;
                    }
                }
            });
        }
        if ui
            .add_sized(
                [ui.available_width(), TOUCH],
                Button::new("Invert component").selected(inverted),
            )
            .clicked()
        {
            history.working_mut().masks[index].components[component].invert = !inverted;
            changed = true;
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    component > 0,
                    Button::new("Up").min_size(egui::vec2(44., TOUCH)),
                )
                .on_hover_text("Move component up")
                .clicked()
            {
                history.working_mut().masks[index]
                    .components
                    .swap(component, component - 1);
                self.select_component(history.working(), index, component - 1);
                changed = true;
            }
            if ui
                .add_enabled(
                    component + 1 < count,
                    Button::new("Down").min_size(egui::vec2(44., TOUCH)),
                )
                .on_hover_text("Move component down")
                .clicked()
            {
                history.working_mut().masks[index]
                    .components
                    .swap(component, component + 1);
                self.select_component(history.working(), index, component + 1);
                changed = true;
            }
            if ui
                .add_enabled(
                    count > 1,
                    Button::new("Delete component")
                        .truncate()
                        .min_size(egui::vec2(44., TOUCH))
                        .stroke(egui::Stroke::new(1., Color32::from_rgb(230, 90, 90))),
                )
                .clicked()
            {
                history.working_mut().masks[index]
                    .components
                    .remove(component);
                self.select_component(history.working(), index, component.min(count - 2));
                changed = true;
            }
        });
        // Use discrete fine steps so each change corresponds to one undo entry.
        if history.working().masks[index].components.is_empty() {
            return changed && self.commit_components(history);
        }
        let component = self
            .selected_component
            .min(history.working().masks[index].components.len() - 1);
        let c = &history.working().masks[index].components[component];
        if let MaskGeometry::Radial { mut feather, .. } | MaskGeometry::Rect { mut feather, .. } =
            c.geometry
        {
            let previous = feather;
            ui.horizontal(|ui| {
                ui.label(format!("Feather {:.0}%", feather * 100.));
                ui.add_space((ui.available_width() - 88. - ui.spacing().item_spacing.x).max(0.));
                if ui.add_sized([44., TOUCH], Button::new("−")).clicked() {
                    feather = (feather - 0.05).max(0.);
                }
                if ui.add_sized([44., TOUCH], Button::new("+")).clicked() {
                    feather = (feather + 0.05).min(1.);
                }
            });
            if feather != previous {
                let geometry =
                    &mut history.working_mut().masks[index].components[component].geometry;
                match geometry {
                    MaskGeometry::Radial { feather: value, .. }
                    | MaskGeometry::Rect { feather: value, .. } => *value = feather,
                    _ => unreachable!(),
                }
                changed = true;
            }
        }
        changed && self.commit_components(history)
    }

    fn commit_components(&mut self, history: &mut EditHistory) -> bool {
        self.invalidate_texture();
        let committed = history.commit_as(rpe_catalog::DevelopAction::Mask);
        if !committed {
            self.sync_selection(history.working());
        }
        committed
    }
}

#[cfg(test)]
#[path = "masking_component_controls_tests.rs"]
mod tests;
