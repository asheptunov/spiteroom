//! Strong Color can shift a quiet background toward the brighter side
//! of a feather edge, even beyond the support of the demosaic kernels.
use super::*;
use rpe_core::RenderedImage;

fn distance(x: usize, y: usize) -> f32 {
    x as f32 - W as f32 / 2. + 0.19 * (y as f32 - H as f32 / 2.)
}

fn chart(pattern: &str) -> DecodedRaw {
    let mut raw = mosaic(pattern, |x, y| {
        if distance(x, y) < 0. {
            [0.017, 0.024, 0.014]
        } else {
            [0.40, 0.34, 0.26]
        }
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw.metadata.iso = Some(125);
    raw
}

fn previous(s: &DevelopSettings) -> DevelopSettings {
    let mut old = s.clone();
    old.limit_edge_tint = false;
    old
}

// The background is noiseless. Color off represents the undisturbed hue.
fn cast(off: &RenderedImage, filtered: &RenderedImage) -> f32 {
    let mut total = 0.;
    let mut n = 0;
    for y in 10..H - 10 {
        for x in 0..W {
            if (-24.0..-8.0).contains(&distance(x, y)) {
                let j = 4 * (y * W + x);
                let d = |i: usize| f32::from(filtered.rgba[j + i]) - f32::from(off.rgba[j + i]);
                total += (d(0) - d(1)).hypot(d(2) - d(1));
                n += 1;
            }
        }
    }
    total / n as f32
}

#[test]
fn strong_color_keeps_the_hue_of_the_darker_surface() {
    let cpu = CpuRenderer::default();
    for pattern in PATTERNS {
        let raw = chart(pattern);
        for fine in [false, true] {
            let mut s = selected();
            s.smooth_halo_guard = false;
            s.edge_demosaic = fine;
            s.sharpen.amount = 0.;
            s.luma_nr = 35.;
            let head = cpu
                .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
                .unwrap();
            let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
            s.color_nr = 0.;
            let off = render(&s);
            s.color_nr = 60.;
            let old = cast(&off, &render(&previous(&s)));
            let now = cast(&off, &render(&s));
            assert!(
                now < 0.9 * old && now < 1.5,
                "{pattern} fine={fine} before={old} after={now}"
            );
        }
    }
}

#[test]
fn tint_correction_fades_in_without_a_jump_at_either_end() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = chart(pattern);
        let mut s = selected();
        s.sharpen.amount = 0.;
        let head = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
            .unwrap();
        for join in [25., 33.] {
            let [a, b] = [join - 0.001, join + 0.001].map(|amount| {
                s.color_nr = amount;
                cpu.render_working(&head, &raw, &s, None).unwrap()
            });
            let peak = a
                .rgba
                .iter()
                .zip(&b.rgba)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap();
            assert!(peak <= 2, "{pattern} Color {join}, max channel step {peak}");
        }
    }
}

#[test]
fn local_noise_uses_the_same_tint_correction_in_native_windows() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = chart(pattern);
        let mut global = selected();
        global.luma_nr = 60.;
        global.color_nr = 60.;
        let mut local = previous(&selected());
        local.smooth_halo_guard = false;
        local.color_nr = 0.;
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0.; 2],
            max: [1.; 2],
            feather: 0.,
        });
        mask.adjustments.noise = 60.;
        local.masks.push(mask);
        let render = |s: &DevelopSettings, params| cpu.render(&raw, s, &params).unwrap().image;
        let full = render(&global, RenderParams::full());
        assert!(full != render(&local, RenderParams::full()));
        rpe_core::develop::use_current_noise_filters(&mut local);
        assert!(full == render(&local, RenderParams::full()));
        let patch = render(&local, RenderParams::for_region(37, 41, 71, 47));
        for (row, pixels) in patch.rgba.chunks_exact(71 * 4).enumerate() {
            let i = ((41 + row) * W + 37) * 4;
            assert_eq!(pixels, &full.rgba[i..i + 71 * 4]);
        }
    }
}

