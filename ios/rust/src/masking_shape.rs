//! Analytic masks use the same staged pointer lifecycle and engine coverage as brushes.
use super::*;
use crate::app::canvas_input::ToolPointer;
use eframe::egui::{Color32, Pos2, Rect, Stroke};
use rpe_catalog::DevelopAction;
use rpe_core::develop::CombineOp;
use rpe_core::{Crop, MaskComponent};
#[path = "masking_shape_outline.rs"]
mod outline;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShapeKind {
    Linear,
    Radial,
    Rectangle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ShapeTarget {
    New(ShapeKind),
    Add(usize, ShapeKind, CombineOp),
    Existing(usize, usize),
}

pub(super) struct ShapeDraft {
    pub mask: Mask,
    target: ShapeTarget,
    component: usize,
    image: Rect,
    view: Crop,
    oriented: (usize, usize),
    start: Pos2,
    original: MaskGeometry,
    handle: Option<usize>,
    valid: bool,
}

impl ShapeKind {
    pub(super) const ALL: [(Self, &'static str); 3] = [
        (Self::Linear, "Linear gradient"),
        (Self::Radial, "Radial gradient"),
        (Self::Rectangle, "Rectangle"),
    ];

    fn geometry(self, a: [f32; 2], b: [f32; 2]) -> MaskGeometry {
        let center = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        let radius = [(a[0] - b[0]).abs() * 0.5, (a[1] - b[1]).abs() * 0.5];
        match self {
            Self::Linear => MaskGeometry::Linear { start: b, end: a },
            Self::Radial => MaskGeometry::Radial {
                center,
                radius,
                feather: 0.5,
                angle: 0.,
            },
            Self::Rectangle => MaskGeometry::Rect {
                min: [a[0].min(b[0]), a[1].min(b[1])],
                max: [a[0].max(b[0]), a[1].max(b[1])],
                feather: 0.,
            },
        }
    }
}

fn uv(image: Rect, p: Pos2) -> [f32; 2] {
    [
        (p.x - image.left()) / image.width(),
        (p.y - image.top()) / image.height(),
    ]
}

fn screen(image: Rect, uv: [f32; 2]) -> Pos2 {
    image.min + egui::vec2(uv[0] * image.width(), uv[1] * image.height())
}

fn handles(geometry: &MaskGeometry) -> Vec<[f32; 2]> {
    match *geometry {
        MaskGeometry::Linear { start, end } => vec![
            start,
            end,
            [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5],
        ],
        MaskGeometry::Radial {
            center,
            radius,
            angle,
            ..
        } => {
            let (s, c) = angle.to_radians().sin_cos();
            vec![
                [center[0] + radius[0] * c, center[1] + radius[0] * s],
                [center[0] - radius[1] * s, center[1] + radius[1] * c],
                center,
            ]
        }
        MaskGeometry::Rect { min, max, .. } => {
            vec![min, max, [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5]]
        }
        _ => vec![],
    }
}

fn offset(p: [f32; 2], delta: [f32; 2]) -> [f32; 2] {
    [p[0] + delta[0], p[1] + delta[1]]
}

impl ShapeDraft {
    fn begin(
        target: ShapeTarget,
        edit: &DevelopSettings,
        image: Rect,
        oriented: (usize, usize),
        start: Pos2,
    ) -> Option<Self> {
        if !image.is_positive()
            || !start.is_finite()
            || (!matches!(target, ShapeTarget::Existing(..)) && !image.contains(start))
        {
            return None;
        }
        let view = edit.crop.unwrap_or_default();
        let (mut mask, component, kind) = match target {
            ShapeTarget::New(kind) => (
                Mask::from_geometry(kind.geometry([0.; 2], [0.; 2])),
                0,
                Some((kind, CombineOp::Add)),
            ),
            ShapeTarget::Add(index, kind, op) => {
                let mask = edit.masks.get(index)?.clone();
                let component = mask.components.len();
                (mask, component, Some((kind, op)))
            }
            ShapeTarget::Existing(index, component) => {
                (edit.masks.get(index)?.clone(), component, None)
            }
        };
        if let Some((kind, op)) = kind {
            let c = MaskComponent::anchored(
                kind.geometry(uv(image, start), uv(image, start)),
                op,
                view,
            );
            if component == mask.components.len() {
                mask.components.push(c);
            } else {
                mask.components[component] = c;
            }
        }
        let c = mask.components.get(component)?;
        let original = c.geometry.clone();
        let anchor = c.anchor.unwrap_or(view);
        let handle = if kind.is_none() {
            handles(&original)
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let p = screen(
                        image,
                        anchor.remap_uv(&view, p, oriented.0 as f32, oriented.1 as f32),
                    );
                    (i, p.distance(start))
                })
                .filter(|(_, d)| *d <= 28.)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        } else {
            None
        };
        if kind.is_none() && handle.is_none() {
            return None;
        }
        Some(Self {
            mask,
            target,
            component,
            image,
            view,
            oriented,
            start,
            original,
            handle,
            valid: false,
        })
    }

