use super::*;
use crate::calibration::Calibration;
use crate::denoise::{guided_filter, ChromaTuning};
use crate::DevelopSettings;
use std::sync::{atomic::Ordering, Barrier};

fn guide() -> DenoisePlanes {
    DenoisePlanes::build(
        (3, 7, 147, 99),
        [1.1, 1.4],
        &Calibration::default(),
        |x, y| {
            let level = ((x + 31 * y) % 251) as f32 / 512.;
            [
                level + (x % 17) as f32 / 500.,
                level,
                level + (y % 23) as f32 / 300.,
            ]
        },
        None,
    )
    .unwrap()
}

fn target(p: &DenoisePlanes, amount: f32, c: &Calibration) -> Pair {
    DenoiseApply::prepare(p, amount, 0., c, None)
        .unwrap()
        .stronger
        .unwrap()
}

#[test]
fn effective_radius_and_epsilon_are_both_part_of_the_key() {
    let p = guide();
    let mut c = Calibration::default();
    let first = target(&p, 50., &c);
    let original = first.clone();
    // Slider and calibration differ but produce the exact same filter.
    c.chroma_nr_radius *= 0.5;
    c.chroma_nr_epsilon *= 0.5;
    c.chroma_nr_strength = 0.5;
    assert!(Arc::ptr_eq(&first, &target(&p, 100., &c)));
    c.chroma_nr_radius += 0.01;
    assert!(Arc::ptr_eq(&first, &target(&p, 100., &c)));
    c.chroma_nr_epsilon = f32::from_bits(c.chroma_nr_epsilon.to_bits() + 1);
    let changed = target(&p, 100., &c);
    assert!(!Arc::ptr_eq(&first, &changed));
    c.chroma_nr_radius += 1.;
    let last = target(&p, 100., &c);
    assert!(!Arc::ptr_eq(&changed, &last));
    // Only the latest key survives. In-flight callers still own their data.
    let replay = target(&p, 50., &Calibration::default());
    assert!(!Arc::ptr_eq(&first, &replay));
    assert_eq!(original, replay);
    for (idx, raw) in [&p.raw_cr, &p.raw_cb].into_iter().enumerate() {
        let c = Calibration::default();
        let direct = guided_filter(
            &p.y,
            raw,
            p.qw,
            p.qh,
            (2. * c.chroma_nr_radius).round() as usize,
            2. * c.chroma_nr_epsilon,
            None,
        )
        .unwrap();
        assert!(first.chroma[idx]
            .iter()
            .zip(direct)
            .all(|(a, b)| a.to_bits() == b.to_bits()));
    }
}

#[test]
fn spread_revision_shares_only_equivalent_pairs_on_the_same_guide() {
    let p = guide();
    let c = Calibration::default();
    let render = |amount, global, limit| {
        DenoiseApply::prepare_scoped(
            &p,
            amount,
            0.,
            &c,
            p.full(global),
            super::super::ColorFilter {
                smooth: false,
                limit_spread: limit,
                chroma_pyramid: false,
            },
            None,
        )
        .unwrap()
        .stronger
        .unwrap()
    };
    // Both revisions still operate at the default radius here.
    let narrow = render(26., true, false);
    assert!(Arc::ptr_eq(&narrow, &render(26., true, true)));
    let legacy = render(80., true, false);
    let local = render(80., false, true);
    assert!(!Arc::ptr_eq(&legacy, &local));
    assert!(Arc::ptr_eq(&legacy, &render(80., true, false)));
    let current = render(80., true, true);
    assert_eq!(local, current);
    assert!(Arc::ptr_eq(&current, &render(80., false, true)));
    assert!(!Arc::ptr_eq(&legacy, &current));
    assert_eq!(legacy, render(80., true, false));
    assert_eq!(current, render(80., true, true));
    assert_eq!(p.retained_bytes(), 7 * p.qw * p.qh * size_of::<f32>());
}

