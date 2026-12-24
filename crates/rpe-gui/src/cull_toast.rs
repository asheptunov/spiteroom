//! The transient cull-feedback toast: the short "★★★" / "Red" notice shown
//! under the image when a rating or color-label keystroke lands (#411).
//!
//! Lightroom shows the same confirmation, and it earns its place when the
//! filmstrip is hidden — during fullscreen culling there is otherwise nothing
//! on screen that reflects the keystroke.
//!
//! Time is a parameter, never read from the clock in here. The caller passes
//! the frame's `Instant`, so the visibility rule is a pure function that tests
//! can exercise at chosen instants instead of sleeping through a real 1.5 s.

use std::time::{Duration, Instant};

use rpe_catalog::ColorLabel;

/// How long a toast stays up. Roughly Lightroom's dwell — long enough to read
/// during a cull pass, short enough not to sit over the image.
pub const TOAST_DWELL: Duration = Duration::from_millis(1500);

/// What one confirmation draws: a glyph line the eye reads at a glance, and the
/// same value spelled out underneath it.
///
/// A rating's glyph is its stars, so `glyph` carries the text. A color label has
/// no glyph character — it draws a swatch in the label's own color instead, so
/// `swatch` is set and `glyph` is empty. Exactly one of the two is populated.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ToastMessage {
    /// The large top line (e.g. `"★★★"`). Empty when `swatch` supplies the mark.
    pub glyph: String,
    /// A color square to paint as the top line, for labels.
    pub swatch: Option<ColorLabel>,
    /// The small line underneath, naming the value (`"3 stars"`, `"Red"`).
    pub text: String,
}

/// A single most-recent cull confirmation. Only one is ever shown: a second
/// keystroke replaces the first outright rather than stacking, so a fast cull
/// pass shows the latest value instead of a queue of stale ones.
#[derive(Default)]
pub struct CullToast {
    /// The message and the instant it stops being visible. `None` before the
    /// first keystroke, and after the caller observes an expired toast.
    shown: Option<(ToastMessage, Instant)>,
    pub(crate) shortcut: Option<String>,
}

impl CullToast {
    /// Show `message`, replacing any toast already up, for [`TOAST_DWELL`]
    /// starting at `now`.
    pub fn show(&mut self, message: ToastMessage, now: Instant) {
        self.shortcut = None;
        self.shown = Some((message, now + TOAST_DWELL));
    }

    /// The message to paint at `now`, or `None` once it has expired.
    pub fn visible_at(&self, now: Instant) -> Option<&ToastMessage> {
        self.shown
            .as_ref()
            .filter(|(_, expires_at)| now < *expires_at)
            .map(|(message, _)| message)
    }

    /// How much longer the toast is visible, for the caller's repaint request —
    /// without it the toast would linger until some other input woke a frame.
    pub fn remaining_at(&self, now: Instant) -> Option<Duration> {
        self.shown
            .as_ref()
            .map(|(_, expires_at)| expires_at.saturating_duration_since(now))
            .filter(|remaining| !remaining.is_zero())
    }
}

/// The toast for a settled star rating: the stars themselves, with the count
/// spelled out underneath. Zero has no stars to draw, so the glyph line is
/// empty and only the prose remains.
pub fn rating_message(stars: u8) -> ToastMessage {
    ToastMessage {
        glyph: "★".repeat(stars as usize),
        swatch: None,
        text: match stars {
            0 => "No rating".into(),
            1 => "1 star".into(),
            n => format!("{n} stars"),
        },
    }
}

/// The toast for a settled color label: a square in the label's own color, with
/// the name underneath. Clearing the label has no color to show, so it draws
/// prose alone rather than an empty or gray square.
pub fn label_message(label: ColorLabel) -> ToastMessage {
    ToastMessage {
        glyph: String::new(),
        swatch: (label != ColorLabel::None).then_some(label),
        text: match label {
            ColorLabel::None => "No label".into(),
            // Capitalized for display; `as_str` is the lowercase config spelling.
            other => {
                let name = other.as_str();
                let mut text = String::new();
                text.push_str(&name[..1].to_uppercase());
                text.push_str(&name[1..]);
                text
            }
        },
    }
}

