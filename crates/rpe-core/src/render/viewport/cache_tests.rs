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
    s.balance_xtrans_guide = false;
    assert!(!cache.matches(&cpu, &raw, &p, &s));
    compare(&mut cache, &cpu, &raw, &s, (123, 66, 69, 53));
    s.balance_xtrans_guide = true;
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
    assert!(crate::render::build_working(
        &raw,
        &q,
        Some(&flag),
        &cpu.calibration,
        Default::default(),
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

#[test]
fn native_strong_color_follows_the_guide_across_pans_edits_and_masks() {
    let cpu = CpuRenderer::default();
    let first = (7, 11, 63, 49);
    let second = (137, 121, 63, 49);
    let bytes = 259usize.div_ceil(4) * 199usize.div_ceil(4) * size_of::<f32>();
    for xtrans in [false, true] {
        let raw = source(xtrans);
        for v2 in [false, true] {
            let base_planes = if v2 && !xtrans { 6 } else { 5 };
            let extra_planes = if v2 { 3 } else { 2 };
            let mut cache = NativeHeadCache::default();
            let mut s = DevelopSettings::default();
            if v2 {
                s.upgrade_process();
            }
            let p = params(&raw, &s, first).unwrap();
            let head = cache.prepare(&cpu, &raw, &p, &s, None).unwrap();
            assert_eq!(head.native_guide_bytes(), base_planes * bytes);
            let fit = cpu
                .working_image_for_settings(
                    &raw,
                    &RenderParams {
                        downsample: 3,
                        region: None,
                    },
                    &s,
                    None,
                )
                .unwrap();
            assert_eq!(fit.native_guide_bytes(), 0);
            s.color_nr = 60.;
            compare(&mut cache, &cpu, &raw, &s, first);
            let head = &cache.head.as_ref().unwrap().1;
            assert_eq!(
                head.native_guide_bytes(),
                (base_planes + extra_planes) * bytes
            );
            let pair = head.denoise.as_ref().unwrap().retained_color();
            s.exposure = 1.;
            s.luma_nr = 35.;
            s.set_edge_demosaic(true);
            compare(&mut cache, &cpu, &raw, &s, second);
            assert!(pair.upgrade().is_some());
            let mut mask = Mask::from_geometry(MaskGeometry::Rect {
                min: [0.1, 0.2],
                max: [0.9, 0.8],
                feather: 0.3,
            });
            mask.adjustments.noise = 85.;
            s.masks.push(mask);
            s.color_smoothness = 80.;
            compare(&mut cache, &cpu, &raw, &s, first);
            assert!(pair.upgrade().is_some());
            s.color_nr = 61.;
            compare(&mut cache, &cpu, &raw, &s, second);
            assert!(pair.upgrade().is_none());
            let head = &cache.head.as_ref().unwrap().1;
            assert_eq!(
                head.native_guide_bytes(),
                (base_planes + extra_planes) * bytes
            );
            let latest = head.denoise.as_ref().unwrap().retained_color();
            let replacement = source(xtrans);
            let stop = AtomicBool::new(true);
            assert!(cache
                .prepare(&cpu, &replacement, &p, &s, Some(&stop))
                .is_none());
            assert!(latest.upgrade().is_none());
        }
    }
}

#[test]
fn progressive_color_reuses_a_prefix_and_grows_without_changing_pixels() {
    let cpu = CpuRenderer::default();
    let raw = Arc::new(synth_raw(
        144,
        1500,
        4095,
        [1.6, 1., 1.2, 1.],
        None,
        |x, y| ((x * 71 + y * 43 + x * y * 29) % 2400) as u16,
    ));
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let mut progressive = NativeHeadCache::progressive_preview();
    let mut full = NativeHeadCache::default();
    let check = |cache: &mut NativeHeadCache, window| {
        let params = params(&raw, &settings, window).unwrap();
        let head = cache.prepare(&cpu, &raw, &params, &settings, None).unwrap();
        let image = render_checked(&cpu, head, &raw, &settings, window, None)
            .unwrap()
            .unwrap();
        let planes = head.denoise.as_ref().unwrap();
        (
            image,
            head.native_guide_bytes(),
            planes.retained_color(),
            planes.guide_allocation(),
        )
    };

    let first = (20, 22, 87, 68);
    let (image, bytes, color, guide) = check(&mut progressive, first);
    let (expected, full_bytes, _, _) = check(&mut full, first);
    assert_eq!(image, expected);
    assert!(bytes < full_bytes);
    let pan = (40, 70, 87, 68);
    let (image, _, reused, same_guide) = check(&mut progressive, pan);
    assert_eq!(image, check(&mut full, pan).0);
    assert!(color.ptr_eq(&reused));
    assert_eq!(guide, same_guide);

    let farther = (43, 720, 87, 68);
    let (image, bytes, grown, same_guide) = check(&mut progressive, farther);
    assert_eq!(image, check(&mut full, farther).0);
    assert_eq!(guide, same_guide);
    assert!(color.upgrade().is_none());
    assert!(grown.upgrade().is_some());
    assert_eq!(bytes, full_bytes);
}
