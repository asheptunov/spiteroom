//! Diagnostics for the accepted whole-photo fit preview. No detail tiles,
//! edit history or original RAW pixels are needed for the scope calculations.
use eframe::egui::{self, pos2, vec2, Color32, Rect, TextureHandle, Ui};
use rpe_core::{clipping_overlay_rgba, ClipModes, RenderedImage, RgbHistogram};

use super::{photo_texture::upload, tablet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    Luma,
    #[default]
    Rgb,
    Waveform,
}

/// View preferences carried between photos, independently of preview pixels.
#[derive(Clone, Copy, Default)]
pub(super) struct Options {
    open: bool,
    view: View,
    sticky: ClipModes,
}

#[derive(Default)]
pub(super) struct Scopes {
    pub open: bool,
    view: View,
    sticky: ClipModes,
    holding: bool,
    image: Option<RenderedImage>,
    histogram: Option<RgbHistogram>,
    waveform: Option<TextureHandle>,
    clip_texture: Option<TextureHandle>,
    clip_key: Option<ClipModes>,
}

impl Scopes {
    pub fn options(&self) -> Options {
        Options {
            open: self.open,
            view: self.view,
            sticky: self.sticky,
        }
    }

    pub fn restore_options(&mut self, options: Options) {
        self.open = options.open;
        self.view = options.view;
        self.sticky = options.sticky;
        self.holding = false;
    }

    pub fn accept(&mut self, size: [usize; 2], rgba: Vec<u8>) {
        self.image = Some(RenderedImage {
            width: size[0],
            height: size[1],
            rgba,
        });
        self.histogram = None;
        self.waveform = None;
        self.clip_key = None;
    }

    pub fn clear(&mut self) {
        self.image = None;
        self.histogram = None;
        self.waveform = None;
        self.clip_key = None;
        self.clip_texture = None;
        self.holding = false;
    }

    fn modes(&self, key_held: bool) -> ClipModes {
        let both = key_held || self.holding;
        ClipModes {
            shadow: self.sticky.shadow || both,
            highlight: self.sticky.highlight || both,
        }
    }

    pub fn overlay(&mut self, ctx: &egui::Context, enabled: bool) -> Option<&TextureHandle> {
        if !enabled {
            self.holding = false;
            return None;
        }
        let key_held = !ctx.text_edit_focused()
            && ctx.input(|input| input.key_down(egui::Key::J) && input.modifiers.is_none());
        let modes = self.modes(key_held);
        if modes == ClipModes::default() {
            return None;
        }
        let image = self.image.as_ref()?;
        if self.clip_key != Some(modes) {
            let rgba = clipping_overlay_rgba(&image.rgba, modes);
            self.clip_texture = Some(upload(
                ctx,
                self.clip_texture.take(),
                "Clipping overlay",
                [image.width, image.height],
                &rgba,
            ));
            self.clip_key = Some(modes);
        }
        self.clip_texture.as_ref()
    }

    pub fn needs_more_canvas(&self, canvas: Rect) -> bool {
        self.open
            && canvas.height() < 194.0
            && !(canvas.width() >= 430.0 && canvas.height() >= 138.0)
    }

    // Give the scope controls enough vertical room on the shortest windows.
    // Swipe and keyboard photo navigation remain available when its row is hidden.
    pub(super) fn fit_layout(
        &self,
        content: Rect,
        layout: super::tablet::TabletLayout,
    ) -> super::tablet::TabletLayout {
        if !self.needs_more_canvas(layout.canvas) {
            return layout;
        }
        let layout = super::tablet::TabletLayout::new(content, false, layout.has_navigation());
        if self.needs_more_canvas(layout.canvas) {
            super::tablet::TabletLayout::new(content, false, false)
        } else {
            layout
        }
    }

