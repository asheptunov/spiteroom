//! Brush gestures stage one vector stroke outside the durable recipe until release.
use super::*;
use crate::app::canvas_input::ToolPointer;
use eframe::egui::{Pos2, Rect};
use rpe_catalog::DevelopAction;
use rpe_core::develop::{BrushStroke, CombineOp, StrokePoint};
use rpe_core::{Crop, MaskComponent};

#[derive(Clone, Copy)]
pub(super) struct BrushOptions {
    // Percent of the current view's long edge (diameter), and percent coverage.
    pub size: f32,
    pub feather: f32,
    pub flow: f32,
    pub density: f32,
    pub erase: bool,
    pub auto_mask: bool,
}

impl Default for BrushOptions {
    fn default() -> Self {
        Self {
            size: 24.0,
            feather: 50.0,
            flow: 50.0,
            density: 100.0,
            erase: false,
            auto_mask: false,
        }
    }
}

/// Selected brush component, or a new mask awaiting its first stroke.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BrushTarget {
    New,
    Add(usize, CombineOp),
    Existing(usize, usize),
}

pub(super) struct Draft {
    pub mask: Mask,
    target: BrushTarget,
    component: usize,
    view: Crop,
    anchor: Crop,
    image: Rect,
    oriented: (usize, usize),
}

impl Draft {
    fn start(
        target: BrushTarget,
        options: BrushOptions,
        edit: &DevelopSettings,
        image: Rect,
        oriented: (usize, usize),
        position: Pos2,
        force: Option<f32>,
    ) -> Option<Self> {
        if !image.is_positive() || !image.contains(position) {
            return None;
        }
        let view = edit.crop.unwrap_or_default();
        let (mut mask, component) = match target {
            BrushTarget::New if !options.erase => {
                let mut mask = Mask::from_geometry(MaskGeometry::Brush {
                    strokes: Vec::new(),
                });
                mask.components[0].anchor = Some(view);
                (mask, 0)
            }
            BrushTarget::Add(index, op) if !options.erase => {
                let mut mask = edit.masks.get(index)?.clone();
                let component = mask.components.len();
                mask.components.push(MaskComponent::anchored(
                    MaskGeometry::Brush {
                        strokes: Vec::new(),
                    },
                    op,
                    view,
                ));
                (mask, component)
            }
            BrushTarget::New | BrushTarget::Add(..) => return None,
            BrushTarget::Existing(index, component) => (edit.masks.get(index)?.clone(), component),
        };
        let target_component = mask.components.get_mut(component)?;
        let anchor = target_component.anchor.unwrap_or(view);
        let MaskGeometry::Brush { strokes } = &mut target_component.geometry else {
            return None;
        };

        strokes.push(BrushStroke {
            points: Vec::new(),
            size: view.remap_size(
                &anchor,
                options.size / 200.0,
                oriented.0 as f32,
                oriented.1 as f32,
            ),
            feather: options.feather / 100.0,
            flow: options.flow / 100.0,
            density: options.density / 100.0,
            erase: options.erase,
            auto_mask: options.auto_mask,
        });
        let mut draft = Self {
            mask,
            target,
            component,
            view,
            anchor,
            image,
            oriented,
        };
        draft.sample(position, force);
        Some(draft)
    }

    fn sample(&mut self, position: Pos2, force: Option<f32>) -> bool {
        if !position.is_finite() {
            return false;
        }
        let uv = [
            (position.x - self.image.left()) / self.image.width(),
            (position.y - self.image.top()) / self.image.height(),
        ];
        let (ow, oh) = (self.oriented.0 as f32, self.oriented.1 as f32);
        let pos = self.view.remap_uv(&self.anchor, uv, ow, oh);
        let pressure = force
            .filter(|force| force.is_finite())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        let MaskGeometry::Brush { strokes } = &mut self.mask.components[self.component].geometry
        else {
            return false;
        };
        let Some(stroke) = strokes.last_mut() else {
            return false;
        };
        let far_enough = stroke.points.last().is_none_or(|point| {
            let dx = point.pos[0] - pos[0];
            let dy = point.pos[1] - pos[1];
            // Preserve pressure variation even if the tip has barely moved.
            let spacing = (stroke.size * 0.1).clamp(0.000_15, 0.002);
            dx * dx + dy * dy > spacing * spacing || (point.pressure - pressure).abs() > 0.04
        });
        if far_enough {
            stroke.points.push(StrokePoint { pos, pressure });
        }
        far_enough
    }

    fn commit(self, history: &mut EditHistory) -> Option<usize> {
        let index = match self.target {
            BrushTarget::New => {
                let index = history.working().masks.len();
                history.working_mut().masks.push(self.mask);
                index
            }
            BrushTarget::Existing(index, _) | BrushTarget::Add(index, _) => {
                *history.working_mut().masks.get_mut(index)? = self.mask;
                index
            }
        };
        history.commit_as(DevelopAction::Mask).then_some(index)
    }
}

