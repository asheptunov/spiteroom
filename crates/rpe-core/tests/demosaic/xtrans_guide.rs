//! Native Color should not interpret neutral brightness edges as green (#563).
use super::*;

fn step(vertical: bool, at: usize, pattern: &str) -> DecodedRaw {
    let mut raw = mosaic(pattern, |x, y| {
        let i = if vertical { x } else { y };
        if i < at {
            [1. / 256.; 3]
        } else {
            [0.25; 3]
        }
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw
}

#[test]
fn strong_shadow_lifts_keep_neutral_edges_neutral() {
    let cpu = CpuRenderer::default();
    for (vertical, pattern, at) in [(true, XTRANS, 96), (false, XTRANS_SHIFTED, 72)] {
        let raw = step(vertical, at, pattern);
        let tint = |image: &rpe_core::RenderedImage| {
            let mut peak = 0;
            for d in 8..=28 {
                for k in 60..66 {
                    let (x, y) = if vertical { (at - d, k) } else { (k, at - d) };
                    let i = (y * W + x) * 4;
                    let rgb = &image.rgba[i..i + 3];
                    peak = peak.max(rgb.iter().max().unwrap() - rgb.iter().min().unwrap());
                }
            }
            peak
        };
        for fine in [false, true] {
            let mut s = DevelopSettings::default();
            s.upgrade_process();
            s.set_edge_demosaic(fine);
            s.set_adaptive_tone(true);
            s.shadows = 100.;
            s.sharpen.amount = 0.;
            let mut old = s.clone();
            old.balance_xtrans_guide = false;
            let stale = cpu
                .working_image_for_settings(&raw, &RenderParams::full(), &old, None)
                .unwrap();
            assert!(!stale.matches_demosaic(&raw, &s));
            let render = |settings: &DevelopSettings| {
                cpu.render_working(&stale, &raw, settings, None).unwrap()
            };
            let original = render(&old);
            assert!(
                tint(&original) > 5,
                "{vertical} {fine} old {}",
                tint(&original)
            );
            for (highlights, color) in [(0., 25.), (-100., 60.)] {
                s.highlights = highlights;
                s.color_nr = color;
                let image = render(&s);
                assert!(
                    tint(&image) <= 2,
                    "{vertical} {fine} {color} tint {}",
                    tint(&image)
                );
            }
            assert_eq!(render(&old), original);
        }
    }
}
