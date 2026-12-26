//! Native Color on synthetic brightness edges, independent of any photo.
use super::*;
use rpe_core::{Profile, RenderedImage};

fn chart(pattern: &str, iso: u32, direction: f32, dark: f32, tint: [f32; 2]) -> DecodedRaw {
    let mut raw = mosaic(pattern, |x, y| {
        let f = 0.5 + 0.5 * (direction * distance(x, y) * 0.5).tanh();
        [-1., 0., 1.].map(|c| dark * (1. + c * tint[0]) * (1. - f) + 0.5 * (1. + c * tint[1]) * f)
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw.metadata.iso = Some(iso);
    raw
}

fn distance(x: usize, y: usize) -> f32 {
    (x as f32 - W as f32 / 2.) + (y as f32 - H as f32 / 2.) / 3.
}

fn settings(edge: bool, amount: f32) -> DevelopSettings {
    let mut edit = selected();
    edit.edge_demosaic = edge;
    edit.profile = Profile::Linear;
    edit.color_nr = amount;
    edit.exposure = 2.;
    edit.sharpen.amount = 0.;
    edit
}

fn prior(edit: &DevelopSettings) -> DevelopSettings {
    let mut old = edit.clone();
    old.align_xtrans_color = false;
    let saved = old.to_json().unwrap();
    assert!(!saved.contains("align_xtrans_color"));
    DevelopSettings::from_json(&saved).unwrap()
}

fn cast(image: &RenderedImage, x: usize, y: usize) -> f32 {
    let i = 4 * (y * image.width + x);
    image.rgba[i + 2] as f32 - image.rgba[i] as f32
}

// Absolute B-R error on the dark shoulder of a constant-tint edge, at
// different phases of both the mosaic and the Color grid.
fn error(image: &RenderedImage, direction: f32, tint: f32) -> f32 {
    let mut errors = Vec::new();
    for y in 32..H - 32 {
        for x in 32..W - 32 {
            let d = direction * distance(x, y);
            if (-7. ..=-1.).contains(&d) {
                // Green follows the neutral signal for this chart. Account
                // for the wider brightness footprint of the box head.
                let g = image.rgba[4 * (y * image.width + x) + 1] as f32 / 255.;
                let l = color::srgb_linearize(g);
                let signal = |t| 255. * color::srgb_gamma(l * (1. + t));
                errors.push((cast(image, x, y) - signal(tint) + signal(-tint)).abs());
            }
        }
    }
    errors.sort_by(f32::total_cmp);
    errors[errors.len() * 95 / 100]
}

#[test]
fn color_keeps_a_constant_tint_across_a_step_in_either_direction() {
    let cpu = CpuRenderer::default();
    for (pattern, iso, tint) in [(XTRANS, 100, -0.2), (XTRANS_SHIFTED, 12800, 0.2)] {
        for direction in [-1., 1.] {
            let raw = chart(pattern, iso, direction, 0.02, [tint; 2]);
            for edge in [false, true] {
                let edit = settings(edge, 25.);
                let head = cpu
                    .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
                    .unwrap();
                let measure = |s: &DevelopSettings| {
                    error(
                        &cpu.render_working(&head, &raw, s, None).unwrap(),
                        direction,
                        tint,
                    )
                };
                let zero = measure(&settings(edge, 0.));
                for amount in [25., 60.] {
                    // Current edits lose some of the tint next to a much
                    // brighter area, about as much as without Color.
                    let current = measure(&settings(edge, amount));
                    let context = format!("ISO {iso}, edge {edge}, direction {direction}, Color {amount}, off {zero:.1} -> {current:.1}");
                    println!("{context}");
                    assert!(current < zero + 11. && current < 21., "{context}");
                    let mut edit = settings(edge, amount);
                    edit.smooth_halo_guard = false;
                    // Keep the reference on the original integer filter.
                    // The continuous guard itself can reduce a large cast,
                    // even with alignment deliberately disabled.
                    let mut integer = edit.clone();
                    integer.smooth_color_steps = false;
                    let before = measure(&prior(&integer));
                    let after = measure(&edit).max(measure(&integer));
                    let context = format!("ISO {iso}, edge {edge}, direction {direction}, Color {amount}: {before:.1} -> {after:.1}");
                    println!("{context}");
                    // At a rising edge the old guide reaches too far into
                    // the bright side. On a falling edge, never inflate a
                    // dim guide just to match the brighter pixel.
                    if direction > 0. {
                        assert!(before > 30. && after < 10., "{context}");
                    } else {
                        assert!(after < before, "{context}");
                    }
                }
            }
        }
    }
}

#[test]
fn mask_and_global_color_agree_and_crop_the_same_near_black() {
    let raw = chart(XTRANS, 3200, 1., 0.001, [-0.2, 0.2]);
    let cpu = CpuRenderer::default();
    for edge in [false, true] {
        let mut global = settings(edge, 60.);
        global.luma_nr = 60.;
        let mut local = settings(edge, 0.);
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.noise = 60.;
        local.masks.push(mask);
        let render = |s: &DevelopSettings, p| cpu.render(&raw, s, &p).unwrap().image;
        let full = render(&global, RenderParams::full());
        // Anchor the unaligned reference on the legacy integer filter (same as
        // `color_keeps_a_constant_tint_across_a_step_in_either_direction`),
        // since the `#647` purity-weighted upsampler also cuts the cast even
        // with X-Trans alignment disabled.
        let mut legacy = prior(&global);
        legacy.smooth_color_steps = false;
        let old = render(&legacy, RenderParams::full());
        let peak = |img: &RenderedImage| {
            (32..H - 32)
                .flat_map(|y| {
                    (32..W - 32)
                        .filter(move |&x| (-7. ..=-1.).contains(&distance(x, y)))
                        .map(move |x| cast(img, x, y).abs())
                })
                .fold(0., f32::max)
        };
        println!("near-black edge {edge}, {} -> {}", peak(&old), peak(&full));
        assert!(peak(&full) < peak(&old) * 0.6);
        assert_eq!(full, render(&local, RenderParams::full()));
        let patch = render(&local, RenderParams::for_region(69, 41, 51, 47));
        for (row, pixels) in patch.rgba.chunks_exact(51 * 4).enumerate() {
            let i = ((41 + row) * W + 69) * 4;
            assert_eq!(pixels, &full.rgba[i..i + 51 * 4]);
        }
    }
}

#[test]
fn other_grids_and_color_zero_keep_their_filter() {
    let cpu = CpuRenderer::default();
    for (pattern, downsample, amount) in [(XTRANS, 1, 0.), (XTRANS, 3, 60.), ("RGGB", 1, 60.)] {
        let raw = chart(pattern, 800, 1., 0.02, [-0.4, 0.4]);
        let params = RenderParams {
            downsample,
            region: None,
        };
        let edit = settings(false, amount);
        let render = |s: &DevelopSettings| cpu.render(&raw, s, &params).unwrap().image;
        assert_eq!(render(&edit), render(&prior(&edit)));
    }
}

#[test]
fn a_genuine_color_boundary_at_constant_brightness_is_unchanged() {
    let cpu = CpuRenderer::default();
    let mut raw = mosaic(XTRANS, |x, _| {
        if x < W / 2 {
            [0.07, 0.05, 0.03]
        } else {
            [0.03, 0.05, 0.07]
        }
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    // Leave the unexposed border of this synthetic mosaic outside the
    // standard reconstruction footprint.
    let params = RenderParams::for_region(8, 8, W - 16, H - 16);
    let current = settings(false, 60.);
    let render = |s: &DevelopSettings| cpu.render(&raw, s, &params).unwrap().image;
    let mut edit = current.clone();
    edit.smooth_halo_guard = false;
    let legacy = render(&edit);
    assert_eq!(legacy, render(&prior(&edit)));
    for after in [legacy, render(&current)] {
        assert!(cast(&after, after.width / 2 - 12, after.height / 2) < -10.);
        assert!(cast(&after, after.width / 2 + 12, after.height / 2) > 10.);
    }
}

#[test]
fn native_corner_uses_the_full_active_extent_for_both_axes() {
    let cpu = CpuRenderer::default();
    for remainder in 0..4 {
        let (w, h) = (72 + remainder, 59 - remainder);
        let mut raw = mosaic(XTRANS, |x, y| {
            if x + 4 >= w || y + 5 >= h {
                [0.28, 0.4, 0.52]
            } else {
                [0.025, 0.02, 0.015]
            }
        });
        raw.metadata.crop_area = Some([LEFT as u32, TOP as u32, w as u32, h as u32]);
        raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
        for edge in [false, true] {
            let edit = settings(edge, 25.);
            let render = |s: &DevelopSettings, params| cpu.render(&raw, s, &params).unwrap().image;
            let full = render(&edit, RenderParams::full());
            let corner = RenderParams::for_region(w - 17, h - 13, 17, 13);
            let patch = render(&edit, corner);
            assert_ne!(patch, render(&prior(&edit), corner));
            for (row, pixels) in patch.rgba.chunks_exact(17 * 4).enumerate() {
                let end = (h - 12 + row) * w * 4;
                assert_eq!(pixels, &full.rgba[end - 17 * 4..end]);
            }
        }
    }
}
