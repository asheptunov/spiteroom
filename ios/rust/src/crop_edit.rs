//! Modal crop session. Recipe changes participate in the same undo history as
//! Develop adjustments; rendering the full oriented frame is view state.

use eframe::egui::{Pos2, Rect};
use rpe_catalog::DevelopAction;
use rpe_core::{
    crop::{self, AspectRatio, Handle, MAX_STRAIGHTEN},
    orientation_edit::{orient_recipe, set_recipe_crop},
    Crop, DevelopSettings, Orientation,
};

use super::{canvas_input::ToolPointer, edit_history::EditHistory};

#[derive(Clone, Copy)]
enum Gesture {
    Resize { handle: Handle, previous: Pos2 },
    Rotate { initial: f32, center: Pos2 },
    Ruler { start: Pos2, end: Pos2 },
}

#[derive(Clone, Copy)]
struct Drag {
    base: Crop,
    ratio: Option<AspectRatio>,
    gesture: Gesture,
}

pub(super) struct CropEdit {
    entered: DevelopSettings,
    pub ratio: Option<AspectRatio>,
    pub ruler: bool,
    drag: Option<Drag>,
    angle_base: Option<Crop>,
}

impl CropEdit {
    pub fn new(history: &mut EditHistory) -> Self {
        history.commit();
        Self {
            entered: history.working().clone(),
            ratio: None,
            ruler: false,
            drag: None,
            angle_base: None,
        }
    }

    /// Clear only the crop for the full-frame preview. Legacy masks need their
    /// original anchor pinned before rendering a different frame.
    pub fn preview(settings: &DevelopSettings) -> DevelopSettings {
        let mut full = settings.clone();
        set_recipe_crop(&mut full, None);
        full
    }

    pub fn crop(history: &EditHistory) -> Crop {
        history.working().crop.unwrap_or_default()
    }

    pub fn dirty(&self, history: &EditHistory) -> bool {
        self.entered != *history.working()
    }

    pub fn cancel(&mut self, history: &mut EditHistory) -> bool {
        if !history.commit_as(DevelopAction::Crop) {
            return false;
        }
        *history.working_mut() = self.entered.clone();
        history.commit_as(DevelopAction::Crop)
    }

    fn set(history: &mut EditHistory, crop: Crop) {
        let value = (!crop.is_full_frame()).then_some(crop);
        if history.working().crop != value {
            set_recipe_crop(history.working_mut(), value);
        }
    }

    pub fn set_ratio(
        &mut self,
        history: &mut EditHistory,
        ratio: Option<AspectRatio>,
        aspect: f32,
    ) {
        self.ratio = ratio;
        if let Some(ratio) = ratio {
            let base = crop::fit_ratio(Self::crop(history), ratio.normalized(aspect));
            Self::set(history, crop::fit_angle(base, base.angle, aspect));
            history.commit_as(DevelopAction::Crop);
        }
    }

    pub fn flip_ratio(&mut self, history: &mut EditHistory, aspect: f32) {
        if let Some(ratio) = self.ratio.filter(|ratio| ratio.is_flippable()) {
            self.ratio = Some(ratio.flipped());
            let base = crop::flip_fit(Self::crop(history), aspect);
            Self::set(history, crop::fit_angle(base, base.angle, aspect));
            history.commit_as(DevelopAction::Crop);
        }
    }

    pub fn reset(&mut self, history: &mut EditHistory) {
        self.ratio = None;
        self.ruler = false;
        Self::set(history, Crop::default());
        history.commit_as(DevelopAction::Crop);
    }

    pub fn orient(&mut self, history: &mut EditHistory, delta: Orientation) {
        self.cancel_drag(history);
        self.finish_angle(history);
        orient_recipe(history.working_mut(), delta);
        if delta.swaps_dimensions() {
            if let Some(AspectRatio::Ratio(w, h)) = self.ratio {
                self.ratio = Some(AspectRatio::Ratio(h, w));
            }
        }
        let action = match delta {
            Orientation::Rotate90 => DevelopAction::RotateRight,
            Orientation::Rotate270 => DevelopAction::RotateLeft,
            Orientation::MirrorHorizontal | Orientation::MirrorVertical => DevelopAction::Mirror,
            _ => DevelopAction::Crop,
        };
        history.commit_as(action);
    }

    pub fn angle(&mut self, history: &mut EditHistory, degrees: f32, aspect: f32) {
        let base = *self.angle_base.get_or_insert_with(|| Self::crop(history));
        Self::set(
            history,
            crop::fit_angle(base, degrees.clamp(-MAX_STRAIGHTEN, MAX_STRAIGHTEN), aspect),
        );
    }

    pub fn finish_angle(&mut self, history: &mut EditHistory) {
        if self.angle_base.take().is_some() {
            history.commit_as(DevelopAction::Crop);
        }
    }

    /// Return whether undo/redo changed the rendered full-frame recipe.
    pub fn undo(&mut self, history: &mut EditHistory, redo: bool) -> bool {
        self.cancel_drag(history);
        self.finish_angle(history);
        let before = Self::preview(history.working());
        if redo {
            history.redo();
        } else {
            history.undo();
        }
        // Ratio is an editing constraint rather than persisted geometry. Release
        // it after recalling a crop that may have different proportions.
        self.ratio = None;
        before != Self::preview(history.working())
    }