    /// Reserve room for the scope dock only while it is visible. The closed
    /// control floats at the upper right within the photo canvas.
    pub fn layout(&self, canvas: Rect) -> (Rect, Rect) {
        if !canvas.is_positive() {
            return (canvas, Rect::NOTHING);
        }
        if !self.open {
            let button =
                Rect::from_min_size(canvas.right_top() + vec2(-88.0, 0.0), vec2(88.0, 44.0));
            return (canvas, button);
        }
        let mut photo = canvas;
        let dock = if canvas.height() < 340.0 && canvas.width() >= 430.0 && canvas.height() >= 138.0
        {
            let width = (canvas.width() - 100.0).min(298.0);
            photo.max.x -= width + 12.0;
            Rect::from_min_max(
                pos2(photo.right() + 12.0, canvas.top()),
                canvas.right_bottom(),
            )
        } else if canvas.height() < 194.0 {
            // Very short windows use the dock over the photo, with Close always reachable.
            canvas
        } else {
            let height = (canvas.height() * 0.44)
                .clamp(138.0, 194.0)
                .min((canvas.height() - 12.0).max(0.0));
            let height = if canvas.height() >= 194.0 {
                height.min(canvas.height() - 56.0)
            } else {
                height
            };
            photo.min.y = (photo.min.y + height + 12.0).min(canvas.bottom());
            Rect::from_min_size(
                pos2(
                    canvas.center().x - canvas.width().min(600.0) * 0.5,
                    canvas.top(),
                ),
                vec2(canvas.width().min(600.0), height),
            )
        };
        (photo, dock)
    }

