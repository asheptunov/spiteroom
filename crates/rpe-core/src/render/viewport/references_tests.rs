use super::*;
use crate::develop::{BrushStroke, MaskGeometry, StrokePoint};
use crate::render::tests::synth_raw;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

fn key(exposure: f32) -> Key {
    Key {
        scale: 1,
        global: DevelopSettings {
            exposure,
            ..Default::default()
        },
        haze: [false; 3],
        calibration: Calibration::default(),
        profile: None,
        look: None,
    }
}

fn fill(request: &Request, samples: &mut ReferenceSamples) -> Result<Option<()>> {
    for &point in &request.points {
        samples.entry(point).or_insert([
            request.key.global.exposure,
            point.0 as f32,
            point.1 as f32,
        ]);
    }
    Ok(Some(()))
}

#[test]
fn point_changes_reuse_completed_samples_and_release_deleted_strokes() {
    let cache = ReferenceCache::default();
    let a = (4, 7);
    let b = (8, 9);
    let c = (12, 13);
    let first = cache
        .resolve_samples(key(1.), [a, b].into(), None, fill)
        .unwrap()
        .unwrap();
    let again = cache
        .resolve_samples(key(1.), [a, b].into(), None, |_, _| panic!("cache miss"))
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    let next = cache
        .resolve_samples(key(1.), [b, c].into(), None, |request, samples| {
            assert_eq!(samples.len(), 1);
            assert_eq!(samples[&b], first[&b]);
            fill(request, samples)
        })
        .unwrap()
        .unwrap();
    assert!(next.contains_key(&c) && !next.contains_key(&a));
    assert!(first.contains_key(&a));
    let stop = AtomicBool::new(false);
    assert!(cache
        .resolve_samples(key(2.), [a, b].into(), Some(&stop), |_, samples| {
            samples.insert(a, [0.; 3]);
            stop.store(true, Ordering::Relaxed);
            Ok(None)
        })
        .unwrap()
        .is_none());
    assert!(cache.0.lock().unwrap().as_ref().unwrap().samples.is_empty());
    assert!(cache
        .resolve_samples(key(2.), Points::new(), None, |_, _| panic!(
            "empty recipe built samples"
        ))
        .unwrap()
        .unwrap()
        .is_empty());
    assert!(cache.0.lock().unwrap().is_none());
}

#[test]
fn overlapping_builds_do_not_hold_lock_or_publish_old_generations() {
    let cache = ReferenceCache::default();
    let point = (4, 7);
    let replacement = (8, 9);
    std::thread::scope(|scope| {
        let cache = &cache;
        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let old = scope.spawn(move || {
            cache
                .resolve_samples(key(1.), [point].into(), None, |request, samples| {
                    entered_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                    fill(request, samples)
                })
                .unwrap()
                .unwrap()
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        scope.spawn(move || {
            cache
                .resolve_samples(key(1.), Points::new(), None, fill)
                .unwrap()
                .unwrap();
            let newer = cache
                .resolve_samples(key(1.), [replacement].into(), None, fill)
                .unwrap()
                .unwrap();
            done_tx.send(newer).unwrap();
        });
        // Always release the first thread, including when detecting a lock
        // regression, so a failing test cannot strand a worker.
        let newer = done_rx.recv_timeout(Duration::from_secs(5));
        resume_tx.send(()).unwrap();
        let newer = newer.expect("cache lock held during sample build");
        assert_eq!(old.join().unwrap()[&point][0], 1.);
        let latest = cache
            .resolve_samples(key(1.), [replacement].into(), None, |_, _| {
                panic!("stale generation displaced cache")
            })
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&newer, &latest));
        assert!(latest.contains_key(&replacement));
        assert!(!latest.contains_key(&point));
    });
}

fn source() -> (DecodedRaw, DevelopSettings) {
    let raw = synth_raw(144, 108, 4095, [1., 1., 1., 1.], None, |x, y| {
        (250 + (x * 47 + y * 37 + x * y) % 2200) as u16
    });
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    let mut mask = Mask::from_geometry(MaskGeometry::Brush {
        strokes: vec![BrushStroke {
            points: vec![
                StrokePoint {
                    pos: [0.05, 0.2],
                    pressure: 1.,
                },
                StrokePoint {
                    pos: [0.85, 0.8],
                    pressure: 1.,
                },
            ],
            size: 0.12,
            feather: 0.5,
            flow: 0.9,
            density: 1.,
            erase: false,
            auto_mask: true,
        }],
    });
    mask.adjustments.exposure = 0.5;
    s.masks.push(mask);
    (raw, s)
}

