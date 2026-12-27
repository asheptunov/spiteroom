//! V2 Color NR must distinguish fine hue boundaries from broad color mottling.
use rpe_core::Renderer;
use rpe_core::{
    color, CpuRenderer, DecodedRaw, DevelopSettings, ProcessVersion, Profile, RenderParams, Sharpen,
};

const W: usize = 288;
const H: usize = 96;

fn scene(tint: impl Fn(usize) -> i32) -> DecodedRaw {
    let samples = (0..W * H)
        .map(|i| {
            let x = i % W;
            let y = i / W;
            let color = match (x % 2, y % 2) {
                (0, 0) => tint(x),
                (1, 1) => -tint(x),
                _ => 0,
            };
            (1600 + color) as u16
        })
        .collect();
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Color","orientation":"Normal","width":W,"height":H,
        "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4095,
        "black_levels":([0.;4]),"wb_coeffs":([1.;4]),
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    DecodedRaw {
        width: W,
        height: H,
        metadata,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn settings(detail: f32, smoothness: f32) -> DevelopSettings {
    DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        profile: Profile::Linear,
        color_nr: 25.,
        color_detail: detail,
        color_smoothness: smoothness,
        sharpen: Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn color_defaults_preserve_old_json_and_v1_rejects_new_controls() {
    let mut s = DevelopSettings::default();
    for key in ["color_detail", "color_smoothness"] {
        assert!(!s.set_slider(key, 85.));
        assert!(!s.to_json().unwrap().contains(key));
    }
    s.upgrade_process();
    let old = s.to_json().unwrap();
    let restored = DevelopSettings::from_json(&old).unwrap();
    assert_eq!(
        (restored.color_detail, restored.color_smoothness),
        (50., 50.)
    );
    assert!(s.set_slider("color_detail", 85.));
    assert!(s.set_slider("color_smoothness", 18.));
    assert_eq!(
        s,
        DevelopSettings::from_json(&s.to_json().unwrap()).unwrap()
    );
}

// Spot lights have a brightness signal as well as a color signal. An isolated
// chroma error on an otherwise smooth surface has only the latter. Include
// warm skin-like midtones with changing brightness and sensor noise.
const LIGHTS: [(usize, usize, usize); 4] = [(37, 37, 0), (84, 38, 2), (130, 57, 0), (167, 54, 2)];

fn lights_and_ramp() -> DecodedRaw {
    let mut raw = scene(|_| 0);
    let mut state = 490u32;
    for (idx, p) in raw.samples.iter_mut().enumerate() {
        let (x, y) = (idx % W, idx / W);
        let c = (x & 1) + (y & 1);
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let noise = (state as f32 / u32::MAX as f32 - 0.5) * 230.;
        let mut v = if x >= W * 2 / 3 {
            [2250., 1330., 910.][c] + y as f32 * 4. + noise
        } else {
            180.
        };
        for (sx, sy, ch) in LIGHTS {
            let d = (x as f32 - sx as f32).powi(2) + (y as f32 - sy as f32).powi(2);
            v += (-d / 9.).exp() * if c == ch { 3400. } else { 1550. };
        }
        *p = v.round() as u16;
    }
    raw
}

#[test]
fn point_lights_and_warm_gradients_survive_color_filtering() {
    let raw = lights_and_ramp();
    let cpu = CpuRenderer::default();
    let mut settings = settings(50., 50.);
    settings.mark_color_nr_edit();
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &settings, None)
        .unwrap();
    for sharpen in [0., 40.] {
        settings.sharpen.amount = sharpen;
        let [base, normal, strong, old] = [(0., true), (25., true), (100., true), (100., false)]
            .map(|(amount, points)| {
                settings.preserve_point_colors = points;
                settings.color_nr = amount;
                let img = cpu.render_working(&head, &raw, &settings, None).unwrap();
                let pixel = |x: usize, y: usize| {
                    let start = 4 * (y * W + x);
                    [0, 1, 2].map(|i| img.rgba[start + i] as f64)
                };
                let energy = LIGHTS.map(|(sx, sy, ch)| {
                    let mut tint = 0.;
                    let mut peak = 0.0f64;
                    for y in sy - 2..=sy + 2 {
                        for x in sx - 2..=sx + 2 {
                            let rgb = pixel(x, y);
                            tint += rgb[ch] - rgb[2 - ch];
                            peak = peak.max(rgb[1]);
                        }
                    }
                    [tint / 25., peak]
                });
                let mut mean = 0.;
                let mut diff = 0.;
                let mut count = 0.;
                for y in 14..H - 14 {
                    for x in 216..W - 16 {
                        let tint = |x| {
                            let [r, _, b] = pixel(x, y);
                            r - b
                        };
                        mean += tint(x);
                        diff += (tint(x) - tint(x + 3)).powi(2);
                        count += 1.;
                    }
                }
                (energy, mean / count, (diff / count).sqrt())
            });
        assert!(
            old.0[3][0] < 0.,
            "prior V2 blue light must replay its warm cast"
        );
        for (energy, tint, rms) in [normal, strong] {
            for ([color, peak], [before, brightness]) in energy.into_iter().zip(base.0) {
                assert!(
                    before > 40. && (color - before).abs() < before * 0.1,
                    "{energy:?}"
                );
                assert!((peak - brightness).abs() <= 3.);
            }
            assert!((tint - base.1).abs() < 1.);
            assert!(rms < 0.6 * base.2);
        }
    }
}

#[test]
fn lights_keep_their_hue_across_preview_levels_and_native_crops() {
    let raw = lights_and_ramp();
    let mut edit = settings(50., 50.);
    edit.mark_color_nr_edit();
    let cpu = CpuRenderer::default();
    for downsample in 1..=6 {
        let head = cpu
            .working_image_for_settings(
                &raw,
                &RenderParams {
                    downsample,
                    region: None,
                },
                &edit,
                None,
            )
            .unwrap();
        let [base, normal, strong] = [0., 25., 100.].map(|amount| {
            edit.color_nr = amount;
            let img = cpu.render_working(&head, &raw, &edit, None).unwrap();
            LIGHTS.map(|(sx, sy, c)| {
                let mut peak = i32::MIN;
                for x in sx / downsample - 1..=sx / downsample + 1 {
                    for y in sy / downsample - 1..=sy / downsample + 1 {
                        let i = 4 * (y * img.width + x);
                        peak = peak.max(img.rgba[i + c] as i32 - img.rgba[i + 2 - c] as i32);
                    }
                }
                peak
            })
        });
        for filtered in [normal, strong] {
            for (before, after) in base.into_iter().zip(filtered) {
                assert!(
                    before >= 35 && (before - after).abs() <= 5,
                    "1/{downsample}: {filtered:?}"
                );
            }
        }
    }
    let full = cpu
        .render(&raw, &edit, &RenderParams::full())
        .unwrap()
        .image;
    let crop = cpu
        .render(&raw, &edit, &RenderParams::for_region(155, 39, 32, 32))
        .unwrap()
        .image;
    for y in 0..32 {
        let i = 4 * ((y + 39) * W + 155);
        assert_eq!(&crop.rgba[128 * y..128 * (y + 1)], &full.rgba[i..i + 128]);
    }
}

#[test]
fn neutral_lights_do_not_acquire_a_cast_at_different_mosaic_phases() {
    let mut raw = scene(|_| 0);
    let lights = [(40, 40), (85, 40), (128, 41), (169, 41)];
    for (idx, p) in raw.samples.iter_mut().enumerate() {
        let (x, y) = (idx % W, idx / W);
        let mut v = 180.;
        for (sx, sy) in lights {
            let d = (x as f32 - sx as f32).powi(2) + (y as f32 - sy as f32).powi(2);
            v += 3200. * (-d / 9.).exp();
        }
        *p = v.round() as u16;
    }
    let cpu = CpuRenderer::default();
    let mut edit = settings(50., 50.);
    edit.mark_color_nr_edit();
    edit.color_nr = 100.;
    let img = cpu
        .render(&raw, &edit, &RenderParams::full())
        .unwrap()
        .image;
    for (sx, sy) in lights {
        let mut peak = 0;
        for y in sy - 2..=sy + 2 {
            for x in sx - 2..=sx + 2 {
                let i = 4 * (y * W + x);
                peak = peak.max(img.rgba[i].abs_diff(img.rgba[i + 2]));
            }
        }
        assert!(peak <= 5, "red-blue cast at ({sx}, {sy}) reached {peak}");
    }
}

#[test]
fn fine_color_borders_and_broad_tints_respond_separately() {
    let cpu = CpuRenderer::default();
    let stripes = scene(|x| if (x / 12) & 1 == 0 { 180 } else { -180 });
    let patches = scene(|x| if (x / 24) & 1 == 0 { 50 } else { -50 });
    for downsample in [1, 2, 3, 4, 6] {
        let measure = |raw: &DecodedRaw, detail: bool| {
            let head = cpu
                .working_image(
                    raw,
                    &RenderParams {
                        downsample,
                        region: None,
                    },
                    None,
                )
                .unwrap();
            [0., 50., 100.].map(|value| {
                let s = if detail {
                    settings(value, 50.)
                } else {
                    settings(50., value)
                };
                let image = cpu.render_working(&head, raw, &s, None).unwrap();
                let mut total = 0.;
                for x in 48 / downsample..240 / downsample {
                    let i = (image.height / 2 * image.width + x) * 4;
                    total += image.rgba[i].abs_diff(image.rgba[i + 2]) as f32;
                }
                total * downsample as f32 / 192.
            })
        };
        let fine = measure(&stripes, true);
        let broad = measure(&patches, false);
        println!("1/{downsample} detail {fine:?}, smoothness {broad:?}");
        assert!(fine[2] > fine[0] + 1.);
        assert!(broad[0] > broad[2] + 1.);
    }
}

#[test]
fn maximum_preview_smoothing_preserves_a_strong_equal_luma_boundary() {
    let raw = scene(|x| if x < 144 { 920 } else { -920 });
    let cpu = CpuRenderer::default();
    for downsample in [2, 3, 4, 6] {
        let head = cpu
            .working_image(
                &raw,
                &RenderParams {
                    downsample,
                    region: None,
                },
                None,
            )
            .unwrap();
        let baseline = cpu
            .render_working(
                &head,
                &raw,
                &DevelopSettings {
                    color_nr: 0.,
                    ..settings(50., 50.)
                },
                None,
            )
            .unwrap();
        for detail in [0., 50., 100.] {
            let tuned = DevelopSettings {
                color_nr: 100.,
                ..settings(detail, 100.)
            };
            let image = cpu.render_working(&head, &raw, &tuned, None).unwrap();
            assert_eq!(image, baseline);
        }
    }
}

#[test]
fn tuning_is_scoped_to_v2_color_and_ignores_nonfinite_amounts() {
    let raw = scene(|x| if x < 144 { 180 } else { -180 });
    let cpu = CpuRenderer::default();
    for downsample in [1, 2, 5] {
        let head = cpu
            .working_image(
                &raw,
                &RenderParams {
                    downsample,
                    region: None,
                },
                None,
            )
            .unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let mut tuned = settings(100., 100.);
        assert_eq!(render(&tuned), render(&settings(130., 110.)));
        assert_eq!(
            render(&settings(50., 50.)),
            render(&settings(f32::NAN, f32::INFINITY))
        );
        let confirm = |s: &DevelopSettings| {
            let base = DevelopSettings {
                color_detail: 50.,
                color_smoothness: 50.,
                ..s.clone()
            };
            assert_eq!(render(s), render(&base));
        };
        tuned.process_version = ProcessVersion::V1;
        confirm(&tuned);
        tuned.process_version = ProcessVersion::V2;
        tuned.v2_minor = rpe_core::V2Minor::LATEST;
        tuned.ai_denoise.enabled = true;
        confirm(&tuned);
        tuned.ai_denoise.enabled = false;
        tuned.color_nr = 0.;
        tuned.luma_nr = 85.;
        confirm(&tuned);
    }
}
