use super::*;
use crate::render::{manual::ManualNr, tests::synth_raw, viewport};
use crate::{CpuRenderer, DecodedRaw, DevelopSettings, RenderParams};
use std::sync::atomic::Ordering;

fn source() -> (DecodedRaw, DevelopSettings) {
    let raw = synth_raw(200, 160, 4095, [1.7, 1., 1.2, 1.], None, |x, y| {
        (200 + (x * 47 + y * 37 + x * y) % 450) as u16
    });
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.luma_nr = 70.;
    (raw, s)
}

fn prepare(
    head: &WorkingImage,
    raw: &DecodedRaw,
    s: &DevelopSettings,
    local: Option<f32>,
) -> Plane {
    let cpu = CpuRenderer::default();
    let pass = ManualNr::prepare(head, raw, s, &cpu.calibration, local, None).unwrap();
    let Some(ManualNr::Native {
        luma: Some(plane), ..
    }) = pass
    else {
        panic!("expected native Luminance correction");
    };
    plane
}

#[test]
fn color_and_masks_can_borrow_the_global_plane_on_its_original_head() {
    let (raw, mut s) = source();
    let cpu = CpuRenderer::default();
    let params = viewport::params(&raw, &s, (78, 59, 37, 29)).unwrap();
    let head = cpu
        .working_image_for_settings(&raw, &params, &s, None)
        .unwrap();
    let first = prepare(&head, &raw, &s, None);
    s.color_nr = 64.;
    s.exposure = 1.;
    assert!(Arc::ptr_eq(&first, &prepare(&head, &raw, &s, Some(70.))));
    assert!(!Arc::ptr_eq(&first, &prepare(&head, &raw, &s, Some(100.))));
    assert!(Arc::ptr_eq(&first, &prepare(&head, &raw, &s, None)));
    let cloned = head.clone();
    assert_eq!(head, cloned);
    assert!(!Arc::ptr_eq(&first, &prepare(&cloned, &raw, &s, None)));
    s.ai_denoise.enabled = true;
    s.ai_denoise.amount = 80.;
    assert!(
        ManualNr::prepare(&head, &raw, &s, &cpu.calibration, None, None)
            .unwrap()
            .is_none()
    );
    s.ai_denoise.amount = 0.;
    assert!(Arc::ptr_eq(&first, &prepare(&head, &raw, &s, None)));
    let mut previous = first;
    for i in 0..5 {
        match i {
            0 => s.luma_nr += 0.5,
            1 => s.luma_detail += 1.,
            2 => s.luma_contrast += 1.,
            3 => s.smooth_bayer_shadows = !s.smooth_bayer_shadows,
            _ => s.smooth_mottling = !s.smooth_mottling,
        }
        let next = prepare(&head, &raw, &s, None);
        assert!(!Arc::ptr_eq(&previous, &next));
        assert_eq!(Arc::strong_count(&previous), 1);
        previous = next;
    }
}

#[test]
fn cancelled_misses_do_not_disturb_the_previous_correction() {
    let (_, s) = source();
    let key = Key {
        gains: [1f32.to_bits(); 2],
        controls: Luminance::new(&s, None),
        spectrum: dct::Spectrum::Bayer,
        minor: V2Minor::LATEST,
    };
    let cache = Cache::default();
    let flag = AtomicBool::new(false);
    let first = cache
        .get_or_build(key, true, None, || Some(vec![1.]))
        .unwrap();
    let other = Key {
        spectrum: dct::Spectrum::White,
        ..key
    };
    assert!(cache
        .get_or_build(other, true, Some(&flag), || {
            flag.store(true, Ordering::Relaxed);
            Some(vec![2.])
        })
        .is_none());
    assert!(cache
        .get_or_build(key, true, Some(&flag), || unreachable!())
        .is_none());
    let different = Key {
        gains: [2f32.to_bits(); 2],
        ..key
    };
    assert!(cache.get_or_build(different, true, None, || None).is_none());
    assert!(Arc::ptr_eq(
        &first,
        &cache
            .get_or_build(key, true, None, || unreachable!())
            .unwrap()
    ));
}

#[test]
fn whole_frames_and_oversize_allocations_are_not_retained() {
    let (raw, s) = source();
    let cpu = CpuRenderer::default();
    let full = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
        .unwrap();
    let plane = prepare(&full, &raw, &s, None);
    assert_eq!(Arc::strong_count(&plane), 1);
    let key = Key {
        gains: [1f32.to_bits(); 2],
        controls: Luminance::new(&s, None),
        spectrum: dct::Spectrum::Bayer,
        minor: V2Minor::LATEST,
    };
    let cache = Cache::default();
    let large = cache
        .get_or_build(key, true, None, || {
            Some(Vec::with_capacity(MAX_SAMPLES + 1))
        })
        .unwrap();
    assert_eq!(Arc::strong_count(&large), 1);
}

#[test]
fn concurrent_misses_share_one_finished_plane_and_never_wait_on_workers_under_lock() {
    let (_, s) = source();
    let key = Key {
        gains: [1f32.to_bits(); 2],
        controls: Luminance::new(&s, None),
        spectrum: dct::Spectrum::Bayer,
        minor: V2Minor::LATEST,
    };
    let cache = Cache::default();
    let gate = std::sync::Barrier::new(2);
    let run = || {
        cache
            .get_or_build(key, true, None, || {
                gate.wait();
                Some(vec![2.])
            })
            .unwrap()
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(run);
        let first = run();
        assert!(Arc::ptr_eq(&first, &other.join().unwrap()));
    });
}
