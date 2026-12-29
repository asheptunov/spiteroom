use super::*;
use crate::render::tests::synth_raw;

#[test]
fn green_curvature_limiter_clamps_diagonal_step_and_preserves_fine_ridge() {
    let (w, h) = (48usize, 48usize);
    let diag_raw = synth_raw(w, h, 4095, [2.0, 1.0, 1.5, 1.0], None, |x, y| {
        let white = x + y >= w;
        let c = (y & 1) * 2 + (x & 1);
        let v: f32 = match (white, c) {
            (true, 0) => 0.41,
            (true, 3) => 0.55,
            (true, _) => 0.82,
            (false, 0) => 0.04,
            (false, 3) => 0.06,
            (false, _) => 0.18,
        };
        (v * 4095.0).round() as u16
    });
    let frame = Frame::new(&diag_raw);
    let pitch = w + 2 * PAD;
    let bh = h + 2 * PAD;
    let mut data = vec![OUTSIDE; bh * pitch];
    for v in 0..h {
        for u in 0..w {
            data[(v + PAD) * pitch + (u + PAD)] = frame.signed_at(u, v);
        }
    }
    let gains = [2.0f32, 1.0, 1.5];
    let dims = (0, 0, pitch, bh);
    let noise = NoiseModel::from_iso(Some(100));
    let pv = fill_orientation(&frame, &data, gains, dims);
    let green = green::fill_green(&frame, &data, &pv, gains, noise, dims);
    for k in 16..32 {
        let x = w - k;
        let g_step = green[(k + PAD) * pitch + (x + PAD)];
        assert!(
            (0.175..=0.825).contains(&g_step),
            "fill_green diagonal overshoot at ({x},{k}): g={g_step}"
        );
    }
    let mut cam = vec![[0.0f32; 3]; w * h];
    fill(&frame, &diag_raw, (0, 0, w), noise, &mut cam, None).unwrap();
    for k in 16..31 {
        let g_r = cam[k * w + (w - k)][1];
        let g_b = cam[(k + 1) * w + (w - k - 1)][1];
        assert!(
            (g_r - g_b).abs() < 0.02,
            "diagonal R/B zipper: g_r={g_r} g_b={g_b}"
        );
    }

    let ridge_raw = synth_raw(w, h, 4095, [1.0; 4], None, |x, _| {
        let v: f32 = if x == 24 { 0.80 } else { 0.30 };
        (v * 4095.0).round() as u16
    });
    let rframe = Frame::new(&ridge_raw);
    let mut rcam = vec![[0.0f32; 3]; w * h];
    fill(&rframe, &ridge_raw, (0, 0, w), noise, &mut rcam, None).unwrap();
    let g_peak = rcam[24 * w + 24][1];
    assert!(
        g_peak > 0.50,
        "vertical ridge peak clipped: g_peak={g_peak}"
    );
}

#[test]
fn one_sided_green_matches_native_g_across_slanted_edges_and_cfa_phases() {
    let (w, h) = (64usize, 64usize);
    let noise = NoiseModel::from_iso(Some(100));
    for angle_deg in [25.0f32, 45.0, 65.0] {
        let rad = angle_deg.to_radians();
        let (nx, ny) = (rad.cos(), rad.sin());
        for (px, py) in [(0usize, 0usize), (1, 0), (0, 1), (1, 1)] {
            let mut raw = synth_raw(w, h, 4095, [1.0; 4], None, |x, y| {
                let d = (x as f32 - 32.0) * nx + (y as f32 - 32.0) * ny;
                let v: f32 = if d >= 0.0 { 0.80 } else { 0.20 };
                (v * 4095.0).round() as u16
            });
            raw.metadata.cfa_pattern = match (px, py) {
                (0, 0) => "RGGB",
                (1, 0) => "GRBG",
                (0, 1) => "GBRG",
                _ => "BGGR",
            }
            .into();
            let frame = Frame::new(&raw);
            let mut cam = vec![[0.0f32; 3]; w * h];
            fill(&frame, &raw, (0, 0, w), noise, &mut cam, None).unwrap();

            let mut max_err = 0.0f32;
            for y in 16..h - 16 {
                for x in 16..w - 16 {
                    let own = plane_at(&frame, x, y);
                    if own == 1 {
                        continue;
                    }
                    let d = (x as f32 - 32.0) * nx + (y as f32 - 32.0) * ny;
                    // Check sites right along the step boundary (within 1.5 px)
                    if d.abs() > 1.5 {
                        continue;
                    }
                    let expected = if d >= 0.0 { 0.80 } else { 0.20 };
                    let err = (cam[y * w + x][1] - expected).abs();
                    max_err = max_err.max(err);
                }
            }
            assert!(
                max_err <= 0.02,
                "angle={angle_deg} phase=({px},{py}) max green err={max_err:.4} > 0.02"
            );
        }
    }
}