#[test]
fn signed_dark_side_with_no_nearby_support_stays_bounded_and_cancellable() {
    let mut p = guide();
    p.y.fill(-0.02);
    p.default_cr.fill(0.0005);
    p.default_cb.fill(-0.0005);
    // A bright surround with no usable raw taps on this signed foreground.
    let mean = vec![0.3; p.y.len()];
    let mut r = vec![0.02; p.y.len()];
    let mut b = vec![-0.01; p.y.len()];
    let stop = AtomicBool::new(true);
    assert!(p
        .limit_spread(&mut r, &mut b, &mean, 8., 1., Some(&stop))
        .is_none());
    assert!(r.iter().all(|&v| v == 0.02));
    // These two targets are respectively less colorful than the default
    // and exactly neutral. The fallback must leave both alone.
    r[..2].copy_from_slice(&[0.0001, 0.]);
    b[..2].fill(0.);
    p.limit_spread(&mut r, &mut b, &mean, 8., 1., None).unwrap();
    assert_eq!(r[..2], [0.0001, 0.]);
    assert_eq!(b[..2], [0., 0.]);
    for (&red, &blue) in r[2..].iter().zip(&b[2..]) {
        assert!((red - 0.0005).abs() < 1e-7 && (blue + 0.0005).abs() < 1e-7);
    }
}

#[test]
fn default_bypass_and_deep_clone_require_only_the_base_guide() {
    let p = guide();
    let mut c = Calibration::default();
    let bytes = p.qw * p.qh * size_of::<f32>();
    for color in [0., 12., 25., f32::NAN] {
        assert!(DenoiseApply::prepare(&p, color, 0., &c, None)
            .unwrap()
            .stronger
            .is_none());
    }
    c.chroma_nr_strength = 0.;
    assert!(DenoiseApply::prepare(&p, 80., 0., &c, None)
        .unwrap()
        .stronger
        .is_none());
    assert_eq!(p.retained_bytes(), 5 * bytes);
    let c = Calibration::default();
    let strong = target(&p, 50., &c);
    assert_eq!(p.retained_bytes(), 7 * bytes);
    let clone = p.clone();
    assert_eq!(p, clone);
    assert_eq!(clone.retained_bytes(), 5 * bytes);
    assert!(!Arc::ptr_eq(&target(&clone, 50., &c), &strong));
    assert_eq!(p, clone);
    let max = LIMIT / size_of::<[f32; 2]>();
    assert!(fits(max, max));
    assert!(!fits(max, max + 1));
    assert!(!fits(usize::MAX, 1));
    // Check capacity rather than length, without touching a large image.
    let cache = Cache::default();
    let oversized = cache
        .get_or_build(Key::new(1., 0.01, 0.), true, None, || {
            Some(Targets::pair([
                Vec::with_capacity(max + 1),
                Vec::with_capacity(max),
            ]))
        })
        .unwrap();
    assert_eq!(Arc::strong_count(&oversized), 1);
    // Three-plane 50 MP pyramid (~37.5 MiB) fits under PYRAMID_LIMIT (48 MiB).
    let mp50_quarter = (8640 / 4) * (5760 / 4);
    assert!(fits_limit(&[mp50_quarter; 3], PYRAMID_LIMIT));
    assert!(!fits_limit(&[mp50_quarter; 3], LIMIT));
}

#[test]
fn mask_and_smoothness_do_not_displace_or_modify_the_global_target() {
    let p = guide();
    let c = Calibration::default();
    let masked = |value| {
        DenoiseApply::prepare_scoped(&p, value, 0., &c, p.full(false), Default::default(), None)
            .unwrap()
            .stronger
            .unwrap()
    };
    let local = masked(60.);
    assert_eq!(Arc::strong_count(&local), 1);
    let base = target(&p, 60., &c);
    assert_eq!(base, local);
    assert!(Arc::ptr_eq(&base, &masked(60.)));
    assert!(!Arc::ptr_eq(&base, &masked(85.)));
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.color_smoothness = 90.;
    let pass = DenoiseApply::prepare(&p, 60., 0., &c, None)
        .unwrap()
        .tune_color(Some(400), ChromaTuning::new(&edit, None), &c, None)
        .unwrap();
    assert_ne!(pass.stronger.as_ref().unwrap(), &base);
    assert!(Arc::ptr_eq(&base, &target(&p, 60., &c)));
    assert_eq!(base, local);
}

