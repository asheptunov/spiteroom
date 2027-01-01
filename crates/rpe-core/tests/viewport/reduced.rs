use super::*;

#[test]
fn adjacent_reduced_tiles_match_direct_preview_on_odd_sized_sensor() {
    let mut raw = mosaic();
    raw.metadata.crop_area = Some([4, 6, 181, 119]);
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.exposure = 0.75;
    s.contrast = -20.;
    let cpu = CpuRenderer::default();

    for orientation in [Orientation::Normal, Orientation::MirrorHorizontalRotate90] {
        raw.metadata.orientation = orientation;
        for scale in [2, 3, 5] {
            let full = cpu
                .render(
                    &raw,
                    &s,
                    &RenderParams {
                        downsample: scale,
                        region: None,
                    },
                )
                .unwrap()
                .image;
            let middle = full.width / 2;
            for window in [
                (0, 0, middle, full.height),
                (middle, 0, full.width - middle, full.height),
            ] {
                let tile = viewport::render_reduced(&cpu, &raw, &s, window, scale, None)
                    .unwrap()
                    .unwrap();
                compare_rows(&full, &tile, window);
            }
        }
    }
}

#[test]
fn reduced_tiles_reject_crop_and_respect_cancellation() {
    let raw = mosaic();
    let cpu = CpuRenderer::default();
    let mut s = settings();
    let window = (0, 0, 10, 10);
    let stopped = AtomicBool::new(true);
    assert!(
        viewport::render_reduced(&cpu, &raw, &s, window, 2, Some(&stopped))
            .unwrap()
            .is_none()
    );
    assert!(viewport::render_reduced(&cpu, &raw, &s, window, 0, None).is_err());
    s.crop = Some(Crop {
        x: 0.1,
        width: 0.9,
        ..Default::default()
    });
    assert!(viewport::render_reduced(&cpu, &raw, &s, window, 2, None).is_err());
}