#[test]
fn one_sided_green_keeps_flat_noise_variance_and_fine_barbs_intact() {
    let (w, h) = (64usize, 64usize);
    // 1. Flat patch with deterministic pseudo-Gaussian noise (ISO 3200 scale)
    let noise = NoiseModel::from_iso(Some(3200));
    let sig = (noise.variance(0.25) / 0.64).sqrt();
    let noisy = synth_raw(w, h, 16383, [1.0; 4], None, |x, y| {
        let mut s = ((y as u64).wrapping_mul(1315423911) ^ (x as u64).wrapping_mul(2654435761))
            .wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut sum = 0.0f32;
        for _ in 0..4 {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            let u = ((s.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40) as f32) / 16_777_216.0;
            sum += u - 0.5;
        }
        let v = (0.25 + sum * sig * 1.732).clamp(0.0, 1.0);
        (v * 16383.0).round() as u16
    });
    let frame = Frame::new(&noisy);
    let mut cam = vec![[0.0f32; 3]; w * h];
    fill(&frame, &noisy, (0, 0, w), noise, &mut cam, None).unwrap();
    let mut g_native_var = 0.0f32;
    let mut g_interp_var = 0.0f32;
    let (mut n_nat, mut n_int) = (0usize, 0usize);
    for y in 16..h - 16 {
        for x in 16..w - 16 {
            let d = cam[y * w + x][1] - 0.25;
            if plane_at(&frame, x, y) == 1 {
                g_native_var += d * d;
                n_nat += 1;
            } else {
                g_interp_var += d * d;
                n_int += 1;
            }
        }
    }
    let var_nat = g_native_var / n_nat as f32;
    let var_int = g_interp_var / n_int as f32;
    assert!(
        var_int <= var_nat * 1.05,
        "interpolated green variance inflated on flat noise: var_int={var_int:.6} vs var_nat={var_nat:.6}"
    );

    // 2. Periodic 3-px vertical barbs retain strong contrast
    let barbs = synth_raw(w, h, 4095, [1.0; 4], None, |x, _| {
        let v: f32 = if x % 3 == 0 { 0.65 } else { 0.25 };
        (v * 4095.0).round() as u16
    });
    let bframe = Frame::new(&barbs);
    let mut bcam = vec![[0.0f32; 3]; w * h];
    fill(
        &bframe,
        &barbs,
        (0, 0, w),
        NoiseModel::from_iso(Some(400)),
        &mut bcam,
        None,
    )
    .unwrap();
    let mut hi_sum = 0.0f32;
    let mut lo_sum = 0.0f32;
    let (mut nh, mut nl) = (0usize, 0usize);
    for y in 16..h - 16 {
        for x in 16..w - 16 {
            let g = bcam[y * w + x][1];
            if x % 3 == 0 {
                hi_sum += g;
                nh += 1;
            } else {
                lo_sum += g;
                nl += 1;
            }
        }
    }
    let contrast = hi_sum / nh as f32 - lo_sum / nl as f32;
    assert!(
        contrast > 0.30,
        "fine periodic barb contrast lost: {contrast:.4}"
    );
}

#[test]
fn one_sided_green_non_multiple_of_4_crop_matches_full_frame() {
    use crate::{CpuRenderer, DevelopSettings, RenderParams};
    let (w, h) = (96usize, 96usize);
    let raw = synth_raw(w, h, 4095, [1.8, 1.0, 1.4, 1.0], None, |x, y| {
        let d = (x as f32 - 48.0) * 0.7 + (y as f32 - 48.0) * 0.7;
        let v: f32 = if d >= 0.0 { 0.75 } else { 0.15 };
        (v * 4095.0).round() as u16
    });
    let cpu = CpuRenderer::default();
    let settings = DevelopSettings {
        process_version: crate::ProcessVersion::V2,
        v2_minor: crate::V2Minor::LATEST,
        ..DevelopSettings::default()
    };
    let full = cpu
        .working_image_for_settings(&raw, &RenderParams::default(), &settings, None)
        .unwrap();
    let crop_rect = (13usize, 19usize, 37usize, 41usize);
    let crop = cpu
        .working_image_for_settings(
            &raw,
            &RenderParams {
                downsample: 1,
                region: Some(crop_rect),
            },
            &settings,
            None,
        )
        .unwrap();
    for y in 0..crop_rect.3 {
        for x in 0..crop_rect.2 {
            let a = full.cam[(crop_rect.1 + y) * full.width + (crop_rect.0 + x)];
            let b = crop.cam[y * crop.width + x];
            for c in 0..3 {
                assert!(
                    (a[c] - b[c]).abs() < 1e-6,
                    "crop mismatch at ({x},{y}) ch={c}: full={} crop={}",
                    a[c],
                    b[c]
                );
            }
        }
    }
}