#[test]
fn cached_mask_blend_follows_the_saved_tint_revision() {
    let raw = chart("RGGB");
    let cpu = CpuRenderer::default();
    let mut edit = selected();
    edit.smooth_halo_guard = false;
    edit.color_nr = 0.;
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    mask.adjustments.blend_noise = true;
    mask.adjustments.noise = 50.;
    edit.masks.push(mask);
    let params = RenderParams::for_region(37, 41, 71, 47);
    let build = || {
        cpu.working_image_for_settings(&raw, &params, &edit, None)
            .unwrap()
    };
    let render =
        |head: &WorkingImage, s: &DevelopSettings| cpu.render_working(head, &raw, s, None).unwrap();
    let old = previous(&edit);
    let head = build();
    let initial = render(&head, &old);
    let updated = render(&head, &edit);
    assert!(updated != initial);
    assert!(updated == render(&build(), &edit));
    assert!(initial == render(&head, &old));
}

#[test]
fn tint_revision_preserves_default_coarse_noisy_and_ai_pixels() {
    let cpu = CpuRenderer::default();
    let mut raw = chart("RGGB");
    let mut edit = selected();
    let unchanged = |raw: &DecodedRaw, s: &DevelopSettings, downsample| {
        let params = RenderParams {
            downsample,
            region: None,
        };
        let render = |edit: &DevelopSettings| cpu.render(raw, edit, &params).unwrap().image;
        assert!(render(s) == render(&previous(s)));
    };
    for amount in [0., 20., 25.] {
        edit.color_nr = amount;
        unchanged(&raw, &edit, 1);
    }
    edit.color_nr = 60.;
    for scale in [2, 4, 8] {
        unchanged(&raw, &edit, scale);
    }
    edit.ai_denoise.enabled = true;
    let plate = AiPlate::new(W, H, vec![[16000, 20000, 19000]; W * H]).unwrap();
    let ai = |s: &DevelopSettings| {
        cpu.render_with_ai_plate(&raw, s, &RenderParams::full(), Some(plate.clone()))
            .unwrap()
            .image
    };
    assert!(ai(&edit) == ai(&previous(&edit)));
    edit.ai_denoise.enabled = false;
    raw.metadata.iso = Some(6400);
    unchanged(&raw, &edit, 1);
}