    pub fn pointer(&mut self, history: &mut EditHistory, image: Rect, event: ToolPointer) {
        match event {
            ToolPointer::Start { position, .. } => self.start(history, image, position),
            ToolPointer::Move { position, .. } => self.update(history, image, position),
            ToolPointer::End { position, .. } => {
                self.update(history, image, position);
                if let Some(Drag {
                    gesture: Gesture::Ruler { start, end },
                    ..
                }) = self.drag.take()
                {
                    if let Some(correction) = ruler_correction(start, end) {
                        let base = Self::crop(history);
                        let aspect = image.width() / image.height();
                        let angle =
                            (base.angle + correction).clamp(-MAX_STRAIGHTEN, MAX_STRAIGHTEN);
                        Self::set(history, crop::fit_angle(base, angle, aspect));
                    }
                    self.ruler = false;
                }
                history.commit_as(DevelopAction::Crop);
            }
            ToolPointer::Cancel => self.cancel_drag(history),
        }
    }

    fn start(&mut self, history: &mut EditHistory, image: Rect, position: Pos2) {
        self.finish_angle(history);
        let base = Self::crop(history);
        let rect = screen_rect(image, base);
        let gesture = if self.ruler {
            if !rect.contains(position) {
                return;
            }
            Gesture::Ruler {
                start: position,
                end: position,
            }
        } else if let Some(handle) = pick_handle(rect, position) {
            Gesture::Resize {
                handle,
                previous: position,
            }
        } else {
            let center = rect.center();
            Gesture::Rotate {
                initial: pointer_angle(center, position),
                center,
            }
        };
        self.drag = Some(Drag {
            base,
            ratio: self.ratio,
            gesture,
        });
    }

    fn update(&mut self, history: &mut EditHistory, image: Rect, position: Pos2) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        let aspect = image.width() / image.height();
        let current = Self::crop(history);
        match &mut drag.gesture {
            Gesture::Resize { handle, previous } => {
                let delta = (position - *previous) / image.size();
                *previous = position;
                if let Some(ratio) = self.ratio {
                    if ratio.is_flippable()
                        && crop::flip_crossed(
                            &current,
                            *handle,
                            delta.x,
                            delta.y,
                            aspect,
                            ratio.pixel_ratio(aspect),
                        )
                    {
                        self.ratio = Some(ratio.flipped());
                    }
                }
                let k = self.ratio.map(|ratio| ratio.normalized(aspect));
                Self::set(
                    history,
                    crop::drag(current, *handle, delta.x, delta.y, k, aspect),
                );
            }
            Gesture::Rotate { initial, center } => {
                let angle = (drag.base.angle
                    + angle_delta(*initial, pointer_angle(*center, position)))
                .clamp(-MAX_STRAIGHTEN, MAX_STRAIGHTEN);
                Self::set(history, crop::fit_angle(drag.base, angle, aspect));
            }
            Gesture::Ruler { end, .. } => *end = position,
        }
    }

    pub fn finish_drag(&mut self, history: &mut EditHistory) {
        if self.drag.take().is_some() {
            history.commit_as(DevelopAction::Crop);
        }
    }

    pub fn cancel_drag(&mut self, history: &mut EditHistory) {
        if let Some(drag) = self.drag.take() {
            history.cancel_pending();
            self.ratio = drag.ratio;
        }
    }

    pub fn ruler_line(&self) -> Option<[Pos2; 2]> {
        match self.drag?.gesture {
            Gesture::Ruler { start, end } => Some([start, end]),
            _ => None,
        }
    }

    pub fn straightening(&self) -> bool {
        self.angle_base.is_some()
            || matches!(
                self.drag.map(|drag| drag.gesture),
                Some(Gesture::Rotate { .. })
            )
    }
}

pub(super) fn screen_rect(image: Rect, crop: Crop) -> Rect {
    Rect::from_min_max(
        image.lerp_inside(egui_vec(crop.x, crop.y)),
        image.lerp_inside(egui_vec(crop.x + crop.width, crop.y + crop.height)),
    )
}

fn egui_vec(x: f32, y: f32) -> eframe::egui::Vec2 {
    eframe::egui::vec2(x, y)
}

fn pick_handle(rect: Rect, pointer: Pos2) -> Option<Handle> {
    let radius = 22.0_f32.min(rect.width().min(rect.height()) / 3.0);
    let corners = [
        (Handle::TopLeft, rect.left_top()),
        (Handle::TopRight, rect.right_top()),
        (Handle::BottomLeft, rect.left_bottom()),
        (Handle::BottomRight, rect.right_bottom()),
    ];
    if let Some((handle, _)) = corners
        .into_iter()
        .map(|(h, p)| (h, p.distance(pointer)))
        .filter(|(_, d)| *d <= radius)
        .min_by(|a, b| a.1.total_cmp(&b.1))
    {
        return Some(handle);
    }
    let along_y = (rect.top()..=rect.bottom()).contains(&pointer.y);
    let along_x = (rect.left()..=rect.right()).contains(&pointer.x);
    for (handle, along, distance) in [
        (Handle::Left, along_y, (pointer.x - rect.left()).abs()),
        (Handle::Right, along_y, (pointer.x - rect.right()).abs()),
        (Handle::Top, along_x, (pointer.y - rect.top()).abs()),
        (Handle::Bottom, along_x, (pointer.y - rect.bottom()).abs()),
    ] {
        if along && distance <= radius {
            return Some(handle);
        }
    }
    rect.contains(pointer).then_some(Handle::Move)
}

fn pointer_angle(center: Pos2, pointer: Pos2) -> f32 {
    (pointer.y - center.y)
        .atan2(pointer.x - center.x)
        .to_degrees()
}
fn angle_delta(from: f32, to: f32) -> f32 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}
fn ruler_correction(a: Pos2, b: Pos2) -> Option<f32> {
    if a.distance(b) < 12.0 {
        return None;
    }
    let angle = pointer_angle(a, b);
    Some(90.0 * (angle / 90.0).round() - angle)
}

#[cfg(test)]
#[path = "crop_edit_tests.rs"]
mod tests;
