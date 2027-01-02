use super::tests::synth_raw;
use super::*;
use crate::develop::{MaskGeometry, RangeMask};
use crate::test_support::plain_v2;

fn chart(w: usize, h: usize) -> DecodedRaw {
    synth_raw(w, h, 4095, [1.; 4], None, |x, y| {
        800 + ((x * 71 + y * 23 + x * y * 9) % 500) as u16
    })
}

fn rectangle(left: f32, right: f32, feather: f32) -> Mask {
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [left, 0.],
        max: [right, 1.],
        feather,
    });
    mask.adjustments.noise = 75.;
    mask.adjustments.exposure = 0.5;
    mask
}

#[test]
fn local_noise_skips_uncovered_native_head_but_keeps_other_adjustments() {
    let raw = chart(384, 168);
    let cpu = CpuRenderer::default();
    let window = (48, 56, 64, 48);
    for upgraded in [false, true] {
        let mut settings = DevelopSettings::default();
        if upgraded {
            plain_v2(&mut settings);
        }
        settings.masks = vec![rectangle(0.8, 1., 0.), rectangle(0., 0.25, 0.)];
        let params = viewport::params(&raw, &settings, window).unwrap();
        let head = cpu
            .working_image_for_settings(&raw, &params, &settings, None)
            .unwrap();
        let pipeline = DisplayPipeline::new(&raw, &settings, &cpu).unwrap();
        let pass = LocalPass::build(
            &settings.masks[0],
            &mut blend_cache::Source::new(&head),
            &raw,
            &settings,
            &pipeline,
            None,
            None,
        )
        .unwrap();
        assert!(pass.coverage.iter().all(|&c| c == 0.));
        assert!(pass.noise.is_none());
        assert!(pass.lut.is_some());

        let render = |s: &DevelopSettings| {
            viewport::render_checked(&cpu, &head, &raw, s, window, None)
                .unwrap()
                .unwrap()
                .rgba
        };
        let actual = render(&settings);
        let full = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &settings, None)
            .unwrap();
        let full = cpu.render_working(&full, &raw, &settings, None).unwrap();
        for (y, row) in actual.chunks_exact(window.2 * 4).enumerate() {
            let start = ((window.1 + y) * full.width + window.0) * 4;
            assert_eq!(
                row,
                &full.rgba[start..start + row.len()],
                "row {y}, upgraded {upgraded}"
            );
        }
        settings.masks.remove(0);
        assert!(
            actual == render(&settings),
            "offscreen Noise mask changed visible pixels"
        );
        settings.masks[0].adjustments.exposure = 0.;
        assert!(
            actual != render(&settings),
            "the visible mask still applies exposure"
        );
    }
}

#[test]
fn local_noise_keeps_a_faint_feather_only_in_the_padding() {
    let raw = chart(384, 168);
    let cpu = CpuRenderer::default();
    let mut settings = DevelopSettings::default();
    plain_v2(&mut settings);
    let window = (96, 56, 64, 48);
    // The right edge falls exactly on the first visible column.
    let mut mask = rectangle(0., 0.25, 1.);
    mask.opacity = 1e-9;
    settings.masks.push(mask.clone());
    let params = viewport::params(&raw, &settings, window).unwrap();
    let head = cpu
        .working_image_for_settings(&raw, &params, &settings, None)
        .unwrap();
    let pipeline = DisplayPipeline::new(&raw, &settings, &cpu).unwrap();
    let build = |m: &Mask| {
        LocalPass::build(
            m,
            &mut blend_cache::Source::new(&head),
            &raw,
            &settings,
            &pipeline,
            None,
            None,
        )
    };
    let pass = build(&mask).unwrap();
    assert!(pass.coverage.iter().any(|&c| c > 0. && c < 1.));
    let start = window.0 - head.origin.0 as usize;
    assert!(pass
        .coverage
        .chunks_exact(head.width)
        .all(|row| row[start..].iter().all(|&c| c == 0.)));
    assert!(pass.noise.is_some());
    mask.opacity = 0.;
    assert!(build(&mask).is_none());
}

#[test]
fn local_noise_resolves_range_early_only_for_cropped_previews() {
    let raw = chart(168, 144);
    let cpu = CpuRenderer::default();
    let mut settings = DevelopSettings::default();
    plain_v2(&mut settings);
    let mut params = RenderParams::for_max_dim(&raw, 56);
    let full = cpu
        .working_image_for_settings(&raw, &params, &settings, None)
        .unwrap();
    params.region = Some((12, 6, 120, 96));
    let head = cpu
        .working_image_for_settings(&raw, &params, &settings, None)
        .unwrap();
    let pipeline = DisplayPipeline::new(&raw, &settings, &cpu).unwrap();
    let mut mask = rectangle(0., 1., 0.);
    mask.components[0].range = Some(RangeMask {
        low: 0.5,
        ..Default::default()
    });
    // Whole heads build Noise before rasterization, even if the range
    // later rejects every pixel.
    let dark = vec![[0.; 3]; full.width * full.height];
    let pass = LocalPass::build(
        &mask,
        &mut blend_cache::Source::new(&full),
        &raw,
        &settings,
        &pipeline,
        Some(MaskPixels {
            disp: &dark,
            references: None,
        }),
        None,
    )
    .unwrap();
    assert!(pass.coverage.iter().all(|&c| c == 0.));
    assert!(pass.noise.is_some());

    let mut pixels = vec![[0.; 3]; head.width * head.height];
    let build = |p: &[[f32; 3]]| {
        LocalPass::build(
            &mask,
            &mut blend_cache::Source::new(&head),
            &raw,
            &settings,
            &pipeline,
            Some(MaskPixels {
                disp: p,
                references: None,
            }),
            None,
        )
        .unwrap()
    };
    assert!(build(&pixels).noise.is_none());
    let cancel = AtomicBool::new(true);
    assert!(LocalPass::build(
        &mask,
        &mut blend_cache::Source::new(&head),
        &raw,
        &settings,
        &pipeline,
        Some(MaskPixels {
            disp: &pixels,
            references: None
        }),
        Some(&cancel)
    )
    .is_none());
    // Even a single contributing pixel at the very end needs the filter.
    *pixels.last_mut().unwrap() = [1.; 3];
    assert!(build(&pixels).noise.is_some());
}