#[test]
fn cancelled_or_incomplete_replacements_never_displace_a_valid_pair() {
    let cache = Cache::default();
    let cancel = AtomicBool::new(false);
    let fetch =
        |r, build| cache.get_or_build(Key::new(r as f32, 0.002, 0.), true, Some(&cancel), build);
    let initial = cache
        .get_or_build(Key::new(4., 0.002, 0.), true, None, || {
            Some(Targets::pair([vec![1.], vec![2.]]))
        })
        .unwrap();
    assert!(cache
        .get_or_build(Key::new(5., 0.002, 0.), true, None, || None)
        .is_none());
    assert!(fetch(6, || {
        cancel.store(true, Ordering::Relaxed);
        Some(Targets::pair([vec![3.], vec![4.]]))
    })
    .is_none());
    assert!(cache
        .get_or_build(
            Key::new(4., 0.002, 0.),
            true,
            Some(&cancel),
            || unreachable!()
        )
        .is_none());
    let recovered = cache
        .get_or_build(Key::new(4., 0.002, 0.), true, None, || unreachable!())
        .unwrap();
    assert!(Arc::ptr_eq(&initial, &recovered));
}

#[test]
fn parallel_readers_keep_their_exact_pairs_across_replacement() {
    let cache = Cache::default();
    let both = Barrier::new(2);
    for other in [3, 4] {
        let run = |radius| {
            cache
                .get_or_build(Key::new(radius as f32, 0.01, 0.), true, None, || {
                    // Both misses can make progress without holding the slot lock.
                    both.wait();
                    Some(Targets::pair([vec![radius as f32], vec![1.]]))
                })
                .unwrap()
        };
        let (a, b) = std::thread::scope(|scope| {
            let first = scope.spawn(|| run(3));
            let second = run(other);
            (first.join().unwrap(), second)
        });
        assert_eq!(a.chroma[0], [3.]);
        assert_eq!(b.chroma[0], [other as f32]);
        assert_eq!(Arc::ptr_eq(&a, &b), other == 3);
        let replace = cache
            .get_or_build(Key::new(7., 0.001, 0.), true, None, || {
                Some(Targets::pair([vec![0.], vec![0.]]))
            })
            .unwrap();
        assert_eq!(Arc::strong_count(&replace), 2);
        assert_eq!(a.chroma[0], [3.]);
        assert_eq!(b.chroma[0], [other as f32]);
    }
}

#[test]
fn temporary_targets_stop_after_the_last_tap_without_changing_a_bit() {
    let c = Calibration::default();
    let sample = |x: usize, y: usize| {
        let l = if (2 * y + x) % 47 < 18 { 0.009 } else { 0.7 };
        let t = ((x * 31 + y * 59) % 125) as f32 * 0.002 - 0.13;
        [l + t, l, l - t]
    };
    let p = DenoisePlanes::build((3, 7, 113, 283), [1.7, 1.3], &c, sample, None).unwrap();
    for bottom in [1, 4, 39, 130, 281, 283] {
        let scope = p.scope(false, bottom);
        for radius in [1., 1.01, 3., 6.84, 12., 23.125] {
            let run = |s| p.stronger_target(radius, 0.0002, s, 0.9, None).unwrap();
            let full = run(p.full(false));
            let short = run(scope);
            for (a, b) in full.chroma.iter().zip(short.chroma.iter()) {
                assert_eq!(b.len(), scope.rows * p.qw);
                if bottom < 40 {
                    assert!(b.capacity() < a.capacity());
                }
                assert!(a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()));
            }
        }
    }
    let cancel = AtomicBool::new(true);
    assert!(p
        .stronger_target(4.2, 0.01, p.scope(false, 12), 1., Some(&cancel))
        .is_none());
    assert_eq!(p.retained_bytes(), 5 * p.y.len() * size_of::<f32>());
}

