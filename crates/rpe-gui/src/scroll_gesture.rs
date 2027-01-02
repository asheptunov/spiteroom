//! Mouse-wheel and two-finger scrolling over the Develop photo (#755): plain
//! scrolling moves around a zoomed photo, Shift+scroll moves it sideways and
//! Alt+scroll changes photos (#769).
//!
//! Raw wheel events are read here rather than egui's smoothed scroll delta,
//! which folds Shift+scroll into the sideways axis and keeps a gesture's first
//! modifiers for as long as a trackpad keeps sending momentum.

use super::*;
use egui::{Context, Id, Modifiers, MouseWheelUnit, TouchPhase, Vec2};

#[cfg(windows)]
#[path = "touchpad.rs"]
pub(crate) mod touchpad;

/// Scroll events further apart than this belong to separate gestures.
const QUIET: f64 = 0.15;
/// macOS starts momentum this soon after the fingers lift.
const MOMENTUM: f64 = 0.05;

/// What the current run of scroll events is doing.
#[derive(Clone, Copy, Default, PartialEq)]
enum Owner {
    #[default]
    Unclaimed,
    Moving,
    Turning,
    /// Turned photos or zoomed, and whatever follows is left over from that.
    Spent,
}

/// One scroll toward another photo. Negative goes to the next one.
#[derive(Clone, Copy)]
enum Turn {
    Lines(f32),
    Points(f32),
}

/// The way a scroll went furthest. macOS reports Shift+wheel sideways.
fn furthest(delta: Vec2) -> f32 {
    if delta.x.abs() > delta.y.abs() {
        delta.x
    } else {
        delta.y
    }
}

/// What one frame's scrolling asks for, wherever the pointer is.
#[derive(Clone, Default)]
pub(crate) struct Scroll {
    pub(super) pan: Vec2,
    turns: Vec<Turn>,
    /// Something else happened since the last turn; drop the partial step.
    reset: bool,
}

#[derive(Clone, Default)]
struct Tracker {
    pass: u64,
    last: f64,
    owner: Owner,
    /// The photo-changing gesture that claimed this run needs a held key.
    keyed: bool,
    lifted: bool,
    momentum: bool,
    frame: Scroll,
}

impl Tracker {
    fn start_over(&mut self) {
        self.owner = Owner::Unclaimed;
        self.lifted = false;
        self.momentum = false;
    }

    fn phase(&mut self, phase: TouchPhase, now: f64) {
        match phase {
            TouchPhase::Start if self.lifted && now - self.last <= MOMENTUM => {
                self.lifted = false;
                self.momentum = true;
                if self.owner == Owner::Turning && self.keyed {
                    self.owner = Owner::Spent;
                }
            }
            TouchPhase::Start => self.start_over(),
            TouchPhase::End | TouchPhase::Cancel if self.momentum => self.start_over(),
            TouchPhase::End | TouchPhase::Cancel => self.lifted = true,
            TouchPhase::Move => {}
        }
        self.last = now;
    }

    fn wheel(
        &mut self,
        keymap: &Keymap,
        unit: MouseWheelUnit,
        delta: Vec2,
        modifiers: Modifiers,
        points_per: Vec2,
    ) {
        if delta == Vec2::ZERO {
            return;
        }
        // Ctrl/Cmd+scroll zooms, which egui reports as `zoom_delta`.
        if modifiers.command || modifiers.ctrl {
            self.owner = Owner::Spent;
            self.frame.reset = true;
            return;
        }
        if let Some(keyed) = keymap::scroll::turns_photos(keymap, modifiers) {
            if self.owner == Owner::Spent {
                return;
            }
            self.owner = Owner::Turning;
            self.keyed = keyed;
            let along = if keyed { furthest(delta) } else { delta.y };
            if along != 0.0 {
                self.frame.turns.push(match unit {
                    MouseWheelUnit::Point => Turn::Points(along),
                    MouseWheelUnit::Line | MouseWheelUnit::Page => Turn::Lines(along),
                });
            }
            return;
        }
        self.frame.reset = true;
        if matches!(self.owner, Owner::Turning | Owner::Spent) {
            self.owner = Owner::Spent;
        } else if !modifiers.alt {
            self.owner = Owner::Moving;
            let delta = if modifiers.shift {
                egui::vec2(furthest(delta), 0.0)
            } else {
                delta
            };
            self.frame.pan += match unit {
                MouseWheelUnit::Point => delta,
                MouseWheelUnit::Line => delta * points_per.x,
                MouseWheelUnit::Page => delta * points_per.y,
            };
        }
    }
}

