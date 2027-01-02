use super::*;
use rpe_core::{render::render_mask_preview, StrokePoint};
use std::sync::Arc;

fn hard_edge() -> DecodedRaw {
    let mut raw = mosaic();
    raw.width = 775;
    raw.height = 263;
    raw.metadata.width = raw.width as u32;
    raw.metadata.height = raw.height as u32;
    raw.metadata.crop_area = Some([4, 6, 765, 251]);
    raw.samples = (0..raw.width * raw.height)
        .map(|i| {
            let (x, y) = (i % raw.width, i / raw.width);
            let color = match (x < 390, (x % 2, y % 2)) {
                (true, (0, 0)) | (false, (1, 1)) => 33000,
                _ => 4500,
            };
            color + ((x * 17 + y * 11) % 600) as u16
        })
        .collect();
    raw
}

fn stroke(start: [f32; 2], end: [f32; 2], erase: bool) -> BrushStroke {
    BrushStroke {
        points: [start, end]
            .map(|pos| StrokePoint { pos, pressure: 0.9 })
            .to_vec(),
        size: 0.09,
        feather: 0.35,
        flow: 0.55,
        density: 0.9,
        erase,
        auto_mask: true,
    }
}

fn edits() -> DevelopSettings {
    let mut s = settings();
    s.upgrade_process();
    s.sharpen.amount = 0.;
    s.color_nr = 0.;
    let mut mask = Mask::from_geometry(MaskGeometry::Brush {
        strokes: vec![
            stroke([-0.03, 0.5], [0.95, 0.5], false),
            stroke([0.2, 0.5], [0.8, 0.5], true),
        ],
    });
    mask.adjustments.exposure = 0.8;
    mask.opacity = 0.7;
    let mut second = rpe_core::MaskComponent::new(MaskGeometry::Brush {
        strokes: vec![stroke([1.05, 0.75], [0.02, 0.75], false)],
    });
    second.anchor = Some(Crop::default());
    mask.components.push(second);
    s.masks.push(mask);
    s
}

fn compare_overlay(
    raw: &Arc<DecodedRaw>,
    s: &DevelopSettings,
    windows: &[Window],
    cache: &mut viewport::NativeHeadCache,
) {
    let cpu = CpuRenderer::default();
    let full_head = cpu
        .working_image_for_settings(raw, &RenderParams::full(), s, None)
        .unwrap();
    let expected = render_mask_preview(&cpu, &full_head, raw, s, 0, None, None)
        .unwrap()
        .unwrap();
    for &window in windows {
        let params = viewport::params(raw, s, window).unwrap();
        let head = cache.prepare(&cpu, raw, &params, s, None).unwrap();
        let actual = viewport::render_mask_checked(&cpu, head, raw, s, (window, 0), None, None)
            .unwrap()
            .unwrap();
        let photo = viewport::render_checked(&cpu, head, raw, s, window, None)
            .unwrap()
            .unwrap();
        compare_rows(&expected.image, &actual.image, window);
        assert_eq!(actual.image, photo);
        let (x, y, w, _) = window;
        for (j, row) in actual.coverage.coverage.chunks_exact(w).enumerate() {
            let i = (y + j) * expected.coverage.width + x;
            assert_eq!(row, &expected.coverage.coverage[i..i + w]);
        }
        let cancel = AtomicBool::new(true);
        assert!(viewport::render_mask_checked(
            &cpu,
            head,
            raw,
            s,
            (window, 0),
            None,
            Some(&cancel)
        )
        .unwrap()
        .is_none());
    }
}

#[test]
fn native_brush_uses_pointer_down_from_other_tiles_and_matches_coverage() {
    let raw = Arc::new(hard_edge());
    let mut s = edits();
    let mut cache = viewport::NativeHeadCache::progressive_preview();
    let windows = [
        (315, 90, 70, 90),
        (385, 90, 80, 90),
        (365, 90, 60, 90),
        (690, 110, 65, 90),
    ];
    compare_overlay(&raw, &s, &windows, &mut cache);
    s.exposure = 0.7;
    s.color_nr = 52.;
    s.luma_nr = 40.;
    s.set_adaptive_tone(true);
    s.highlights = -30.;
    s.shadows = 45.;
    rpe_core::develop::set_spatial_dehaze(&mut s, true);
    s.dehaze = 15.;
    s.color_grade.midtones.hue = 135.;
    s.color_grade.midtones.sat = 30.;
    s.color_grade.midtones.luma = 12.;
    compare_overlay(&raw, &s, &windows, &mut cache);
    s.masks[0].adjustments = LocalAdjustments::default();
    let mut other = Mask::from_geometry(MaskGeometry::Rect {
        min: [0., 0.],
        max: [1., 1.],
        feather: 0.,
    });
    other.adjustments.exposure = -0.2;
    s.masks.push(other);
    compare_overlay(&raw, &s, &windows, &mut cache);
    s.masks[0].opacity = 0.;
    compare_overlay(&raw, &s, &windows, &mut cache);
    let mut raw = raw.clone();
    Arc::make_mut(&mut raw)
        .samples
        .iter_mut()
        .for_each(|v| *v = 40000 - *v);
    s.masks[0].opacity = 0.7;
    s.masks[0].adjustments.exposure = 0.8;
    compare_overlay(&raw, &s, &windows, &mut cache);
}

