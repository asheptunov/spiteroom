use super::*;
use crate::develop::{Crop, LocalAdjustments, Mask, MaskComponent, MaskGeometry};
use crate::metadata::Orientation;
use crate::render::tests::{synth_raw, XTRANS};
use crate::render::viewport::{params, render_checked, Window};

fn source(xtrans: bool) -> Arc<DecodedRaw> {
    let mut raw = synth_raw(
        263,
        205,
        4095,
        [1.6, 1., 1.2, 1.],
        Some([1, 2, 259, 199]),
        |x, y| ((x * 71 + y * 43 + (x * y) % 47) % 2400) as u16,
    );
    if xtrans {
        raw.metadata.cfa_pattern = XTRANS.into();
    }
    raw.metadata.black_levels = vec![128.; if xtrans { 36 } else { 4 }];
    Arc::new(raw)
}

fn compare(
    cache: &mut NativeHeadCache,
    cpu: &CpuRenderer,
    raw: &Arc<DecodedRaw>,
    s: &DevelopSettings,
    window: Window,
) -> *const f32 {
    let p = params(raw, s, window).unwrap();
    let fresh = cpu.working_image_for_settings(raw, &p, s, None).unwrap();
    let cached = cache.prepare(cpu, raw, &p, s, None).unwrap();
    assert_eq!(cached.camera_rgb(), fresh.camera_rgb());
    assert_eq!(cached.denoise, fresh.denoise);
    let guide = cached.denoise.as_ref().unwrap().guide_allocation();
    let render = |h| {
        render_checked(cpu, h, raw, s, window, None)
            .unwrap()
            .unwrap()
    };
    assert_eq!(render(cached), render(&fresh));
    assert!(cache.pending.is_none() && cache.matches(cpu, raw, &p, s));
    guide
}

#[test]
fn pan_support_and_crop_reuse_the_guide_byte_for_byte() {
    let cpu = CpuRenderer::default();
    for raw in [source(false), source(true)] {
        let mut cache = NativeHeadCache::default();
        let mut s = DevelopSettings::default();
        s.upgrade_process();
        let start = (0, 0, 61, 47);
        let first = compare(&mut cache, &cpu, &raw, &s, start);
        let p = params(&raw, &s, start).unwrap();
        let cam = cache.head.as_ref().unwrap().1.camera_rgb().as_ptr();
        s.exposure = 1.;
        let hit = cache.prepare(&cpu, &raw, &p, &s, None).unwrap();
        assert_eq!(cam, hit.camera_rgb().as_ptr());
        for (edge, luma, sharp, color) in [
            (false, 35., 0., 25.),
            (true, 100., 40., 60.),
            (false, 0., 40., 0.),
        ] {
            s.set_edge_demosaic(edge);
            s.luma_nr = luma;
            s.sharpen.amount = sharp;
            s.color_nr = color;
            assert_eq!(
                first,
                compare(&mut cache, &cpu, &raw, &s, (198, 152, 61, 47))
            );
        }
        s.orientation = Some(Orientation::Rotate90);
        s.crop = Some(Crop {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
            angle: 3.,
        });
        s.float_sharpen = true;
        s.masks.push(Mask {
            name: None,
            components: vec![MaskComponent::new(MaskGeometry::Rect {
                min: [0.25, 0.2],
                max: [0.85, 0.72],
                feather: 0.35,
            })],
            adjustments: LocalAdjustments {
                noise: 80.,
                ..Default::default()
            },
            opacity: 0.7,
            invert: false,
        });
        assert_eq!(first, compare(&mut cache, &cpu, &raw, &s, (23, 34, 61, 47)));
    }
}

#[test]
fn same_metadata_cannot_cross_sources_or_in_place_edits() {
    let cpu = CpuRenderer::default();
    let mut cache = NativeHeadCache::default();
    let mut a = source(false);
    let s = DevelopSettings::default();
    let window = (17, 21, 52, 70);
    let p = params(&a, &s, window).unwrap();
    compare(&mut cache, &cpu, &a, &s, window);
    assert_eq!(Arc::strong_count(&a), 1);
    Arc::make_mut(&mut a).samples.fill(700);
    assert!(!cache.matches(&cpu, &a, &p, &s));
    compare(&mut cache, &cpu, &a, &s, window);
    let b = source(false);
    assert_eq!(a.metadata, b.metadata);
    assert!(!cache.matches(&cpu, &b, &p, &s));
    compare(&mut cache, &cpu, &b, &s, window);
    assert_eq!(Arc::weak_count(&a), 0);
    drop(b);
    assert!(cache.source.upgrade().is_none());
}

#[test]
fn guide_changes_and_unsupported_views_evict_incompatible_planes() {
    let mut cpu = CpuRenderer::default();
    let mut cache = NativeHeadCache::default();
    let raw = source(true);
    let mut s = DevelopSettings::default();
    let w = (19, 27, 69, 53);
    let p = params(&raw, &s, w).unwrap();
    compare(&mut cache, &cpu, &raw, &s, w);
    s.upgrade_process();
    assert!(!cache.matches(&cpu, &raw, &p, &s));
    compare(&mut cache, &cpu, &raw, &s, w);
    s.signed_color_guide = false;
    assert!(!cache.matches(&cpu, &raw, &p, &s));
    compare(&mut cache, &cpu, &raw, &s, w);
    cpu.calibration.chroma_nr_radius += 1.;
    assert!(!cache.matches(&cpu, &raw, &p, &s));
    compare(&mut cache, &cpu, &raw, &s, w);
    cpu.calibration.chroma_nr_epsilon *= 2.;
    assert!(!cache.matches(&cpu, &raw, &p, &s));
    compare(&mut cache, &cpu, &raw, &s, w);
    s.ai_denoise.enabled = true;
    assert!(cache.prepare(&cpu, &raw, &p, &s, None).is_none());
    assert!(cache.head.is_none() && cache.pending.is_none());
    s.ai_denoise.enabled = false;
    compare(&mut cache, &cpu, &raw, &s, w);
    assert!(cache
        .prepare(&cpu, &raw, &RenderParams::full(), &s, None)
        .is_none());
    assert!(cache.head.is_none() && cache.pending.is_none());
}

#[test]
fn cancellation_never_promotes_a_partial_or_foreign_head() {
    let cpu = CpuRenderer::default();
    let mut cache = NativeHeadCache::default();
    let raw = source(false);
    let s = DevelopSettings::default();
    let flag = AtomicBool::new(true);
    let w = (41, 52, 61, 47);
    let p = params(&raw, &s, w).unwrap();
    let first = compare(&mut cache, &cpu, &raw, &s, w);
    assert!(cache.prepare(&cpu, &raw, &p, &s, Some(&flag)).is_none());
    // Interrupt after the previous camera buffer has already been released.
    cache.pending = cache.head.take().unwrap().1.denoise;
    let other = (122, 63, 61, 47);
    let q = params(&raw, &s, other).unwrap();
    assert!(crate::render::build_working::<false>(
        &raw,
        &q,
        Some(&flag),
        &cpu.calibration,
        false,
        &mut cache.pending
    )
    .is_none());
    assert_eq!(first, compare(&mut cache, &cpu, &raw, &s, other));
    let replacement = source(false);
    assert!(cache
        .prepare(&cpu, &replacement, &p, &s, Some(&flag))
        .is_none());
    assert!(cache.head.is_none() && cache.pending.is_none());
    compare(&mut cache, &cpu, &replacement, &s, w);
}
