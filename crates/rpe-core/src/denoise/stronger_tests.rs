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
        assert!(first[idx]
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
            global,
            super::super::ColorFilter {
                smooth: false,
                limit_spread: limit,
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
            Some([Vec::with_capacity(max + 1), Vec::with_capacity(max)])
        })
        .unwrap();
    assert_eq!(Arc::strong_count(&oversized), 1);
}

#[test]
fn mask_and_smoothness_do_not_displace_or_modify_the_global_target() {
    let p = guide();
    let c = Calibration::default();
    let masked = |value| {
        DenoiseApply::prepare_scoped(&p, value, 0., &c, false, Default::default(), None)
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
            Some([vec![1.], vec![2.]])
        })
        .unwrap();
    assert!(cache
        .get_or_build(Key::new(5., 0.002, 0.), true, None, || None)
        .is_none());
    assert!(fetch(6, || {
        cancel.store(true, Ordering::Relaxed);
        Some([vec![3.], vec![4.]])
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
                    Some([vec![radius as f32], vec![1.]])
                })
                .unwrap()
        };
        let (a, b) = std::thread::scope(|scope| {
            let first = scope.spawn(|| run(3));
            let second = run(other);
            (first.join().unwrap(), second)
        });
        assert_eq!(a[0], [3.]);
        assert_eq!(b[0], [other as f32]);
        assert_eq!(Arc::ptr_eq(&a, &b), other == 3);
        let replace = cache
            .get_or_build(Key::new(7., 0.001, 0.), true, None, || {
                Some([vec![0.], vec![0.]])
            })
            .unwrap();
        assert_eq!(Arc::strong_count(&replace), 2);
        assert_eq!(a[0], [3.]);
        assert_eq!(b[0], [other as f32]);
    }
}