#[test]
fn smooth_halo_guard_eliminates_detached_diagonal_bar_halo_and_matches_crops() {
    let cpu = CpuRenderer::default();
    // Noisy cool blue sky above a thin isoluminant sunlit beige rim over a
    // dark branch at ISO 1600: reproduces the #480 branch halo (sparse ring
    // gaps, isoluminant chroma bleed into local support, and detached ghost
    // band where single-cell `drift` / `floor` drops out).
    let mut raw = mosaic("RGGB", |x, y| {
        let d = (y as f32 - 84.) - 0.35 * (x as f32 - 64.);
        let hash = ((x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263))
            .wrapping_mul(1_274_126_177);
        let n = ((hash >> 24) as f32 / 255. - 0.5) * 0.025;
        if (0.0..10.0).contains(&d) {
            [0.34, 0.21, 0.07]
        } else if (10.0..28.0).contains(&d) {
            [0.03, 0.025, 0.02]
        } else {
            [
                (0.10 + n).max(0.01),
                (0.20 - 0.5 * n).max(0.01),
                (0.36 + n).max(0.01),
            ]
        }
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw.metadata.iso = Some(1600);

    let mut current = selected();
    current.sharpen.amount = 0.;
    current.luma_nr = 35.;
    current.color_nr = 60.;
    let mut legacy = current.clone();
    legacy.smooth_halo_guard = false;
    let mut off = current.clone();
    off.color_nr = 0.;

    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &current, None)
        .unwrap();
    let img_off = cpu.render_working(&head, &raw, &off, None).unwrap();
    let img_old = cpu.render_working(&head, &raw, &legacy, None).unwrap();
    let img_new = cpu.render_working(&head, &raw, &current, None).unwrap();

    let warm_halo = |im: &RenderedImage| {
        let mut sum = 0.0_f32;
        let mut worst = 0.0_f32;
        let mut n = 0usize;
        for y in 20..H - 20 {
            for x in 20..W - 20 {
                let d = (y as f32 - 84.) - 0.35 * (x as f32 - 64.);
                // Pixels that touch the rim take a share of its color. That's no halo.
                if (-32.0..-4.0).contains(&d) {
                    let j = 4 * (y * W + x);
                    let rb =
                        |img: &RenderedImage| f32::from(img.rgba[j]) - f32::from(img.rgba[j + 2]);
                    let shift = (rb(im) - rb(&img_off)).max(0.);
                    sum += shift;
                    worst = worst.max(shift);
                    n += 1;
                }
            }
        }
        (sum / n as f32, worst)
    };
    let (old_mean, old_peak) = warm_halo(&img_old);
    let (new_mean, new_peak) = warm_halo(&img_new);
    assert!(
        old_peak > 10.0 && new_peak < old_peak * 0.6 && new_mean < old_mean * 0.5,
        "expected smooth_halo_guard to suppress warm sky halo: old=({old_mean:.2}, {old_peak:.2}) new=({new_mean:.2}, {new_peak:.2})"
    );
    // Cropped native viewport must match full-frame export bit-for-bit.
    let crop = cpu
        .render(&raw, &current, &RenderParams::for_region(31, 45, 67, 53))
        .unwrap()
        .image;
    for (row, pixels) in crop.rgba.chunks_exact(67 * 4).enumerate() {
        let i = ((45 + row) * W + 31) * 4;
        assert_eq!(pixels, &img_new.rgba[i..i + 67 * 4]);
    }
}

#[test]
fn current_filter_stops_isoluminant_orange_bleed_into_neutral_perch_and_matches_crops() {
    // Vivid orange (left) meeting an equal-luminance neutral grey perch (right).
    // With unit WB: orange [0.35, 0.20, 0.05] has Y=(0.35+0.40+0.05)/4=0.20,
    // matching neutral grey [0.20, 0.20, 0.20] with zero luminance step.
    let mut raw = mosaic("RGGB", |x, _| {
        if x < W / 2 {
            [0.35, 0.20, 0.05]
        } else {
            [0.20, 0.20, 0.20]
        }
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw.metadata.iso = Some(800);
    let cpu = CpuRenderer::default();
    let mut current = selected();
    current.sharpen.amount = 0.;
    current.color_nr = 60.;
    let mut legacy = current.clone();
    legacy.smooth_halo_guard = false;

    let mut off = current.clone();
    off.color_nr = 0.;
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &current, None)
        .unwrap();
    let img_off = cpu.render_working(&head, &raw, &off, None).unwrap();
    let img_old = cpu.render_working(&head, &raw, &legacy, None).unwrap();
    let img_new = cpu.render_working(&head, &raw, &current, None).unwrap();

    // Measure orange bleed (R - B relative to Color 0) on the neutral grey side.
    let bleed = |im: &RenderedImage| {
        let mut sum = 0.0_f32;
        let mut peak = 0.0_f32;
        let mut n = 0usize;
        for y in 24..H - 24 {
            for x in W / 2 + 6..W / 2 + 32 {
                let j = 4 * (y * W + x);
                let rb = |img: &RenderedImage| f32::from(img.rgba[j]) - f32::from(img.rgba[j + 2]);
                let shift = (rb(im) - rb(&img_off)).max(0.);
                sum += shift;
                peak = peak.max(shift);
                n += 1;
            }
        }
        (sum / n as f32, peak)
    };
    let (old_mean, old_peak) = bleed(&img_old);
    let (new_mean, new_peak) = bleed(&img_new);
    assert!(
        old_peak > 12.0 && new_peak <= 1.0 && new_mean < 0.5,
        "expected the current filter to stop isoluminant bleed: old=({old_mean:.2}, {old_peak:.2}) new=({new_mean:.2}, {new_peak:.2})"
    );
    // 1:1 cropped region matches full-frame export bit-for-bit.
    let crop = cpu
        .render(&raw, &current, &RenderParams::for_region(36, 20, 64, 64))
        .unwrap()
        .image;
    for (row, pixels) in crop.rgba.chunks_exact(64 * 4).enumerate() {
        let i = ((20 + row) * W + 36) * 4;
        assert_eq!(pixels, &img_new.rgba[i..i + 64 * 4]);
    }
}
