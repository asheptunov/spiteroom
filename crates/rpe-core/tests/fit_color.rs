//! Color radius changes in reduced previews and mask Noise (#508).
use rpe_core::{
    color, test_support::XTRANS, CpuRenderer, DecodedRaw, DevelopSettings, Mask, MaskGeometry,
    RenderParams, RenderedImage,
};

fn chart(pattern: &str) -> DecodedRaw {
    // Bright stripes and tinted midtones beside a neutral foreground.
    let (width, height) = (288, 96);
    let n = if pattern.len() == 4 { 2 } else { 6 };
    let metadata = serde_json::from_value(serde_json::json!({
       "make":"Synthetic","model":"Fit","orientation":"Normal","width":width,"height":height,
       "cfa_pattern":pattern,"bits_per_sample":14,"white_level":16383,"iso":8000,
       "black_levels":vec![512.;n*n],"wb_coeffs":[1.,1.,1.,1.],
       "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let samples = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let d = x as f32 - 144. + 0.1 * (y as f32 - 48.) + 1.33;
            let signal = if d < 0. {
                0.022
            } else if (d as usize / 12).is_multiple_of(3) {
                0.63
            } else {
                match pattern.as_bytes()[(y % n) * n + x % n] {
                    b'R' => 0.063,
                    b'G' => 0.083,
                    _ => 0.103,
                }
            };
            let seed = (i as u32).wrapping_mul(1_664_525).wrapping_add(321);
            let noise = ((seed ^ (seed >> 13)).wrapping_mul(2_246_822_519) >> 24) as f32;
            (512. + 15871. * (signal + 0.008 * (noise - 127.5) / 127.5)).round() as u16
        })
        .collect();
    DecodedRaw {
        width,
        height,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
        samples,
    }
}

fn peak(a: &RenderedImage, b: &RenderedImage) -> u8 {
    a.rgba
        .iter()
        .zip(&b.rgba)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap()
}

#[test]
fn fractional_color_changes_are_continuous_across_cached_fit_levels() {
    let cpu = CpuRenderer::default();
    for (pattern, downsample) in [(XTRANS, 2), ("RGGB", 3)] {
        let raw = chart(pattern);
        let mut s = DevelopSettings::default();
        s.upgrade_process();
        s.sharpen.amount = 0.;
        s.luma_nr = 80.;
        let params = RenderParams {
            downsample,
            region: None,
        };
        let head = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        for smoothness in [0., 50., 100.] {
            s.color_smoothness = smoothness;
            for amount in [0., 25., 50., 100.] {
                s.color_nr = amount;
                s.smooth_color_steps = false;
                let previous = render(&s);
                s.smooth_color_steps = true;
                assert!(previous == render(&s));
            }
            for (lo, hi) in [(29.165, 29.168), (37.499, 37.501), (54.165, 54.168)] {
                s.color_nr = lo;
                let before = render(&s);
                s.color_nr = hi;
                let after = render(&s);
                let change = peak(&before, &after);
                assert!(
                    change <= 1,
                    "1/{downsample} Color {lo} to {hi} Smoothness {smoothness} peak {change}"
                );
                assert!(after == cpu.render_working(&head.clone(), &raw, &s, None).unwrap());
            }
        }
    }
}

#[test]
fn local_noise_and_global_color_use_the_same_fractional_radius() {
    let raw = chart(XTRANS);
    let cpu = CpuRenderer::default();
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.sharpen.amount = 0.;
    s.color_nr = 29.168;
    s.luma_nr = s.color_nr;
    s.smooth_color_steps = true;
    let params = RenderParams {
        downsample: 2,
        region: None,
    };
    let head = cpu
        .working_image_for_settings(&raw, &params, &s, None)
        .unwrap();
    let mut local = s.clone();
    local.color_nr = 0.;
    local.luma_nr = 0.;
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    mask.adjustments.noise = s.color_nr;
    local.masks.push(mask);
    let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
    let expected = render(&s);
    assert!(expected == render(&local));
    local.smooth_color_steps = false;
    assert!(expected != render(&local));
    s.smooth_color_steps = false;
    assert!(render(&s) == render(&local));
}

// A separate Noise-only mask with a matching opacity is the reference.
// The exposure and saturation on the original mask must retain full strength.
#[test]
fn gradual_local_noise_matches_an_independent_opacity_blend() {
    use rpe_core::{render::viewport, Renderer};
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = chart(pattern);
        let mut s = DevelopSettings::default();
        s.upgrade_process();
        s.color_nr = 25.;
        s.luma_nr = 80.;
        s.sharpen.amount = 0.;
        let mut earlier = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.7, 0.],
            end: [0.2, 1.],
        });
        earlier.adjustments.noise = 18.;
        s.masks.push(earlier);
        let mut m = Mask::from_geometry(MaskGeometry::Linear {
            start: [0.3, 0.],
            end: [0.62, 0.],
        });
        m.adjustments.exposure = 0.75;
        m.adjustments.saturation = -42.;
        m.opacity = 0.75;
        s.masks.push(m);
        let saved = s.to_json().unwrap();
        assert!(!saved.contains("blend_noise"));
        let mut blended = DevelopSettings::from_json(&saved).unwrap();
        blended.masks[1].adjustments.blend_noise = true;
        for ds in [1, 3] {
            let params = RenderParams {
                downsample: ds,
                region: None,
            };
            let render = |s: &DevelopSettings| cpu.render(&raw, s, &params).unwrap().image;
            let base = render(&s);
            for amount in [0., 0.001, 1., 37.5, 100.] {
                blended.masks[1].adjustments.noise = amount;
                let mut split = s.clone();
                let mut noise = split.masks[1].clone();
                noise.adjustments = Default::default();
                noise.adjustments.noise = 100.;
                noise.opacity *= amount / 100.;
                split.masks.push(noise);
                let out = render(&blended);
                assert!(out == render(&split), "{pattern} {ds} {amount}");
                if amount == 0. {
                    assert!(out == base);
                }
                if amount == 0.001 {
                    assert!(peak(&base, &out) <= 1);
                }
                if amount == 37.5 && ds == 1 {
                    assert!(out != base);
                    let win = (101, 31, 77, 45);
                    let p = viewport::params(&raw, &blended, win).unwrap();
                    let head = cpu
                        .working_image_for_settings(&raw, &p, &blended, None)
                        .unwrap();
                    let patch = viewport::render_checked(&cpu, &head, &raw, &blended, win, None)
                        .unwrap()
                        .unwrap();
                    for y in 0..win.3 {
                        let start = 4 * ((win.1 + y) * out.width + win.0);
                        let stride = 4 * win.2;
                        assert_eq!(
                            &patch.rgba[y * stride..(y + 1) * stride],
                            &out.rgba[start..start + stride]
                        );
                    }
                }
                if amount == 100. {
                    let mut full = blended.clone();
                    full.masks[1].adjustments.blend_noise = false;
                    assert!(out == render(&full));
                }
            }
            let replay = DevelopSettings::from_json(&blended.to_json().unwrap()).unwrap();
            assert_eq!(replay, blended);
        }
    }
}

