//! Independent scopes over the last accepted develop preview.
use super::*;
use egui::{vec2, Color32, ColorImage, Id, TextureHandle, TextureOptions, Ui};

const WIDTH: usize = 354;
const HEIGHT: usize = 42;
const SAMPLES: usize = 128;

pub(crate) fn show(ui: &mut Ui, app: &mut RpeApp) {
    let height = (HEIGHT as f32 + (ui.available_width() - 320.).max(0.) * 0.33)
        .min((ui.ctx().content_rect().height() * 0.4).max(HEIGHT as f32));
    let key = Id::new("scope waveform");
    let mut wave = ui.data(|d| d.get_temp::<bool>(key).unwrap_or(false));
    ui.spacing_mut().item_spacing = vec2(4., 4.);
    ui.spacing_mut().interact_size.y = 32.;
    ui.spacing_mut().button_padding = vec2(8., 3.);
    let current = (!wave).then(|| app.preview_state.hist_view());
    if let Some(selected) = v2::segment(
        ui,
        key.with("view"),
        current,
        &[
            (Some(HistogramView::Luma), "Luma"),
            (Some(HistogramView::Rgb), "RGB"),
            (None, "Waveform"),
        ],
    ) {
        wave = selected.is_none();
        if let Some(mode) = selected {
            *app.preview_state.hist_view_mut() = mode;
        }
    }
    ui.data_mut(|d| d.insert_temp(key, wave));
    let Some(id) = app.session.active_id() else {
        return;
    };
    let Some(asset) = app.asset(id) else { return };
    let version = app.develop.working_version.unwrap_or(-1);
    let preview = app.preview_state.preview();
    if wave {
        if let (Some((w, h, bytes)), Some(texture)) = (
            preview.rgba_for(id, version, &asset.path),
            preview.texture_for(id, version, &asset.path),
        ) {
            let identity = (
                texture.id(),
                preview.shown_generation(),
                crate::v2::light(ui.ctx()),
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
                                let mut img = sample(w, h, bytes);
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
            app.preview_state.hist_view(),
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
    identity: (egui::TextureId, u64, bool),
    texture: TextureHandle,
}

// Fixed upper bound of 45,312 samples, regardless of preview dimensions.
// Reuse the resulting single texture until the next proxy or refinement.
fn sample(width: usize, height: usize, rgba: &[u8]) -> ColorImage {
    let mut counts = vec![0u8; WIDTH * HEIGHT];
    let rows = height.min(SAMPLES);
    if width > 0 && height > 0 && width <= rgba.len() / 4 / height {
        for row in 0..rows {
            let y = (2 * row + 1) * height / (2 * rows);
            for x in 0..WIDTH {
                let col = (2 * x + 1) * width / (2 * WIDTH);
                let offset = 4 * (y * width + col);
                let px = &rgba[offset..offset + 3];
                // Display-referred Rec.709, matching RenderedImage's histogram.
                let luma = 0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32;
                let bin = (HEIGHT - 1) - (luma * (HEIGHT - 1) as f32 / 255.).round() as usize;
                counts[bin * WIDTH + x] += 1;
            }
        }
    }
    let mut image = ColorImage::filled([WIDTH, HEIGHT], Color32::TRANSPARENT);
    for (i, n) in counts.into_iter().enumerate() {
        if n > 0 {
            let strength = (n as f32 * 12. / rows as f32).sqrt().min(1.);
            image.pixels[i] = Color32::from_rgb(
                (45. + 158. * strength) as u8,
                (85. + 170. * strength) as u8,
                (82. + 156. * strength) as u8,
            );
        } else if [HEIGHT / 4, HEIGHT / 2, 3 * HEIGHT / 4].contains(&(i / WIDTH)) {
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
        let image = sample(2, 1, &[0, 0, 0, 255, 255, 255, 255, 255]);
        let on = |x: usize, y: usize| image.pixels[y * WIDTH + x].g() > 100;
        assert!(on(0, HEIGHT - 1));
        assert!(on(WIDTH - 1, 0));
        assert!(!on(0, 0));
        assert!(!on(WIDTH - 1, HEIGHT - 1));
        assert_eq!(sample(1, 500, &[255; 2000]).pixels[0].g(), 255);
    }

    #[test]
    fn waveform_switches_back_to_a_histogram() {
        let mut h = Harness::new_ui_state(show, crate::smoke_helpers::app_in_develop().0);
        h.set_size(vec2(354., 78.));
        h.run_steps(15);
        for (label, wave) in [
            ("Waveform", true),
            ("RGB", false),
            ("Waveform", true),
            ("Luma", false),
        ] {
            h.get_by_label(label).click();
            h.run_steps(15);
            assert_eq!(
                h.ctx
                    .data(|d| d.get_temp::<bool>(Id::new("scope waveform"))),
                Some(wave)
            );
        }
    }
}