    pub fn show(&mut self, ui: &mut Ui, area: Rect) {
        if !area.is_positive() {
            self.holding = false;
            return;
        }
        if !self.open {
            self.holding = false;
            if tablet::dock_button(
                ui,
                area,
                "Scopes",
                "Show scopes",
                self.sticky != ClipModes::default(),
            ) {
                self.open = true;
                ui.ctx().request_repaint();
            }
            return;
        }
        if !ui.ctx().text_edit_focused() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.open = false;
            self.holding = false;
            ui.ctx().request_repaint();
            return;
        }
        tablet::paint_glass(ui.painter(), area);
        let content = area.shrink(8.0);
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("scopes").max_rect(content));
        ui.set_clip_rect(content);
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let row_width = ui.available_width();
        let summary = self.image.as_ref().map(|image| {
            self.histogram
                .get_or_insert_with(|| image.histogram(256))
                .clip_summary()
        });
        // Give the longer label extra room without shrinking any target below 44pt.
        let short = ((row_width - 12.0) / 4.0 - 8.0).max(44.0);
        let wave = (row_width - 12.0 - short * 3.0).max(44.0);
        ui.horizontal(|ui| {
            for (view, label) in [
                (View::Luma, "Luma"),
                (View::Rgb, "RGB"),
                (View::Waveform, "Waveform"),
            ] {
                if ui
                    .add_sized(
                        [if view == View::Waveform { wave } else { short }, 44.0],
                        egui::Button::selectable(self.view == view, label),
                    )
                    .clicked()
                {
                    self.view = view;
                }
            }
            if ui
                .add_sized([short, 44.0], egui::Button::new("Close"))
                .clicked()
            {
                self.open = false;
                self.holding = false;
                ui.ctx().request_repaint();
            }
        });
        let button_width = (row_width - 8.0) / 3.0;
        ui.horizontal(|ui| {
            for (value, label, help) in [
                (&mut self.sticky.shadow, "Shadows", "Show shadow clipping"),
                (
                    &mut self.sticky.highlight,
                    "Highlights",
                    "Show highlight clipping",
                ),
            ] {
                let response = ui.add_sized(
                    [button_width, 44.0],
                    egui::Button::selectable(*value, label),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        *value,
                        help,
                    )
                });
                if response.on_hover_text(help).clicked() {
                    *value = !*value;
                    ui.ctx().request_repaint();
                }
            }
            let response = ui
                .add_sized([button_width, 44.0], egui::Button::new("Hold both"))
                .on_hover_text("Hold to show both clipping overlays (J)");
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    "Hold both clipping overlays",
                )
            });
            let holding = response.is_pointer_button_down_on()
                || (response.has_focus() && ui.input(|input| input.key_down(egui::Key::Space)));
            if holding != self.holding {
                self.holding = holding;
                ui.ctx().request_repaint();
            }
        });
        let (rect, chart) = ui.allocate_exact_size(
            vec2(ui.available_width(), ui.available_height().max(1.0)),
            egui::Sense::hover(),
        );
        chart.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Image,
                true,
                match self.view {
                    View::Luma => "Luma histogram",
                    View::Rgb => "RGB histogram",
                    View::Waveform => "Luma waveform",
                },
            )
        });
        self.chart(&ui, rect);
        if let Some(summary) = summary {
            draw_clip_indicators(&ui, rect, summary);
        }
    }

    fn chart(&mut self, ui: &Ui, rect: Rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 5.0, Color32::from_gray(20));
        let Some(image) = self.image.as_ref() else {
            return;
        };
        if self.view == View::Waveform {
            let texture = self.waveform.get_or_insert_with(|| {
                const COLS: usize = 384;
                const LINES: usize = 128;
                let density = rpe_core::render::luma_waveform(
                    image.width,
                    image.height,
                    &image.rgba,
                    COLS,
                    LINES,
                );
                let pixels = density
                    .into_iter()
                    .enumerate()
                    .map(|(i, strength)| {
                        if strength > 0.0 {
                            Color32::from_rgb(
                                (45. + 158. * strength) as u8,
                                (85. + 170. * strength) as u8,
                                (82. + 156. * strength) as u8,
                            )
                        } else if [LINES / 4, LINES / 2, 3 * LINES / 4].contains(&(i / COLS)) {
                            Color32::from_gray(130).gamma_multiply(0.2)
                        } else {
                            Color32::TRANSPARENT
                        }
                    })
                    .collect();
                ui.ctx().load_texture(
                    "Luma waveform",
                    egui::ColorImage::new([COLS, LINES], pixels),
                    egui::TextureOptions::LINEAR,
                )
            });
            painter.image(
                texture.id(),
                rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            return;
        }
        let hist = self.histogram.get_or_insert_with(|| image.histogram(256));
        let bars = |bins: &[u32], peak: u32, color: Color32| {
            if peak == 0 {
                return;
            }
            let width = rect.width() / bins.len() as f32;
            for (index, count) in bins.iter().enumerate().filter(|(_, n)| **n > 0) {
                let height = rect.height() * (*count as f32 / peak as f32);
                let x = rect.left() + index as f32 * width;
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(x, rect.bottom() - height),
                        pos2(x + width, rect.bottom()),
                    ),
                    0.0,
                    color,
                );
            }
        };
        if self.view == View::Luma {
            bars(&hist.luma, hist.luma_peak(), Color32::WHITE);
        } else {
            let peak = hist.rgb_peak();
            bars(
                &hist.r,
                peak,
                Color32::from_rgba_unmultiplied(255, 70, 70, 150),
            );
            bars(
                &hist.g,
                peak,
                Color32::from_rgba_unmultiplied(70, 230, 70, 150),
            );
            bars(
                &hist.b,
                peak,
                Color32::from_rgba_unmultiplied(80, 130, 255, 150),
            );
        }
    }
}

fn indicator(channels: u8) -> Color32 {
    if channels == 0 {
        return Color32::from_gray(90);
    }
    Color32::from_rgb(
        if channels & 4 != 0 { 255 } else { 40 },
        if channels & 2 != 0 { 255 } else { 40 },
        if channels & 1 != 0 { 255 } else { 40 },
    )
}

fn draw_clip_indicators(ui: &Ui, rect: Rect, summary: rpe_core::ClipSummary) {
    let painter = ui.painter_at(rect);
    let s = 12.0f32.min(rect.height()).min(rect.width());
    let low = rect.left_bottom();
    let high = rect.right_top();
    for (origin, offset, channels) in [
        (low, vec2(s, -s), summary.low_channels),
        (high, vec2(-s, s), summary.high_channels),
    ] {
        painter.add(egui::Shape::convex_polygon(
            vec![
                origin,
                origin + vec2(offset.x, 0.0),
                origin + vec2(0.0, offset.y),
            ],
            indicator(channels),
            egui::Stroke::NONE,
        ));
    }
}

#[cfg(test)]
#[path = "scopes_tests.rs"]
mod tests;