impl Masking {
    pub fn brush_active(&self) -> bool {
        self.brush_target.is_some() && self.pending.is_none()
    }

    pub fn step_brush(&mut self, factor: f32) {
        if self.brush_active() && self.draft.is_none() {
            self.brush.size = (self.brush.size * factor).clamp(1.0, 100.0);
        }
    }

    pub fn brush_cursor(&self, ui: &egui::Ui, area: Rect, image: Rect) {
        if let Some(position) = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|&position| image.contains(position) && area.contains(position))
        {
            let radius = self.brush.size * 0.005 * image.width().max(image.height());
            let painter = ui.painter().with_clip_rect(area);
            painter.circle_stroke(
                position,
                radius,
                egui::Stroke::new(2.0, egui::Color32::BLACK),
            );
            painter.circle_stroke(
                position,
                radius,
                egui::Stroke::new(1.0, egui::Color32::WHITE),
            );
            if self.brush.feather > 0.0 && self.brush.feather < 100.0 {
                painter.circle_stroke(
                    position,
                    radius * (1.0 - self.brush.feather * 0.01),
                    egui::Stroke::new(1.0, egui::Color32::WHITE),
                );
            }
        }
    }

    pub fn cancel_brush(&mut self) {
        if self.draft.take().is_some() {
            self.invalidate_texture();
        }
    }

    pub(super) fn select_brush(&mut self, edit: &DevelopSettings, index: usize) {
        self.cancel_brush();
        self.brush_target = edit
            .masks
            .get(index)
            .and_then(|mask| {
                mask.components
                    .iter()
                    .position(|component| matches!(component.geometry, MaskGeometry::Brush { .. }))
            })
            .map(|component| BrushTarget::Existing(index, component));
    }

    pub(super) fn sync_brush_selection(&mut self, edit: &DevelopSettings) {
        if self.brush_target == Some(BrushTarget::New) && !edit.masks.is_empty() {
            self.selected = edit.masks.len().checked_sub(1);
        }
        if let Some(index) = self.selected.filter(|&index| index < edit.masks.len()) {
            self.select_brush(edit, index);
        } else if self.brush_active() {
            self.selected = None;
            self.brush_target = Some(BrushTarget::New);
            self.brush.erase = false;
        } else {
            self.brush_target = None;
        }
    }

    pub(super) fn settle_brush(&mut self, history: &mut EditHistory) -> bool {
        let Some(draft) = self.draft.take() else {
            return false;
        };
        let component = draft.component;
        let committed = if let Some(index) = draft.commit(history) {
            self.selected = Some(index);
            self.selected_component = component;
            self.brush_target = Some(BrushTarget::Existing(index, component));
            true
        } else {
            false
        };
        self.invalidate_texture();
        committed
    }

    pub fn brush_events(
        &mut self,
        history: &mut EditHistory,
        image: Rect,
        oriented: (usize, usize),
        events: Vec<ToolPointer>,
    ) -> bool {
        if self.draft.as_ref().is_some_and(|draft| {
            draft.image != image
                || draft.oriented != oriented
                || draft.view != history.working().crop.unwrap_or_default()
        }) {
            self.cancel_brush();
        }
        let mut committed = false;
        for event in events {
            if history.save_failed() {
                break;
            }
            match event {
                ToolPointer::Start { position, force } => {
                    self.cancel_brush();
                    if let Some(target) = self.brush_target.filter(|_| self.pending.is_none()) {
                        if history.commit() {
                            self.draft = Draft::start(
                                target,
                                self.brush,
                                history.working(),
                                image,
                                oriented,
                                position,
                                force,
                            );
                            if self.draft.is_some() {
                                self.overlay = true;
                                self.invalidate_texture();
                            }
                        }
                    }
                }
                ToolPointer::Move { position, force } => {
                    if self
                        .draft
                        .as_mut()
                        .is_some_and(|draft| draft.sample(position, force))
                    {
                        self.invalidate_texture();
                    }
                }
                ToolPointer::End { position, force } => {
                    if let Some(draft) = &mut self.draft {
                        // Lift often reports zero pressure; use the preceding deposit.
                        let previous_pressure =
                            match &draft.mask.components[draft.component].geometry {
                                MaskGeometry::Brush { strokes } => strokes
                                    .last()
                                    .and_then(|stroke| stroke.points.last())
                                    .map(|point| point.pressure),
                                _ => None,
                            };
                        draft.sample(
                            position,
                            force.filter(|force| *force > 0.0).or(previous_pressure),
                        );
                    }
                    committed |= self.settle_brush(history);
                }
                ToolPointer::Cancel => self.cancel_brush(),
            }
        }
        committed
    }
}

#[cfg(test)]
#[path = "masking_brush_tests.rs"]
mod tests;