#[test]
fn smoothness_and_transition_share_full_primary_across_pans() {
    let p = guide();
    let c = Calibration::default();
    let mut edit = DevelopSettings::default();
    assert!(edit.upgrade_process());
    edit.smooth_halo_guard = false;
    for (color, smoothness) in [
        (25., 90.),
        (25.01, 80.),
        (29., 0.),
        (32.99, 100.),
        (63., 90.),
    ] {
        edit.color_smoothness = smoothness;
        let run = |scope| {
            let tuning = ChromaTuning::new(&edit, None);
            let mut pass =
                DenoiseApply::prepare_scoped(&p, color, 0., &c, scope, tuning.filter, None)
                    .unwrap()
                    .tune_color(Some(3200), tuning, &c, None)
                    .unwrap();
            pass.align_xtrans(true, Some((147, 99)));
            pass
        };
        let first = run(p.scope(true, 21));
        let retained = (color > 25.).then(|| p.retained_color());
        let last = run(p.scope(true, 99));
        if let Some(weak) = retained {
            let pair = weak.upgrade().expect("pan must reuse the global pair");
            assert_eq!(pair.chroma[0].len(), p.y.len());
        }
        assert!(
            first.stronger.as_ref().unwrap().chroma[0].len()
                < last.stronger.as_ref().unwrap().chroma[0].len()
        );
        for y in 0..21 {
            for x in 0..147 {
                let pixel = [0.017, 0.023, -0.005];
                let result =
                    |pass: &DenoiseApply<'_>| pass.apply_relative(x, y, pixel).map(f32::to_bits);
                assert_eq!(result(&first), result(&last));
            }
        }
        assert_eq!(run(p.scope(true, 21)).stronger, first.stronger);
    }
}

#[test]
fn chroma_pyramid_reuses_global_cache_trims_smoothness_and_stops_on_cancel() {
    let p = guide();
    let c = Calibration::default();
    let mut edit = DevelopSettings::default();
    assert!(edit.upgrade_process());
    assert!(edit.smooth_halo_guard);
    let run = |color: f32, smoothness: f32, scope| {
        let mut e = edit.clone();
        e.color_smoothness = smoothness;
        let tuning = ChromaTuning::new(&e, None);
        DenoiseApply::prepare_scoped(&p, color, 0., &c, scope, tuning.filter, None)
            .unwrap()
            .tune_color(Some(800), tuning, &c, None)
            .unwrap()
    };
    let a = run(60., 50., p.scope(true, 21));
    let retained = p.retained_color();
    let b = run(60., 50., p.scope(true, 99));
    let cached = retained.upgrade().expect("pan reuses cached pyramid");
    assert_eq!(cached.chroma[0].len(), p.y.len());
    assert_eq!(cached.y_bar.as_ref().unwrap().len(), p.y.len());
    assert_eq!(p.retained_bytes(), 8 * p.y.len() * size_of::<f32>());
    assert!(Arc::ptr_eq(a.stronger.as_ref().unwrap(), &cached));
    assert!(Arc::ptr_eq(b.stronger.as_ref().unwrap(), &cached));
    // Non-neutral smoothness trims rows without displacing the global cache.
    let s1 = run(60., 80., p.scope(true, 21));
    let s2 = run(60., 80., p.scope(true, 99));
    assert!(
        s1.stronger.as_ref().unwrap().chroma[0].len()
            < s2.stronger.as_ref().unwrap().chroma[0].len()
    );
    assert!(s1.stronger.as_ref().unwrap().y_bar.is_some());
    assert!(retained.upgrade().is_some());
    for y in 0..21 {
        for x in 0..147 {
            let px = [0.22, 0.20, 0.18];
            assert_eq!(
                s1.apply_relative(x, y, px).map(f32::to_bits),
                s2.apply_relative(x, y, px).map(f32::to_bits)
            );
        }
    }
    let cancel = AtomicBool::new(true);
    let tuning = ChromaTuning::new(&edit, None);
    assert!(
        DenoiseApply::prepare_scoped(&p, 60., 0., &c, p.scope(false, 21), tuning.filter, None)
            .unwrap()
            .tune_color(Some(800), tuning, &c, Some(&cancel))
            .is_none()
    );
}