#[test]
fn anchored_recrop_and_orientation_use_the_same_reference_pixels() {
    let mut raw = hard_edge();
    raw.metadata.orientation = Orientation::Rotate90;
    let raw = Arc::new(raw);
    let mut s = edits();
    s.orientation = Some(Orientation::Rotate180);
    s.masks[0].components[0].anchor = Some(Crop {
        x: 0.05,
        y: 0.08,
        width: 0.85,
        height: 0.81,
        angle: 8.,
    });
    s.crop = Some(Crop {
        x: 0.04,
        y: 0.06,
        width: 0.83,
        height: 0.86,
        angle: -5.,
    });
    let (w, h) = viewport::full_size(&raw, &s);
    compare_overlay(
        &raw,
        &s,
        &[
            (w / 2 - 20, h / 2 - 20, 40, 40),
            (0, 0, 30, 36),
            (w - 45, h - 45, 45, 45),
        ],
        &mut viewport::NativeHeadCache::default(),
    );
}

#[test]
fn reduced_brush_matches_whole_grid_on_partial_sensor_blocks() {
    let raw = Arc::new(hard_edge());
    let cpu = CpuRenderer::default();
    let mut s = edits();
    s.color_nr = 35.;
    s.luma_nr = 25.;
    s.orientation = Some(Orientation::Rotate180);
    let mut cache = viewport::NativeHeadCache::default();
    for scale in 2..=16 {
        let params = RenderParams {
            downsample: scale,
            region: None,
        };
        let expected = cpu.render(&raw, &s, &params).unwrap().image;
        let (w, h) = (expected.width, expected.height);
        let windows = [(w / 2 - 3, 0, 6, h), (w / 2, 3, 5, h - 3), (w - 9, 0, 9, h)];
        for window in windows {
            let tile = cache
                .render_reduced(&cpu, &raw, &s, window, scale, None)
                .unwrap()
                .unwrap();
            compare_rows(&expected, &tile, window);
        }
    }
}

#[test]
fn off_tile_reference_blocks_paint_across_edge() {
    let raw = Arc::new(hard_edge());
    let mut s = settings();
    let mut mask = Mask::from_geometry(MaskGeometry::Brush {
        strokes: vec![stroke([0.05, 0.5], [0.95, 0.5], false)],
    });
    mask.adjustments.exposure = 1.;
    s.masks.push(mask);
    let cpu = CpuRenderer::default();
    let window = (650, 110, 40, 30);
    let params = viewport::params(&raw, &s, window).unwrap();
    let head = cpu
        .working_image_for_settings(&raw, &params, &s, None)
        .unwrap();
    let on = viewport::render_mask_checked(&cpu, &head, &raw, &s, (window, 0), None, None)
        .unwrap()
        .unwrap();
    let MaskGeometry::Brush { strokes } = &mut s.masks[0].components[0].geometry else {
        unreachable!()
    };
    strokes[0].auto_mask = false;
    let off = viewport::render_mask_checked(&cpu, &head, &raw, &s, (window, 0), None, None)
        .unwrap()
        .unwrap();
    assert!(on.coverage.coverage.iter().all(|&value| value == 0.));
    assert!(off.coverage.coverage.iter().all(|&value| value > 0.));
}

#[test]
fn xtrans_reference_uses_the_selected_reconstruction_and_old_process() {
    let mut raw = hard_edge();
    raw.metadata.cfa_pattern = rpe_core::test_support::XTRANS.into();
    raw.metadata.black_levels = vec![128.; 36];
    let raw = Arc::new(raw);
    let mut s = edits();
    let mut cache = viewport::NativeHeadCache::default();
    s.set_edge_demosaic(true);
    s.color_nr = 50.;
    s.luma_nr = 50.;
    let windows = [(350, 100, 35, 60), (610, 100, 40, 60)];
    compare_overlay(&raw, &s, &windows, &mut cache);
    let old = DevelopSettings {
        masks: s.masks.clone(),
        ..Default::default()
    };
    compare_overlay(&raw, &old, &windows, &mut cache);
}
