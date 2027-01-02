//! Direct touch belongs to the surface where the sequence begins. Read raw
//! touches separately from egui's emulated primary pointer so a pinch cannot
//! also become a single-finger drag or a photo swipe.
use eframe::egui::{self, Pos2, Rect, TouchDeviceId, TouchId, TouchPhase, Vec2};

use super::viewport::{Geometry, Viewport, Zoom};
use crate::gestures::TrackpadGesture;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Previous,
    Next,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Swipe,
    Pan,
    Transform,
    Ignore,
}

struct Contact {
    id: (TouchDeviceId, TouchId),
    position: Pos2,
}

#[derive(Default)]
pub(super) struct CanvasInput {
    contacts: Vec<Contact>,
    route: Option<Route>,
    start: Pos2,
    travel: Vec2,
    velocity: Vec2,
}

impl CanvasInput {
    pub fn navigate(
        &mut self,
        response: &egui::Response,
        area: Rect,
        geometry: Geometry,
        viewport: &mut Viewport,
        trackpad: Vec<TrackpadGesture>,
    ) -> Option<Direction> {
        for gesture in trackpad {
            match gesture {
                TrackpadGesture::Pan { anchor, delta } if area.contains(anchor) => {
                    self.velocity = Vec2::ZERO;
                    viewport.translate(geometry, delta);
                }
                TrackpadGesture::Pinch { anchor, scale } if area.contains(anchor) => {
                    self.velocity = Vec2::ZERO;
                    viewport.magnify(geometry, anchor, Vec2::ZERO, scale);
                }
                _ => {}
            }
        }
        let mut touch_frame = !self.contacts.is_empty();
        let mut may_double_tap = true;
        let mut direction = None;
        response.ctx.input(|input| {
            for event in &input.events {
                if let egui::Event::Touch {
                    device_id,
                    id,
                    phase,
                    pos,
                    ..
                } = *event
                {
                    touch_frame = true;
                    let route = self.route;
                    if let Some(swipe) =
                        self.touch((device_id, id), phase, pos, area, geometry, viewport)
                    {
                        direction = Some(swipe);
                    }
                    if route == Some(Route::Pan) && phase == TouchPhase::End {
                        self.velocity = input.pointer.velocity();
                    }
                    if phase == TouchPhase::Cancel {
                        self.velocity = Vec2::ZERO;
                    }
                    if matches!(route, Some(Route::Transform | Route::Ignore))
                        || matches!(self.route, Some(Route::Transform | Route::Ignore))
                    {
                        may_double_tap = false;
                    }
                }
            }
        });
        if response.double_clicked() && may_double_tap && self.contacts.is_empty() {
            self.velocity = Vec2::ZERO;
            if viewport.zoom == Zoom::Fit {
                let anchor = response.interact_pointer_pos().unwrap_or(area.center());
                viewport.zoom_to(geometry, anchor, Vec2::ZERO, 1.0);
            } else {
                viewport.select(Zoom::Fit);
            }
        } else if !touch_frame && response.dragged() && viewport.zoom != Zoom::Fit {
            self.velocity = Vec2::ZERO;
            viewport.translate(geometry, response.drag_delta());
        } else if !touch_frame && !response.dragged() {
            self.inertia(response, geometry, viewport);
        }
        direction
    }

    fn touch(
        &mut self,
        id: (TouchDeviceId, TouchId),
        phase: TouchPhase,
        position: Pos2,
        area: Rect,
        geometry: Geometry,
        viewport: &mut Viewport,
    ) -> Option<Direction> {
        if phase == TouchPhase::Start {
            self.velocity = Vec2::ZERO;
            if self.contacts.is_empty() {
                self.start = position;
                self.travel = Vec2::ZERO;
                self.route = Some(if !area.contains(position) {
                    Route::Ignore
                } else if viewport.zoom == Zoom::Fit {
                    Route::Swipe
                } else {
                    Route::Pan
                });
            } else if self.contacts.len() == 1 && self.route != Some(Route::Ignore) {
                self.route = Some(if area.contains(position) {
                    Route::Transform
                } else {
                    Route::Ignore
                });
            } else {
                self.route = Some(Route::Ignore);
            }
            self.contacts.push(Contact { id, position });
            return None;
        }
        let index = self.contacts.iter().position(|contact| contact.id == id)?;
        let movement = position - self.contacts[index].position;
        if phase != TouchPhase::Cancel {
            match self.route {
                Some(Route::Swipe) => self.travel = position - self.start,
                Some(Route::Pan) => viewport.translate(geometry, movement),
                Some(Route::Transform) if self.contacts.len() == 2 => {
                    let before = self.contacts[index].position;
                    let other = self.contacts[1 - index].position;
                    let old_distance = before.distance(other);
                    let scale = if old_distance > 0.1 {
                        position.distance(other) / old_distance
                    } else {
                        1.0
                    };
                    let centroid = other.lerp(position, 0.5);
                    viewport.magnify(geometry, centroid, movement * 0.5, scale.max(0.001));
                }
                _ => {}
            }
        }
        self.contacts[index].position = position;
        match phase {
            TouchPhase::End | TouchPhase::Cancel => {
                self.contacts.swap_remove(index);
                let swipe = if self.contacts.is_empty()
                    && phase == TouchPhase::End
                    && self.route == Some(Route::Swipe)
                {
                    swipe_direction(self.travel)
                } else {
                    None
                };
                self.route = if self.contacts.is_empty() {
                    None
                } else {
                    Some(Route::Ignore)
                };
                swipe
            }
            _ => None,
        }
    }

    pub fn cancel_motion(&mut self) {
        self.velocity = Vec2::ZERO;
        if !self.contacts.is_empty() {
            self.route = Some(Route::Ignore);
        }
    }

    fn inertia(&mut self, response: &egui::Response, geometry: Geometry, viewport: &mut Viewport) {
        if viewport.zoom == Zoom::Fit || self.velocity.length() < 10.0 {
            self.velocity = Vec2::ZERO;
            return;
        }
        let dt = response.ctx.input(|input| input.stable_dt).min(0.05);
        let decay = (-7.0 * dt).exp();
        let before = viewport.image_rect(geometry);
        viewport.translate(geometry, self.velocity * ((1.0 - decay) / 7.0));
        self.velocity *= decay;
        if before == viewport.image_rect(geometry) {
            self.velocity = Vec2::ZERO;
        } else {
            response.ctx.request_repaint();
        }
    }
}

fn swipe_direction(delta: Vec2) -> Option<Direction> {
    (delta.x.abs() >= 72.0 && delta.x.abs() >= delta.y.abs() * 1.5).then_some(if delta.x < 0.0 {
        Direction::Next
    } else {
        Direction::Previous
    })
}

#[cfg(test)]
#[path = "canvas_input_tests.rs"]
mod tests;