#[test]
fn cell_purity_suppresses_mixed_boundary_cells_and_keeps_pure_sides_and_thin_lines() {
    let c = Calibration::default();
    // 64x64 full-res => 16x16 quarter-res cells. Put a sharp step at full-res
    // x = 30 so cell i=7 (covering x=28..32) averages 50/50 dark grey and
    // bright yellow leaf, while i=6 and i=8 are pure. Also place a 1-cell
    // thin yellow bar at y=48..52 (j=12) and a diagonal boundary on the right.
    let p = DenoisePlanes::build(
        (0, 0, 64, 64),
        [1.0, 1.0],
        &c,
        |x, y| {
            let mut sum = [0.0f32; 3];
            for dy in 0..4 {
                for dx in 0..4 {
                    let px = x + dx;
                    let py = y + dy;
                    let rgb = if (48..52).contains(&py) || px >= 30 {
                        [0.75, 0.72, 0.08]
                    } else {
                        [0.10, 0.10, 0.10]
                    };
                    for ch in 0..3 {
                        sum[ch] += rgb[ch] / 16.0;
                    }
                }
            }
            sum
        },
        None,
    )
    .unwrap();
    let var = crate::denoise::chroma_variance(crate::denoise::chroma_sensitivity(Some(400)), 0.10);
    let y_inv = ((0.10f32 * 0.10 + 0.004).powi(2) + 0.5 * var).recip();
    let c_inv = ((0.018f32 + 0.075 * 0.10).powi(2) + 24.0 * var).recip();
    // Cell i=7 straddles x=30 (mixed grey + yellow): strongly suppressed.
    assert!(
        crate::denoise::chroma_pyramid::cell_purity(&p, 7, 4, y_inv, c_inv) < 0.05,
        "mixed boundary cell must be flagged"
    );
    // Pure cells on both sides stay 1.0, and the 1-cell thin bar (j=12) stays 1.0.
    assert_eq!(
        crate::denoise::chroma_pyramid::cell_purity(&p, 6, 4, y_inv, c_inv),
        1.0
    );
    assert_eq!(
        crate::denoise::chroma_pyramid::cell_purity(&p, 8, 4, y_inv, c_inv),
        1.0
    );
    assert_eq!(
        crate::denoise::chroma_pyramid::cell_purity(&p, 3, 12, y_inv, c_inv),
        1.0
    );

    // Full V2 Color NR 60 must not leak yellow chroma onto neutral sky at x=29
    // (1 px outside the boundary, inside the contaminated cell i=7!).
    let mut edit = DevelopSettings::default();
    assert!(edit.upgrade_process());
    let tuning = ChromaTuning::new(&edit, None);
    let full = DenoiseApply::prepare_scoped(&p, 60., 0., &c, p.full(false), tuning.filter, None)
        .unwrap()
        .tune_color(Some(400), tuning, &c, None)
        .unwrap();
    let out = full.apply_relative(29, 18, [0.10, 0.10, 0.10]);
    let bleed = (out[0] - out[2]).abs().max((out[1] - out[2]).abs());
    assert!(
        bleed < 0.004,
        "sky pixel 1px outside bright yellow edge bled chroma: {out:?} (bleed={bleed})"
    );
    // Trimmed scope matches full-frame bit-for-bit across the boundary.
    let tuning2 = ChromaTuning::new(&edit, None);
    let trimmed =
        DenoiseApply::prepare_scoped(&p, 60., 0., &c, p.scope(false, 24), tuning2.filter, None)
            .unwrap()
            .tune_color(Some(400), tuning2, &c, None)
            .unwrap();
    assert_eq!(
        trimmed
            .apply_relative(29, 18, [0.10, 0.10, 0.10])
            .map(f32::to_bits),
        out.map(f32::to_bits)
    );
}