#[cfg(test)]
#[path = "cull_toast_tests.rs"]
mod tests;

use crate::{v2, Action, InputContext, RpeApp};

fn enabled(ctx: &egui::Context) -> bool {
    v2::enabled(ctx) && v2::lenses::options(ctx).action_feedback
}

/// Called only for actions dispatched by the keymap. Never echo text input.
pub(crate) fn shortcut(
    app: &mut RpeApp,
    ctx: &egui::Context,
    context: InputContext,
    action: Action,
) {
    if !enabled(ctx) {
        return;
    }
    let chord = ctx.input(|i| app.settings_flow.keymap.pressed_label(context, action, i));
    if let Some(chord) = chord {
        app.cull_toast.show(
            ToastMessage {
                text: action.label(),
                ..Default::default()
            },
            Instant::now(),
        );
        app.cull_toast.shortcut = Some(chord);
    }
}

pub(crate) fn rating(
    app: &mut RpeApp,
    ctx: &egui::Context,
    context: InputContext,
    action: Action,
    (id, count): (crate::AssetId, usize),
) {
    let Some(asset) = app.asset(id) else { return };
    let feedback = enabled(ctx);
    let mut message = match action {
        Action::Rate(_) => rating_message(asset.cull.rating),
        Action::Label(_) => label_message(asset.cull.label),
        Action::Flag(_) if feedback => ToastMessage {
            text: action.label(),
            ..Default::default()
        },
        _ => return,
    };
    // A selection made earlier may be off screen while a photo is open.
    if count > 1 {
        message.text.push_str(&format!(", {count} photos"));
    }
    app.cull_toast.show(message, Instant::now());
    if feedback {
        app.cull_toast.shortcut =
            ctx.input(|i| app.settings_flow.keymap.pressed_label(context, action, i));
    }
}

fn activation(event: &egui::output::OutputEvent) -> Option<&str> {
    use egui::{output::OutputEvent as E, WidgetType as W};
    let (E::Clicked(info)
    | E::DoubleClicked(info)
    | E::TripleClicked(info)
    | E::ValueChanged(info)) = event
    else {
        return None;
    };
    if !info.enabled
        || !matches!(
            info.typ,
            W::Button | W::Checkbox | W::RadioButton | W::SelectableLabel | W::Slider
        )
    {
        return None;
    }
    info.label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 56 && !s.contains(['\n', '\\', '/']))
}

/// Prefer the interaction's meaning to a thumbnail caption or anonymous value.
pub(crate) fn action(ctx: &egui::Context, text: impl FnOnce() -> String) {
    if enabled(ctx) {
        let text = text();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("action description"), text));
    }
}

pub(crate) fn finish_frame(app: &mut RpeApp, ctx: &egui::Context) {
    if enabled(ctx) {
        let detail = ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::new("action description")));
        if let Some(text) = detail.or_else(|| {
            ctx.output(|o| {
                o.events
                    .iter()
                    .rev()
                    .find_map(activation)
                    .map(str::to_owned)
            })
        }) {
            app.cull_toast.show(
                ToastMessage {
                    text,
                    ..Default::default()
                },
                Instant::now(),
            );
        }
    }
    app.cull_toast_ui(ctx, ctx.content_rect());
}

impl RpeApp {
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
            .order(egui::Order::Foreground)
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
                    // Center within this message, not the previous Area width.
                    let chord = self.cull_toast.shortcut.as_deref();
                    let keys = chord.map_or(0., |text| crate::widgets_misc::keycap_width(ui, text));
                    let width = |text: &str, size| {
                        ui.painter()
                            .layout_no_wrap(
                                text.to_owned(),
                                egui::FontId::proportional(size),
                                ui.visuals().text_color(),
                            )
                            .size()
                            .x
                    };
                    let available = (image_area.width() - 38.).max(48.);
                    ui.set_width(
                        width(&message.text, 14.)
                            .max(width(&message.glyph, 24.))
                            .max(28.)
                            .max(keys)
                            .ceil()
                            .min(available),
                    );
                    ui.vertical_centered(|ui| {
                        if let Some(chord) = chord {
                            crate::widgets_misc::keycaps(ui, chord, keys, false);
                        }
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
}