/// Repeatable noise between -0.5 and 0.5.
fn speckle(x: usize, y: usize) -> f32 {
    let mut s = (y as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (x as u64 + 1) << 17;
    for _ in 0..3 {
        s = (s ^ (s >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    }
    ((s >> 40) as f32) / 16_777_216. - 0.5
}

#[test]
fn noisy_red_and_blue_samples_do_not_become_dots_in_green() {
    // White balance amplifies weak red and blue samples, and their noise.
    let (w, h) = (128usize, 128usize);
    let gains = [3.0f32, 1.0, 2.5];
    let mut raw = synth_raw(w, h, 16383, [3.0, 1.0, 2.5, 1.0], None, |x, y| {
        let gain = gains[[0, 1, 1, 2][(y & 1) * 2 + (x & 1)]];
        ((0.4 / gain + 0.04 * speckle(x, y)) * 16383.0).round() as u16
    });
    raw.metadata.iso = Some(3200);
    let frame = Frame::new(&raw);
    let mut cam = vec![[0.0f32; 3]; w * h];
    let noise = NoiseModel::from_iso(Some(3200));
    fill(&frame, &raw, (0, 0, w), noise, &mut cam, None).unwrap();
    // Mean squared error where green was measured, and where it was filled in.
    let mut errors = [(0.0f32, 0u32); 2];
    for y in 16..h - 16 {
        for x in 16..w - 16 {
            let (sum, count) = &mut errors[usize::from(plane_at(&frame, x, y) != 1)];
            *sum += (cam[y * w + x][1] - 0.4).powi(2);
            *count += 1;
        }
    }
    let [measured, filled] = errors.map(|(sum, count)| sum / count as f32);
    let ratio = filled / measured;
    assert!(ratio < 1.5, "filled-in green has {ratio} times the noise");
}

#[test]
fn noise_does_not_line_up_with_the_mosaic() {
    let (w, h) = (128usize, 128usize);
    let mut raw = synth_raw(w, h, 16383, [1.0; 4], None, |x, y| {
        ((0.25 + 0.06 * speckle(x, y)) * 16383.0).round() as u16
    });
    let mut cam = vec![[0.0f32; 3]; w * h];
    let noise = NoiseModel::from_iso(Some(6400));
    raw.metadata.iso = Some(6400);
    fill(&Frame::new(&raw), &raw, (0, 0, w), noise, &mut cam, None).unwrap();
    let luma = |x: usize, y: usize| {
        let p = cam[y * w + x];
        0.25 * p[0] + 0.5 * p[1] + 0.25 * p[2]
    };
    // Strength of one-pixel lines in 8x8 blocks, against all noise there.
    let (mut lines, mut total) = (0.0f32, 0.0f32);
    for by in (16..h - 16).step_by(8) {
        for bx in (16..w - 16).step_by(8) {
            let (mut across, mut down, mut sum, mut squares) = (0., 0., 0., 0.);
            for y in by..by + 8 {
                for x in bx..bx + 8 {
                    let v = luma(x, y);
                    across += if x % 2 == 0 { v } else { -v };
                    down += if y % 2 == 0 { v } else { -v };
                    sum += v;
                    squares += v * v;
                }
            }
            lines += across * across + down * down;
            total += squares - sum * sum / 64.;
        }
    }
    let share = lines / total;
    assert!(share < 0.6, "one-pixel lines hold {share} of the noise");
}

#[test]
fn noisy_crops_match_the_full_frame() {
    let (w, h) = (112usize, 96usize);
    let mut raw = synth_raw(w, h, 4095, [1.8, 1.0, 1.4, 1.0], None, |x, y| {
        ((0.3 + 0.2 * speckle(x, y)) * 4095.0).round() as u16
    });
    let noise = NoiseModel::from_iso(Some(3200));
    raw.metadata.iso = Some(3200);
    let frame = Frame::new(&raw);
    let mut full = vec![[0.0f32; 3]; w * h];
    fill(&frame, &raw, (0, 0, w), noise, &mut full, None).unwrap();
    for (x0, y0, cw, ch) in [
        (0, 0, 9, 40),
        (13, 19, 37, 41),
        (71, 60, 41, 36),
        (111, 95, 1, 1),
    ] {
        let mut crop = vec![[0.0f32; 3]; cw * ch];
        fill(&frame, &raw, (x0, y0, cw), noise, &mut crop, None).unwrap();
        for (i, pixel) in crop.iter().enumerate() {
            let (x, y) = (x0 + i % cw, y0 + i / cw);
            assert_eq!(
                *pixel,
                full[y * w + x],
                "crop {cw}x{ch}+{x0}+{y0} at ({x}, {y})"
            );
        }
    }
}

/// Reconstructed brightness of a noisy scene in one color. `light` gives the
/// brightness at a pixel, `color` the share of it in red, green and blue.
fn developed(light: impl Fn(f32, f32) -> f32, color: [f32; 3]) -> Vec<f32> {
    let (w, h) = (96usize, 96usize);
    let wb = [2.0f32, 1.0, 1.6];
    let mut raw = synth_raw(w, h, 16383, [2.0, 1.0, 1.6, 1.0], None, |x, y| {
        let c = [0, 1, 1, 2][(y & 1) * 2 + (x & 1)];
        let value = light(x as f32, y as f32) * color[c] / wb[c] + 0.004 * speckle(x, y);
        (value * 16383.0).round() as u16
    });
    raw.metadata.iso = Some(800);
    let noise = NoiseModel::from_iso(Some(800));
    let mut cam = vec![[0.0f32; 3]; w * h];
    fill(&Frame::new(&raw), &raw, (0, 0, w), noise, &mut cam, None).unwrap();
    let luma = cam
        .iter()
        .map(|p| 0.25 * (2.0 * p[0] + 2. * p[1] + 1.6 * p[2]));
    luma.collect()
}

#[test]
fn fine_lines_are_not_crossed_by_false_ones() {
    // Feather barbs about two pixels apart, leaning a little off upright or
    // level. What remains across them is mostly the lean itself.
    let barbs = [(2.1, 0.1, 0.3), (2.2, 0.1, 0.1), (2.1, 0.3, 0.25)];
    for (level, (spacing, lean, limit)) in [false, true]
        .into_iter()
        .flat_map(|l| barbs.map(|b| (l, b)))
    {
        let wave = |x: f32, y: f32| {
            let at = if level { y + lean * x } else { x + lean * y };
            0.4 + 0.12 * (std::f32::consts::TAU * at / spacing).sin()
        };
        let y = developed(wave, [1.0, 0.95, 0.85]);
        let strength = |step: usize| {
            let inner = (16..80).flat_map(|v| (16..80).map(move |u| v * 96 + u));
            let change = inner.map(|i| (y[i] - 0.5 * (y[i - step] + y[i + step])).powi(2));
            change.sum::<f32>().sqrt()
        };
        let (along, across) = if level { (1, 96) } else { (96, 1) };
        let false_lines = strength(along) / strength(across);
        assert!(
            false_lines < limit,
            "level {level}, {spacing} px, lean {lean}: {false_lines}"
        );
    }
}

#[test]
fn fine_detail_matches_across_strip_and_ring_boundaries() {
    let (w, h) = (97, 2 * BAND + 13);
    let raw = synth_raw(w, h, 4095, [1.9, 1., 1.2, 1.], None, |x, y| {
        ((x * 489 + y * 911 + x * y * 29) % 4095) as u16
    });
    let frame = Frame::new(&raw);
    let noise = NoiseModel::from_iso(Some(800));
    let region = |x, y, width, height| {
        let mut result = vec![[0.; 3]; width * height];
        fill(&frame, &raw, (x, y, width), noise, &mut result, None).unwrap();
        result
    };
    let full = region(0, 0, w, h);
    for (x, y, width, height) in [
        (5, 33, 81, BAND + 9),
        (0, BAND - 4, 41, 11),
        (36, 2 * BAND - 1, w - 36, 14),
    ] {
        let crop = region(x, y, width, height);
        for (row, values) in crop.chunks_exact(width).enumerate() {
            let start = (row + y) * w + x;
            assert_eq!(values, &full[start..start + width]);
        }
    }
}