#[test]
fn high_iso_coarse_pyramid_clears_medium_scale_mottle_over_textured_luma() {
    let c = Calibration::default();
    // 128x128 full-res (32x32 quarter-res cells) with 16 px chroma blotches
    // (+/-0.03 in R-G) sitting on top of ~15% luma texture (fur/feathers, #658).
    let p = DenoisePlanes::build(
        (0, 0, 128, 128),
        [1.0, 1.0],
        &c,
        |x, y| {
            let luma = 0.15
                + if ((x / 4 + y / 4) % 2) == 0 {
                    0.015
                } else {
                    -0.015
                };
            let phase = ((x as f32) * std::f32::consts::TAU / 16.0).sin()
                * ((y as f32) * std::f32::consts::TAU / 16.0).cos();
            let tint = 0.03 * phase;
            [luma + tint, luma - 0.5 * tint, luma - 0.5 * tint]
        },
        None,
    )
    .unwrap();
    let mut edit = DevelopSettings::default();
    assert!(edit.upgrade_process());
    let run = |iso| {
        let tuning = ChromaTuning::new(&edit, None);
        let pass =
            DenoiseApply::prepare_scoped(&p, 25., 0., &c, p.full(false), tuning.filter, None)
                .unwrap()
                .tune_color(Some(iso), tuning, &c, None)
                .unwrap();
        let mut energy = 0.0f32;
        let mut count = 0usize;
        for y in 24..104 {
            for x in 24..104 {
                let luma = 0.15
                    + if ((x / 4 + y / 4) % 2) == 0 {
                        0.015
                    } else {
                        -0.015
                    };
                let phase = ((x as f32) * std::f32::consts::TAU / 16.0).sin()
                    * ((y as f32) * std::f32::consts::TAU / 16.0).cos();
                let tint = 0.03 * phase;
                let out =
                    pass.apply_relative(x, y, [luma + tint, luma - 0.5 * tint, luma - 0.5 * tint]);
                energy += (out[0] - out[1]).powi(2);
                count += 1;
            }
        }
        (energy / count as f32).sqrt()
    };
    let hi_iso = run(12800);
    let lo_iso = run(400);
    assert!(
        hi_iso < 0.008 && hi_iso < lo_iso * 0.65,
        "high-ISO coarse pyramid should smooth 16px mottle: hi_iso={hi_iso} lo_iso={lo_iso}"
    );
}

