//! The Dehaze of V2.2 through the complete renderer.
use super::super::tests::{synth_raw, XTRANS};
use super::*;
use crate::{LocalAdjustments, MaskComponent, MaskGeometry};

fn edits(dehaze: f32) -> DevelopSettings {
    let mut edits = DevelopSettings {
        process_version: ProcessVersion::V2,
        v2_minor: V2Minor::V2_2,
        color_nr: 0.,
        dehaze,
        ..Default::default()
    };
    crate::develop::set_spatial_dehaze(&mut edits, true);
    edits.sharpen.amount = 0.;
    edits
}

/// Bright haze above dark ground.
fn photo() -> DecodedRaw {
    synth_raw(264, 180, 4096, [1.; 4], None, |x, y| {
        let ground = 60 + ((x * 7 + y * 13) % 41) as u16;
        if y < 60 {
            1500
        } else {
            ground + (180 - y as u16) * 5
        }
    })
}

fn right_half(dehaze: f32) -> Mask {
    Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Rect {
            min: [0.5, 0.],
            max: [1., 1.],
            feather: 0.,
        })],
        adjustments: LocalAdjustments {
            dehaze,
            ..Default::default()
        },
        opacity: 1.,
        invert: false,
    }
}

#[test]
fn only_a_2_2_edit_uses_the_new_dehaze() {
    let cpu = CpuRenderer::default();
    let raw = photo();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let model = |minor| {
        let edit = DevelopSettings {
            v2_minor: minor,
            ..edits(-40.)
        };
        let pipeline = DisplayPipeline::new(&raw, &edit, &cpu).unwrap();
        Pass::prepare(&head, &raw, &edit, &pipeline, None)
            .unwrap()
            .unwrap()
            .model
    };
    // Switching versions on one photo must not reuse the other measurement.
    for _ in 0..2 {
        assert!(matches!(model(V2Minor::V2_0), Model::Display { .. }));
        assert!(matches!(model(V2Minor::V2_2), Model::Scatter(_)));
        assert!(matches!(model(V2Minor::V2_1), Model::Display { .. }));
    }
}

#[test]
fn a_mask_is_a_fifth_stronger_than_the_slider_and_leaves_the_rest_untouched() {
    let cpu = CpuRenderer::default();
    let raw = photo();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let render = |edit: &DevelopSettings| cpu.render_working(&head, &raw, edit, None).unwrap();
    let before = render(&edits(0.));
    // A local 50 equals a global 60, and a local 90 already reaches the limit.
    for (amount, mask) in [(-60., -50.), (60., 50.), (-100., -90.)] {
        let global = render(&edits(amount));
        assert_ne!(global, before);
        let mut local = edits(0.);
        local.masks.push(right_half(mask));
        let scoped = render(&local);
        for (i, pixel) in scoped.rgba.chunks_exact(4).enumerate() {
            let expected = if i % 264 < 132 { &before } else { &global };
            assert_eq!(pixel, &expected.rgba[i * 4..i * 4 + 4]);
        }
        // Opposite global and local amounts cancel inside the mask.
        local.dehaze = mask * -1.2;
        let cancelled = render(&local);
        for y in 0..180 {
            let row = 4 * (264 * y + 132)..4 * (264 * y + 264);
            assert_eq!(cancelled.rgba[row.clone()], before.rgba[row]);
        }
    }
}

#[test]
fn crops_and_worker_counts_do_not_change_a_pixel() {
    let cpu = CpuRenderer::default();
    let mut raw = photo();
    let pool = |n| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .build()
            .unwrap()
    };
    let (serial, parallel) = (pool(1), pool(3));
    for pattern in ["RGGB", XTRANS] {
        raw.metadata.cfa_pattern = pattern.into();
        let head = cpu
            .working_image(&raw, &RenderParams::full(), None)
            .unwrap();
        let area = RenderParams::for_region(96, 48, 60, 54);
        let crop = cpu.working_image(&raw, &area, None).unwrap();
        for amount in [-80., 80.] {
            let edit = edits(amount);
            // A clone starts without the saved measurement.
            let full = || {
                cpu.render_working(&head.clone(), &raw, &edit, None)
                    .unwrap()
            };
            let image = serial.install(full);
            assert_eq!(image, parallel.install(full));
            let part = cpu.render_working(&crop, &raw, &edit, None).unwrap();
            assert_eq!(crop_rendered(image, 96, 48, 60, 54), part);
        }
    }
}
