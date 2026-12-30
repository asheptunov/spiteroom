//! Independent scopes over the last accepted develop preview.
use super::*;
use egui::{vec2, Color32, ColorImage, Id, TextureHandle, TextureOptions, Ui};

#[cfg(test)]
const WIDTH: usize = 354;
const HEIGHT: usize = 42;
const SAMPLES: usize = 128;

#[derive(Clone, Copy)]
struct Views {
    on: [bool; 3],
    order: [usize; 3],
    across: bool,
}
pub(crate) fn show(ui: &mut Ui, app: &mut RpeApp) {
    let key = Id::new("scopes layout");
    let mut views = ui.data(|d| d.get_temp::<Views>(key)).unwrap_or(Views {
        on: [
            app.preview_state.hist_view() == HistogramView::Luma,
            app.preview_state.hist_view() == HistogramView::Rgb,
            false,
        ],
        order: [0, 1, 2],
        across: false,
    });
    ui.spacing_mut().item_spacing = vec2(4., 4.);
    ui.spacing_mut().interact_size.y = 32.;
    ui.spacing_mut().button_padding = vec2(7., 3.);
    let labels = ["Luma", "RGB", "Waveform"];
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - 286.) * 0.5).max(0.));
        for (i, label) in labels.iter().enumerate() {
            if ui.selectable_label(views.on[i], *label).clicked() {
                views.on[i] = !views.on[i];
                if i < 2 {
                    app.preview_state.hist_view_mut().clone_from(&if i == 0 {
                        HistogramView::Luma
                    } else {
                        HistogramView::Rgb
                    });
                }
            }
        }
        let enabled = views.on.iter().filter(|&&on| on).count() > 1;
        if ui
            .add_enabled_ui(enabled, |ui| {
                v2::icon(
                    ui,
                    if views.across {
                        "Stack scopes"
                    } else {
                        "Show scopes side by side"
                    },
                    if views.across { "rows" } else { "columns" },
                )
            })
            .inner
            .on_disabled_hover_text("Select at least two scopes to change their layout")
            .clicked()
        {
            views.across = !views.across;
        }
    });
    let list: Vec<_> = views.order.into_iter().filter(|&i| views.on[i]).collect();
    let n = list.len();
    let height = (HEIGHT as f32 + (ui.available_width() - 320.).max(0.) * 0.33).min(
        (ui.ctx().content_rect().height() * 0.7 / if views.across { 1. } else { n.max(1) as f32 }
            - 25.)
            .max(42.),
    );
    let mut swap = None;
    let panel = ui.id();
    let mut draw = |ui: &mut Ui, i: usize| {
        // push_id salts the auto ID with the current slot. Anchor the
        // entire subtree to the scope when its row or column changes.
        ui.scope_builder(egui::UiBuilder::new().id(panel.with(("scope", i))), |ui| {
            if n > 1 {
                // Give the draggable handle its own accessible name. The
                // matching toggle already uses the short label.
                let font = egui::TextStyle::Body.resolve(ui.style());
                let ink = ui.visuals().text_color();
                let text = ui.painter().layout_no_wrap(labels[i].into(), font, ink);
                let (slot, r) = ui.allocate_exact_size(
                    vec2(ui.available_width(), text.size().y),
                    egui::Sense::drag(),
                );
                ui.painter_at(slot).galley(slot.left_top(), text, ink);
                r.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Label,
                        ui.is_enabled(),
                        format!("Move {} scope", labels[i]),
                    )
                });
                let r = r
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text("Drag the label to another scope to swap positions");
                if r.drag_started() {
                    r.dnd_set_drag_payload(i);
                }
            }
            chart(ui, app, i, height);
        })
        .response
        .dnd_release_payload::<usize>()
        .into_iter()
        .for_each(|from| swap = Some((*from, i)));
    };
    if n == 0 {
        crate::v2::note(ui, "Select a scope to display.");
    } else if views.across && n > 1 {
        ui.columns(n, |cols| {
            for (&i, col) in list.iter().zip(cols) {
                draw(col, i);
            }
        });
    } else {
        for &i in &list {
            draw(ui, i);
        }
    }
    if let Some((a, b)) = swap {
        if let (Some(x), Some(y)) = (
            views.order.iter().position(|&i| i == a),
            views.order.iter().position(|&i| i == b),
        ) {
            views.order.swap(x, y);
        }
    }
    ui.data_mut(|d| d.insert_temp(key, views));
}
fn chart(ui: &mut Ui, app: &mut RpeApp, index: usize, height: f32) {
    let key = Id::new("scope waveform");
    let Some(id) = app.session.active_id() else {
        return;
    };
    let Some(asset) = app.asset(id) else { return };
    let version = app.develop.working_version.unwrap_or(-1);
    let preview = app.preview_state.preview();
    if index == 2 {
        if let (Some((w, h, bytes)), Some(texture)) = (
            preview.rgba_for(id, version, &asset.path),
            preview.texture_for(id, version, &asset.path),
        ) {
            let identity = (
                texture.id(),
                preview.shown_generation(),
                crate::v2::light(ui.ctx()),
                ((ui.available_width() * ui.ctx().pixels_per_point() / 64.).ceil() as usize)
                    .clamp(2, 24)
                    * 64,
                ((height * ui.ctx().pixels_per_point() / 16.).ceil() as usize).clamp(3, 32) * 16,
            );
            let cache_key = key.with("texture");
            let image = ui
                .data(|d| d.get_temp::<Wave>(cache_key))
                .filter(|wave| wave.identity == identity)
                .unwrap_or_else(|| {
                    let wave = Wave {
                        identity,
                        texture: ui.ctx().load_texture(
                            "Luma waveform",
                            {
                                let mut img = sample(w, h, bytes, identity.3, identity.4);
                                if identity.2 {
                                    for c in &mut img.pixels {
                                        if c.a() == 255 {
                                            *c = Color32::from_rgb(
                                                10,
                                                130u8.saturating_sub(c.g() / 3),
                                                110,
                                            );
                                        }
                                    }
                                }
                                img
                            },
                            TextureOptions::LINEAR,
                        ),
                    };
                    ui.data_mut(|d| d.insert_temp(cache_key, wave.clone()));
                    wave
                });
            ui.add(
                egui::Image::new(&image.texture)
                    .maintain_aspect_ratio(false)
                    .fit_to_exact_size(vec2(ui.available_width(), height))
                    .alt_text("Luma waveform"),
            );
            return;
        }
    } else if let Some(hist) = preview.histogram(id, version, &asset.path) {
        if let Some(end) = widgets_thumbs::draw_histogram_strip(
            ui,
            hist,
            if index == 0 {
                HistogramView::Luma
            } else {
                HistogramView::Rgb
            },
            widgets_thumbs::clip_summary(hist),
            height,
        ) {
            match end {
                ClipEnd::Low => app.preview_state.clip_mut().toggle_sticky_low(),
                ClipEnd::High => app.preview_state.clip_mut().toggle_sticky_high(),
            }
        }
        return;
    }
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4., Color32::TRANSPARENT);
}