#[test]
fn y_bar_scaling_suppresses_bright_to_dark_halo_and_preserves_flat_saturation() {
    let c = Calibration::default();
    let mut edit = DevelopSettings::default();
    assert!(edit.upgrade_process());

    // 1. Bright saturated yellow disc (r=20 px) inside dark neutral surround at ISO 12800.
    let mut p = DenoisePlanes::build(
        (0, 0, 128, 128),
        [1.0, 1.0],
        &c,
        |x, y| {
            let mut sum = [0.0f32; 3];
            for dy in 0..4 {
                for dx in 0..4 {
                    let fx = (x + dx) as f32 - 64.0;
                    let fy = (y + dy) as f32 - 64.0;
                    let rgb = if fx * fx + fy * fy <= 20.0 * 20.0 {
                        [0.55, 0.36, 0.04]
                    } else {
                        [0.008, 0.008, 0.008]
                    };
                    for ch in 0..3 {
                        sum[ch] += rgb[ch] / 16.0;
                    }
                }
            }
            sum
        },
        None,
    )
    .unwrap();
    p.set_noise_model(crate::denoise::NoiseModel::from_iso(Some(12800)));
    let tuning = ChromaTuning::new(&edit, None);
    let pass = DenoiseApply::prepare_scoped(&p, 25., 0., &c, p.full(false), tuning.filter, None)
        .unwrap()
        .tune_color(Some(12800), tuning, &c, None)
        .unwrap();
    // Dark neutral eyeliner pixels 2..5 px outside the bright yellow disc must stay
    // tightly bounded instead of glowing bright red with clipped blue.
    for x in 86..90 {
        let out = pass.apply_relative(x, 64, [0.008, 0.008, 0.008]);
        let spread = (out[0] - out[2]).abs().max((out[0] - out[1]).abs());
        assert!(
            spread < 0.014,
            "bright-to-dark chroma halo at x={x}: out={out:?} spread={spread:.4}"
        );
    }

    // 2. Flat noisy saturated patch (sigma/Y ~ 0.45): 1.5*sigma dead zone must
    //    keep mean chroma loss <= 2%.
    let base_rgb = [0.16f32, 0.10, 0.04];
    let base_y = (base_rgb[0] + 2.0 * base_rgb[1] + base_rgb[2]) * 0.25;
    let base_cr = base_rgb[0] - base_y;
    let base_cb = base_rgb[2] - base_y;
    let base_mag = (base_cr * base_cr + base_cb * base_cb).sqrt();
    let model = crate::denoise::NoiseModel::from_iso(Some(12800));
    let sig = model.sigma(base_y);
    let noisy_px = |x: usize, y: usize| -> [f32; 3] {
        let mut s = (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663);
        let mut g = || {
            let mut acc = 0.0f32;
            for _ in 0..4 {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                acc += ((s >> 8) as f32) / (1u32 << 24) as f32 - 0.5;
            }
            acc * (12.0f32 / 4.0).sqrt() * sig
        };
        [base_rgb[0] + g(), base_rgb[1] + g(), base_rgb[2] + g()]
    };
    let mut fp = DenoisePlanes::build(
        (0, 0, 96, 96),
        [1.0, 1.0],
        &c,
        |x, y| {
            let mut sum = [0.0f32; 3];
            for dy in 0..4 {
                for dx in 0..4 {
                    let rgb = noisy_px(x + dx, y + dy);
                    for ch in 0..3 {
                        sum[ch] += rgb[ch] / 16.0;
                    }
                }
            }
            sum
        },
        None,
    )
    .unwrap();
    fp.set_noise_model(model);
    let tuning2 = ChromaTuning::new(&edit, None);
    let fpass =
        DenoiseApply::prepare_scoped(&fp, 25., 0., &c, fp.full(false), tuning2.filter, None)
            .unwrap()
            .tune_color(Some(12800), tuning2, &c, None)
            .unwrap();
    let (mut sum_cr, mut sum_cb, mut cnt) = (0.0f32, 0.0f32, 0usize);
    for y in 16..80 {
        for x in 16..80 {
            let out = fpass.apply_relative(x, y, noisy_px(x, y));
            let y_out = (out[0] + 2.0 * out[1] + out[2]) * 0.25;
            sum_cr += out[0] - y_out;
            sum_cb += out[2] - y_out;
            cnt += 1;
        }
    }
    let mean_cr = sum_cr / cnt as f32;
    let mean_cb = sum_cb / cnt as f32;
    let out_mag = (mean_cr * mean_cr + mean_cb * mean_cb).sqrt();
    let loss = 1.0 - out_mag / base_mag;
    assert!(
        loss <= 0.02,
        "flat noisy color lost {:.2}% saturation (limit 2%): out_mag={out_mag:.5} base_mag={base_mag:.5}",
        loss * 100.0
    );
}
