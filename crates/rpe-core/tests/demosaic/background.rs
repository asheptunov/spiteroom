use super::*;

#[test]
fn zoom_background_groups_complete_blocks_and_preserves_the_source_head() {
    let cpu = CpuRenderer::default();
    for pattern in ["RGGB", XTRANS] {
        let raw = mosaic(pattern, feather);
        let params = |downsample| RenderParams {
            downsample,
            region: None,
        };
        let settings = selected();
        let build = |p| {
            cpu.working_image_for_settings(&raw, &p, &settings, None)
                .unwrap()
        };
        let fit = build(params(5));
        let original = fit.clone();
        let (scale, small) = fit.zoom_background(11, None).unwrap();
        assert_eq!(scale, 15);
        let direct = build(params(scale));
        assert_eq!((small.width, small.height), (direct.width, direct.height));
        for (a, b) in small.camera_rgb().iter().zip(direct.camera_rgb()) {
            for c in 0..3 {
                assert!((a[c] - b[c]).abs() < 0.00001);
            }
        }
        assert_eq!(fit, original);
        assert!(small.matches_demosaic(&raw, &settings));
        assert!(fit
            .zoom_background(6, Some(&AtomicBool::new(true)))
            .is_none());
        assert!(fit.zoom_background(5, None).is_none());
        assert!(fit.zoom_background(usize::MAX, None).is_none());
        assert!(fit.zoom_background(1000, None).is_none());
        assert!(build(params(1)).zoom_background(6, None).is_none());
        assert!(build(RenderParams {
            region: Some((0, 0, 60, 60)),
            downsample: 2
        })
        .zoom_background(6, None)
        .is_none());
        assert!(cpu
            .working_image(&raw, &params(3), None)
            .unwrap()
            .zoom_background(6, None)
            .is_none());
    }
}