#[test]
fn gradual_noise_only_applies_to_current_manual_processing() {
    let raw = chart("RGGB");
    let cpu = CpuRenderer::default();
    let mut s = DevelopSettings::default();
    let mut m = Mask::from_geometry(MaskGeometry::Linear {
        start: [0., 0.],
        end: [0.5, 0.],
    });
    m.adjustments.blend_noise = true;
    assert!(m.adjustments.is_identity());
    m.adjustments.noise = 1.;
    s.masks.push(m);
    let render = |s: &DevelopSettings| {
        cpu.render_working(
            &cpu.working_image_for_settings(&raw, &RenderParams::full(), s, None)
                .unwrap(),
            &raw,
            s,
            None,
        )
        .unwrap()
    };
    for version in 0..4 {
        if version == 1 {
            s.upgrade_process();
            s.noise_before_local = false;
        }
        if version == 2 {
            s.noise_before_local = true;
        }
        if version == 3 {
            s.ai_denoise.enabled = true;
        }
        let mut absolute = s.clone();
        absolute.masks[0].adjustments.blend_noise = false;
        assert_eq!(render(&s) == render(&absolute), version != 2);
        if version == 3 {
            let mut none = s.clone();
            none.masks.clear();
            assert!(render(&s) == render(&none));
        }
    }
}
