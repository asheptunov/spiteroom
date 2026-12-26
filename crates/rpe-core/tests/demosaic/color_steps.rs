//! Native Color steps above 25 on a bright neutral boundary (#508).
use super::*;
use rpe_core::RenderedImage;

fn chart(pattern: &str) -> DecodedRaw {
    let mut raw = mosaic(pattern, |x, y| {
        let d = x as f32 - W as f32 / 2. + 0.1 * (y as f32 - H as f32 / 2.);
        if d < 0. {
            [0.022; 3]
        } else {
            [0.66; 3]
        }
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw.metadata.iso = Some(8000);
    raw
}

fn peak(a: &RenderedImage, b: &RenderedImage) -> u8 {
    a.rgba
        .iter()
        .zip(&b.rgba)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap()
}

fn integer_revision(edit: &DevelopSettings) -> DevelopSettings {
    let mut old = edit.clone();
    old.smooth_color_steps = false;
    let saved = old.to_json().unwrap();
    assert!(!saved.contains("smooth_color_steps"));
    let mut restored = DevelopSettings::from_json(&saved).unwrap();
    assert!(!restored.upgrade_process());
    restored.mark_color_nr_edit();
    assert!(!restored.smooth_color_steps && restored.limit_color_spread);
    restored
}

#[test]
fn subpixel_radius_changes_do_not_switch_edge_corrections() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = chart(pattern);
        let mut edit = selected();
        edit.sharpen.amount = 0.;
        edit.luma_nr = 80.;
        let head = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
            .unwrap();
        let mut compare = |c: f32, smooth: bool, balanced: bool| {
            let [a, b] = [c - 0.001, c + 0.001].map(|v| {
                edit.color_nr = v;
                edit.smooth_color_steps = smooth;
                edit.balance_xtrans_guide = balanced;
                cpu.render_working(&head, &raw, &edit, None).unwrap()
            });
            peak(&a, &b)
        };
        // The integer revision predates the balanced guide. Keep its
        // positive control, then check both fractional revisions.
        assert!(compare(37.5, false, false) > 3);
        for balanced in [false, true] {
            for r in [3.5, 4., 4.5, 5.5, 7.5, 9.5] {
                let d = compare(r * 25. / 3., true, balanced);
                assert!(d <= 2, "{pattern} balanced={balanced} r={r} peak={d}");
            }
        }
    }
}

#[test]
fn arbitrary_calibration_and_revision_switches_on_one_cached_guide() {
    let raw = chart("RGGB");
    let full = RenderParams::full();
    for radius in [2.25, 3., 4., 6.] {
        let mut cpu = CpuRenderer::default();
        cpu.calibration.chroma_nr_radius = radius;
        let mut edit = selected();
        edit.sharpen.amount = 0.;
        let head = cpu
            .working_image_for_settings(&raw, &full, &edit, None)
            .unwrap();
        let cached = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        for smooth in [0., 50., 100.] {
            edit.color_smoothness = smooth;
            // Only the original fractional-radius revision used the
            // integer version's exact edge response at and below 25.
            edit.smooth_edge_support = false;
            for amount in [12., 25.] {
                edit.color_nr = amount;
                assert!(cached(&edit) == cached(&integer_revision(&edit)));
            }
            for revised in [false, true] {
                edit.smooth_edge_support = revised;
                edit.color_nr = 25.;
                let anchor = cached(&edit);
                edit.color_nr = 25.001;
                let d = peak(&anchor, &cached(&edit));
                assert!(d <= 2, "{radius} smooth={smooth} peak={d}");
            }
        }
        edit.color_nr = 28.;
        let old = integer_revision(&edit);
        let before = cpu.render(&raw, &old, &full).unwrap().image;
        let after = cpu.render(&raw, &edit, &full).unwrap().image;
        assert!(before != after);
        for _ in 0..2 {
            assert!(cached(&old) == before);
            assert!(cached(&edit) == after);
        }
    }
}