    fn sample(&mut self, position: Pos2) {
        if !position.is_finite() {
            return;
        }
        let c = &mut self.mask.components[self.component];
        let anchor = c.anchor.unwrap_or(self.view);
        let map = |p| {
            self.view.remap_uv(
                &anchor,
                uv(self.image, p),
                self.oriented.0 as f32,
                self.oriented.1 as f32,
            )
        };
        let (a, b) = (map(self.start), map(position));
        let delta = [b[0] - a[0], b[1] - a[1]];
        self.valid = self.start.distance(position) >= 4.;
        c.geometry = match self.target {
            ShapeTarget::New(kind) | ShapeTarget::Add(_, kind, _) => {
                if kind != ShapeKind::Linear {
                    self.valid &= (self.start.x - position.x).abs() >= 2.
                        && (self.start.y - position.y).abs() >= 2.;
                }
                kind.geometry(a, b)
            }
            ShapeTarget::Existing(..) => match self.original.clone() {
                MaskGeometry::Linear { mut start, mut end } => {
                    if self.handle != Some(1) {
                        start = offset(start, delta);
                    }
                    if self.handle != Some(0) {
                        end = offset(end, delta);
                    }
                    self.valid &= (end[0] - start[0]).hypot(end[1] - start[1]) > 0.0001;
                    MaskGeometry::Linear { start, end }
                }
                MaskGeometry::Radial {
                    mut center,
                    mut radius,
                    feather,
                    mut angle,
                } => {
                    if self.handle == Some(2) {
                        center = offset(center, delta);
                    } else {
                        let axis = self.handle.unwrap_or(0);
                        let p = offset(handles(&self.original)[axis], delta);
                        let (dx, dy) = (p[0] - center[0], p[1] - center[1]);
                        radius[axis] = (dx.hypot(dy)).max(0.001);
                        angle = if axis == 0 {
                            dy.atan2(dx).to_degrees()
                        } else {
                            (-dx).atan2(dy).to_degrees()
                        };
                    }
                    MaskGeometry::Radial {
                        center,
                        radius,
                        feather,
                        angle,
                    }
                }
                MaskGeometry::Rect {
                    mut min,
                    mut max,
                    feather,
                } => {
                    if self.handle != Some(1) {
                        min = offset(min, delta);
                    }
                    if self.handle != Some(0) {
                        max = offset(max, delta);
                    }
                    MaskGeometry::Rect {
                        min: [min[0].min(max[0]), min[1].min(max[1])],
                        max: [min[0].max(max[0]), min[1].max(max[1])],
                        feather,
                    }
                }
                geometry => geometry,
            },
        };
    }
}

impl Masking {
    pub fn shape_active(&self) -> bool {
        self.shape_target.is_some() && self.pending.is_none()
    }

    pub fn cancel_shape(&mut self) {
        if self.shape_draft.take().is_some() {
            self.invalidate_texture();
        }
    }