#[derive(Clone)]
struct Wave {
    identity: (egui::TextureId, u64, bool, usize, usize),
    texture: TextureHandle,
}

// Quantize texture sizes and cap sample count during live resizing.
// Reuse the resulting single texture until the next proxy or refinement.
fn sample(width: usize, height: usize, rgba: &[u8], cols: usize, lines: usize) -> ColorImage {
    let mut counts = vec![0u16; cols * lines];
    let rows = height.min((lines * 2).clamp(SAMPLES, 512));
    if width > 0 && height > 0 && width <= rgba.len() / 4 / height {
        for row in 0..rows {
            let y = (2 * row + 1) * height / (2 * rows);
            for x in 0..cols {
                let col = (2 * x + 1) * width / (2 * cols);
                let offset = 4 * (y * width + col);
                let px = &rgba[offset..offset + 3];
                // Display-referred Rec.709, matching RenderedImage's histogram.
                let luma = 0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32;
                let bin = (lines - 1) - (luma * (lines - 1) as f32 / 255.).round() as usize;
                counts[bin * cols + x] += 1;
            }
        }
    }
    let mut image = ColorImage::filled([cols, lines], Color32::TRANSPARENT);
    for (i, n) in counts.into_iter().enumerate() {
        if n > 0 {
            let strength = (n as f32 * 12. / rows as f32).sqrt().min(1.);
            image.pixels[i] = Color32::from_rgb(
                (45. + 158. * strength) as u8,
                (85. + 170. * strength) as u8,
                (82. + 156. * strength) as u8,
            );
        } else if [lines / 4, lines / 2, 3 * lines / 4].contains(&(i / cols)) {
            image.pixels[i] = Color32::from_gray(130).gamma_multiply(0.2);
        }
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};
    #[test]
    fn waveform_keeps_horizontal_position_and_inverts_brightness() {
        let image = sample(2, 1, &[0, 0, 0, 255, 255, 255, 255, 255], WIDTH, HEIGHT);
        let on = |x: usize, y: usize| image.pixels[y * WIDTH + x].g() > 100;
        assert!(on(0, HEIGHT - 1));
        assert!(on(WIDTH - 1, 0));
        assert!(!on(0, 0));
        assert!(!on(WIDTH - 1, HEIGHT - 1));
        assert_eq!(
            sample(1, 500, &[255; 2000], WIDTH, HEIGHT).pixels[0].g(),
            255
        );
    }

    #[test]
    fn layout_rotation_requires_multiple_scopes() {
        let mut h = Harness::new_ui_state(show, crate::smoke_helpers::app_in_develop().0);
        h.set_size(vec2(360., 280.));
        h.run_steps(5);
        let split = "Show scopes side by side";
        h.get_by_label(split).click();
        h.run_steps(4);
        h.get_by_label(split);
        h.get_by_label("Waveform").click();
        h.run_steps(4);
        h.get_by_label(split).click();
        h.run_steps(4);
        h.get_by_label("Stack scopes");
        let drag = h.get_by_label("Move Waveform scope").rect();
        assert!(drag.height() < 30., "{drag:?}");
    }

    #[test]
    fn waveform_switches_back_to_a_histogram() {
        let mut h = Harness::new_ui_state(show, crate::smoke_helpers::app_in_develop().0);
        h.set_size(vec2(354., 78.));
        h.run_steps(15);
        for (label, index) in [("Waveform", 2), ("RGB", 1), ("Luma", 0)] {
            let get = |h: &Harness<'_, RpeApp>| {
                h.ctx
                    .data(|d| d.get_temp::<Views>(Id::new("scopes layout")))
                    .unwrap()
                    .on
            };
            let mut expected = get(&h);
            expected[index] = !expected[index];
            h.get_by_label(label).click();
            h.run_steps(15);
            assert_eq!(get(&h), expected);
        }
    }
}