/// Sort this frame's wheel events. Call it every frame a photo is on show,
/// drawn or not, so a gesture is followed across a change of photo. Repeat
/// calls within one pass return the same answer.
pub(crate) fn read(ctx: &Context, keymap: &Keymap) -> Scroll {
    let key = Id::new("photo scroll");
    let pass = ctx.cumulative_pass_nr();
    let mut tracker = ctx.data(|d| d.get_temp::<Tracker>(key)).unwrap_or_default();
    if tracker.pass == pass + 1 {
        return tracker.frame;
    }
    #[cfg(windows)]
    touchpad::on_show(ctx);
    let shown_last_pass = tracker.pass == pass;
    tracker.pass = pass + 1;
    tracker.frame = Scroll::default();
    let points_per = egui::vec2(
        ctx.options(|o| o.input_options.line_scroll_speed),
        ctx.content_rect().height(),
    );
    ctx.input(|input| {
        let mut scrolled = false;
        for event in &input.events {
            let egui::Event::MouseWheel {
                unit,
                delta,
                phase,
                modifiers,
            } = event
            else {
                continue;
            };
            if !shown_last_pass {
                tracker.start_over();
            }
            // A slow frame delivers its events late, so within a run of
            // frames only a quiet one ends a gesture (below).
            scrolled = true;
            tracker.phase(*phase, input.time);
            tracker.wheel(keymap, *unit, *delta, *modifiers, points_per);
        }
        if !scrolled && input.time - tracker.last > QUIET {
            tracker.start_over();
        }
    });
    if tracker.owner != Owner::Unclaimed {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(QUIET * 1.1));
    }
    let frame = tracker.frame.clone();
    ctx.data_mut(|d| d.insert_temp(key, tracker));
    frame
}

/// Act on this frame's scrolling over the photo drawn by `resp`. `turning`
/// is false where the photo can't be changed by scrolling.
pub(crate) fn apply(
    app: &mut RpeApp,
    ui: &egui::Ui,
    resp: &egui::Response,
    gallery: bool,
    turning: bool,
) {
    if app.overlays.settings.is_some() {
        return;
    }
    let scroll = read(ui.ctx(), &app.settings_flow.keymap);
    // Panels, menus and dialogs sit above the photo and keep their scrolling.
    let over = resp.contains_pointer();
    #[cfg(windows)]
    touchpad::drawn(
        ui.ctx(),
        over,
        app.preview_state.zoom().overflows()
            && keymap::scroll::turns_photos(&app.settings_flow.keymap, Modifiers::NONE).is_none(),
    );
    if !over {
        return;
    }
    let reverse = app.settings_flow.settings.scroll_reverse;
    let pan = if reverse.moving {
        -scroll.pan
    } else {
        scroll.pan
    };
    if pan != Vec2::ZERO {
        if gallery && app.crop_edit().is_some() {
            // New UI's crop view moves its framed photo, as dragging does.
            if app.preview_state.zoom().overflows() {
                crate::ui_preview::framing::pan(ui.ctx(), pan);
            }
        } else {
            app.preview_state.zoom_mut().pan(pan);
        }
        ui.ctx().request_repaint();
    }
    if !turning || !resp.hovered() {
        return;
    }
    let strip = app.preview_state.filmstrip_mut();
    if scroll.reset {
        strip.reset_wheel_points();
    }
    let sign = if reverse.photos { -1.0 } else { 1.0 };
    let mut steps = 0;
    for turn in scroll.turns {
        match turn {
            // On macOS winit reserves pixel deltas for precise devices.
            // Even a fractional line delta there is a discrete wheel event.
            // Other platforms can deliver fractional lines from touchpads.
            Turn::Lines(lines) if cfg!(target_os = "macos") || lines.abs() >= 1.0 => {
                steps += wheel_step_from_lines(lines * sign);
                strip.reset_wheel_points();
            }
            Turn::Lines(lines) => {
                *strip.wheel_points_mut() -= lines * sign * crate::app_helpers::POINTS_PER_PHOTO
            }
            Turn::Points(points) => *strip.wheel_points_mut() -= points * sign,
        }
        steps += consume_point_wheel_steps(strip.wheel_points_mut());
    }
    if steps != 0 {
        app.navigate(steps);
    }
}

/// The hover help under Classic UI's zoom readout.
pub(crate) fn hint(keymap: &Keymap) -> String {
    let zoom = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    const MOVES: &str = "Scroll moves around a zoomed photo | ";
    const SIDEWAYS: &str = "Shift+scroll moves it sideways | ";
    let photos = match keymap.gesture_label(MouseGesture::ScrollPhotos).as_deref() {
        Some("Scroll") => "Scroll changes photo | ".to_string(),
        Some("Shift") => format!("Shift+scroll changes photo | {MOVES}"),
        Some(held) => format!("{held}+scroll changes photo | {MOVES}{SIDEWAYS}"),
        None => format!("{MOVES}{SIDEWAYS}"),
    };
    format!(
        "{photos}{zoom}+scroll zooms | click toggles fit/zoom | drag pans | \
         middle-drag pans (works while masking)"
    )
}

#[cfg(test)]
#[path = "scroll_gesture_tests.rs"]
mod tests;