fn resolve(
    cache: &ReferenceCache,
    cpu: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    s: &DevelopSettings,
    selected: Option<usize>,
) -> Arc<ReferenceSamples> {
    let pipeline = DisplayPipeline::new(raw, s, cpu).unwrap();
    cache
        .resolve(cpu, head, raw, s, &pipeline, selected, None)
        .unwrap()
        .unwrap()
}

#[test]
fn separate_overlay_and_photo_keep_one_reference_snapshot() {
    let (raw, mut s) = source();
    let cpu = CpuRenderer::default();
    s.masks[0].adjustments = Default::default();
    let mut other = Mask::from_geometry(MaskGeometry::Rect {
        min: [0., 0.],
        max: [1., 1.],
        feather: 0.,
    });
    other.adjustments.exposure = -0.5;
    s.masks.push(other);
    let window = (77, 45, 30, 40);
    let p = params(&raw, &s, window).unwrap();
    let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
    assert!(mask_preview::needs_separate(&head, &s, &s.masks[0]));
    let first = resolve(&head.auto_mask_references, &cpu, &head, &raw, &s, Some(0));
    assert_eq!(first.len(), 1);
    let transform = |src: &[f32], dst: &mut [f32]| {
        dst.copy_from_slice(src);
        Ok(())
    };
    for convert in [None, Some(&transform as &OutputTransform<'_>)] {
        let overlay = render_mask_checked(&cpu, &head, &raw, &s, (window, 0), convert, None)
            .unwrap()
            .unwrap();
        assert_eq!(overlay.screen.is_some(), convert.is_some());
        let next = resolve(&head.auto_mask_references, &cpu, &head, &raw, &s, Some(0));
        assert!(Arc::ptr_eq(&first, &next));
    }
}

#[test]
fn active_masked_dehaze_sign_invalidates_reference_generation() {
    let (raw, mut s) = source();
    let cpu = CpuRenderer::default();
    s.v2_minor = crate::V2Minor::V2_1;
    crate::develop::set_spatial_dehaze(&mut s, true);
    s.dehaze = -20.;
    let p = params(&raw, &s, (77, 45, 30, 40)).unwrap();
    let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
    let first = resolve(&head.auto_mask_references, &cpu, &head, &raw, &s, None);
    s.masks[0].adjustments.dehaze = 40.;
    let second = resolve(&head.auto_mask_references, &cpu, &head, &raw, &s, None);
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(
        second,
        resolve(&ReferenceCache::default(), &cpu, &head, &raw, &s, None)
    );
}

#[test]
fn rebound_profile_with_same_id_cannot_reuse_prior_reference_colors() {
    use crate::dcp::{CameraInput, CameraProfile, CameraWhite, ProfileId, ResolvedProfile};
    use crate::metadata::IDENTITY_COLOR_MATRIX;
    let (raw, mut s) = source();
    let id = ProfileId::from_sha256([0xab; 32]);
    s.profile = Profile::Dcp(id);
    let bind = |offset| CpuRenderer {
        dcp: Some(Arc::new(
            ResolvedProfile::new(
                id,
                CameraProfile {
                    unique_camera_model: "Synthetic".into(),
                    name: "Synthetic".into(),
                    copyright: None,
                    calibration_signature: None,
                    embed_policy: None,
                    primary: crate::dcp::Calibration {
                        illuminant: 21,
                        color_matrix: IDENTITY_COLOR_MATRIX,
                        forward_matrix: Some(color::WorkingSpace::LinearProPhoto.to_xyz_matrix()),
                        hue_sat_map: None,
                    },
                    secondary: None,
                    baseline_exposure_offset: Some(offset),
                    look_table: None,
                    tone_curve: None,
                },
                CameraInput::new("Synthetic".into(), CameraWhite::Neutral([1.; 3])),
                &raw,
            )
            .unwrap(),
        )),
        ..Default::default()
    };
    let a = bind(-0.5);
    let b = bind(0.5);
    let p = params(&raw, &s, (77, 45, 30, 40)).unwrap();
    let head = a.working_image_for_settings(&raw, &p, &s, None).unwrap();
    let first = resolve(&head.auto_mask_references, &a, &head, &raw, &s, None);
    let second = resolve(&head.auto_mask_references, &b, &head, &raw, &s, None);
    assert_ne!(first, second);
    assert_eq!(
        second,
        resolve(&ReferenceCache::default(), &b, &head, &raw, &s, None)
    );
}