    pub(super) fn settle_shape(&mut self, history: &mut EditHistory) -> bool {
        let Some(draft) = self.shape_draft.take() else {
            return false;
        };
        self.invalidate_texture();
        if !draft.valid {
            return false;
        }
        let index = match draft.target {
            ShapeTarget::New(_) => {
                let index = history.working().masks.len();
                history.working_mut().masks.push(draft.mask);
                index
            }
            ShapeTarget::Add(index, ..) | ShapeTarget::Existing(index, _) => {
                let Some(mask) = history.working_mut().masks.get_mut(index) else {
                    return false;
                };
                *mask = draft.mask;
                index
            }
        };
        if !history.commit_as(DevelopAction::Mask) {
            return false;
        }
        self.selected = Some(index);
        self.selected_component = draft.component;
        self.shape_target = Some(ShapeTarget::Existing(index, draft.component));
        true
    }

    pub fn shape_events(
        &mut self,
        history: &mut EditHistory,
        image: Rect,
        oriented: (usize, usize),
        events: Vec<ToolPointer>,
    ) -> bool {
        if self.shape_draft.as_ref().is_some_and(|draft| {
            draft.image != image
                || draft.oriented != oriented
                || draft.view != history.working().crop.unwrap_or_default()
        }) {
            self.cancel_shape();
        }
        let mut changed = false;
        for event in events {
            if history.save_failed() {
                break;
            }
            match event {
                ToolPointer::Start { position, .. } => {
                    self.cancel_shape();
                    if let Some(target) = self.shape_target.filter(|_| self.pending.is_none()) {
                        if history.commit() {
                            self.shape_draft = ShapeDraft::begin(
                                target,
                                history.working(),
                                image,
                                oriented,
                                position,
                            );
                            self.overlay = true;
                            self.invalidate_texture();
                        }
                    }
                }
                ToolPointer::Move { position, .. } => {
                    if let Some(draft) = &mut self.shape_draft {
                        draft.sample(position);
                        self.invalidate_texture();
                    }
                }
                ToolPointer::End { position, .. } => {
                    if let Some(draft) = &mut self.shape_draft {
                        draft.sample(position);
                    }
                    changed |= self.settle_shape(history);
                }
                ToolPointer::Cancel => self.cancel_shape(),
            }
        }
        changed
    }

    pub fn shape_handles(
        &self,
        ui: &egui::Ui,
        area: Rect,
        image: Rect,
        edit: &DevelopSettings,
        oriented: (usize, usize),
    ) {
        let view = edit.crop.unwrap_or_default();
        let component = if let Some(draft) = &self.shape_draft {
            draft.mask.components.get(draft.component)
        } else if let Some(ShapeTarget::Existing(index, component)) = self.shape_target {
            edit.masks
                .get(index)
                .and_then(|mask| mask.components.get(component))
        } else {
            None
        };
        let Some(component) = component else {
            return;
        };
        let anchor = component.anchor.unwrap_or(view);
        let painter = ui.painter().with_clip_rect(area);
        let map = |p| {
            screen(
                image,
                anchor.remap_uv(&view, p, oriented.0 as f32, oriented.1 as f32),
            )
        };
        outline::outline(&component.geometry, map, ui, area);
        let points: Vec<_> = handles(&component.geometry).into_iter().map(map).collect();
        if points.len() == 3 {
            if matches!(component.geometry, MaskGeometry::Radial { .. }) {
                painter.line_segment([points[0], points[2]], Stroke::new(1., Color32::WHITE));
                painter.line_segment([points[1], points[2]], Stroke::new(1., Color32::WHITE));
            } else {
                painter.line_segment([points[0], points[1]], Stroke::new(1., Color32::WHITE));
            }
        }
        for p in points {
            painter.circle_filled(p, 8., Color32::BLACK);
            painter.circle_stroke(p, 7., Stroke::new(2., Color32::WHITE));
        }
    }
}

#[cfg(test)]
#[path = "masking_shape_tests.rs"]
mod tests;