#[test]
fn fractional_mask_noise_matches_global_and_native_region() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = chart(pattern);
        let mut global = selected();
        global.color_nr = 28.;
        global.luma_nr = 28.;
        let mut local = selected();
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.noise = 28.;
        local.color_nr = 0.;
        local.masks.push(mask);
        let render = |s: &DevelopSettings, params| cpu.render(&raw, s, &params).unwrap().image;
        let full = render(&global, RenderParams::full());
        assert!(full == render(&local, RenderParams::full()));
        assert!(full != render(&integer_revision(&local), RenderParams::full()));
        let patch = render(&local, RenderParams::for_region(37, 41, 71, 47));
        for (row, pixels) in patch.rgba.chunks_exact(71 * 4).enumerate() {
            let start = ((41 + row) * W + 37) * 4;
            assert_eq!(pixels, &full.rgba[start..start + 71 * 4]);
        }
    }
}

#[test]
fn smooth_steps_preserve_default_preview_ai_and_v1() {
    let cpu = CpuRenderer::default();
    let raw = chart("RGGB");
    let mut edit = selected();
    edit.smooth_halo_guard = false;
    edit.color_nr = 25.;
    edit.color_smoothness = 100.;
    let preview = RenderParams {
        downsample: 3,
        region: None,
    };
    let render = |s: &DevelopSettings, p: &RenderParams| cpu.render(&raw, s, p).unwrap().image;
    assert!(render(&edit, &preview) == render(&integer_revision(&edit), &preview));
    edit.color_nr = 42.;
    edit.ai_denoise.enabled = true;
    let plate = AiPlate::new(W, H, vec![[16000, 20000, 19000]; W * H]).unwrap();
    let ai = |s: &DevelopSettings| {
        cpu.render_with_ai_plate(&raw, s, &RenderParams::full(), Some(plate.clone()))
            .unwrap()
            .image
    };
    assert!(ai(&edit) == ai(&integer_revision(&edit)));
    edit.ai_denoise.enabled = false;
    edit.process_version = rpe_core::ProcessVersion::V1;
    let with_flag = render(&edit, &RenderParams::full());
    edit.smooth_color_steps = false;
    assert!(with_flag == render(&edit, &RenderParams::full()));
}

// The quarter-resolution guide mixes both sides at the edge. A strong
// saturated foreground must retain the hue and contrast of a flat sample.
#[test]
fn strong_color_preserves_cyan_and_yellow_stripes() {
    let cpu = CpuRenderer::default();
    for (pattern, fine, width, tint, x, y) in [
        ("GRBG", true, 11., [0.02, 1., 1.], 87, 118),
        // (118, 40) sits in the same edge-straddling quarter-res cell [116..120)
        // as (119, 40), avoiding MHC's own 0.2px blue edge overshoot at Luma NR 0.
        ("RGGB", false, 40., [1., 1., 0.025], 118, 40),
    ] {
        let mut s = selected();
        s.edge_demosaic = fine;
        s.sharpen.amount = 0.;
        s.luma_nr = 80.;
        let chart = |solid| {
            let mut raw = mosaic(pattern, |x, y| {
                let d = x as f32 - 96. + 0.1 * (y as f32 - 72.);
                if solid || d.abs() < width * 0.5 {
                    tint
                } else {
                    [0.022; 3]
                }
            });
            raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
            raw.metadata.iso = Some(8000);
            raw
        };
        let full = RenderParams::full();
        let flat = cpu.render(&chart(true), &s, &full).unwrap().image;
        let raw = chart(false);
        let head = cpu
            .working_image_for_settings(&raw, &full, &s, None)
            .unwrap();
        let i = 4 * (W * y + x);
        for amount in [25., 32.999, 33., 33.001, 38., 50., 60., 100.] {
            s.color_nr = amount;
            let img = cpu.render_working(&head, &raw, &s, None).unwrap();
            let error = (0..3)
                .map(|k| img.rgba[i + k].abs_diff(flat.rgba[i + k]))
                .max()
                .unwrap();
            assert!(
                error <= 45,
                "{pattern} {amount}: {:?} vs {:?}",
                &img.rgba[i..i + 3],
                &flat.rgba[i..i + 3]
            );
        }
    }
}
