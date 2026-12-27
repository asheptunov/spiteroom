use super::super::{
    tests::synth_raw, viewport, CpuRenderer, RenderParams, RenderedImage, Renderer,
};
use crate::test_support::plain_v2;
use crate::{color, DecodedRaw, DevelopSettings, Mask, MaskGeometry, ProcessVersion, Profile};

// Include a plateau exactly at 1/2 sensor white in the gradient. At +1 EV,
// a tiny positive Highlights change takes the dominant channel through white.
fn chart() -> DecodedRaw {
    const WHITE: u32 = 16382;
    let strips = [
        [1., 0.14, 0.055],
        [0.06, 1., 0.08],
        [0.09, 0.35, 1.],
        [1., 1., 0.025],
        [0.02, 1., 1.],
        [1.; 3],
    ];
    let mut raw = synth_raw(192, 96, WHITE, [1.; 4], None, |x, y| {
        let level = (x / 12 + 1) as f32 / 16.;
        let plane = x % 2 + y % 2;
        (WHITE as f32 * level * strips[y / 16][plane]).round() as u16
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    raw
}

fn linear() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    assert!(plain_v2(&mut s));
    s.set_profile(Profile::Linear);
    s.set_adaptive_tone(true);
    s.color_nr = 0.;
    s.luma_nr = 0.;
    s.sharpen.amount = 0.;
    s.exposure = 1.;
    s
}

fn jump(a: &RenderedImage, b: &RenderedImage) -> u8 {
    assert_eq!((a.width, a.height), (b.width, b.height));
    a.rgba
        .iter()
        .zip(&b.rgba)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap()
}

fn masked(s: &DevelopSettings, highlights: f32) -> DevelopSettings {
    let mut mask = Mask::from_geometry(MaskGeometry::Rect {
        min: [0.; 2],
        max: [1.; 2],
        feather: 0.,
    });
    mask.adjustments.highlights = highlights;
    DevelopSettings {
        masks: vec![mask],
        ..s.clone()
    }
}

#[test]
fn positive_highlights_and_exposure_stay_continuous_across_white() {
    let cpu = CpuRenderer::default();
    let raw = chart();
    for downsample in [1, 3] {
        let mut s = linear();
        let p = RenderParams {
            downsample,
            region: None,
        };
        let head = cpu.working_image_for_settings(&raw, &p, &s, None).unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let apply = |s: &DevelopSettings, highlights| {
            render(&DevelopSettings {
                highlights,
                ..s.clone()
            })
        };
        let old = DevelopSettings {
            smooth_linear_highlights: false,
            ..s.clone()
        };
        let legacy = jump(&render(&old), &apply(&old, 0.001));
        assert!(
            legacy > 30,
            "missing positive control at ds={downsample}: {legacy}"
        );
        for ev in [0., 0.99, 1., 1.01, 2., 4.] {
            s.exposure = ev;
            let base = render(&s);
            let local = render(&masked(&s, 0.001));
            let global = apply(&s, 0.001);
            let step = render(&DevelopSettings {
                exposure: ev + 0.01,
                ..s.clone()
            });
            let h = jump(&base, &global);
            let mask = jump(&base, &local);
            let exposure = jump(&base, &step);
            let parity = jump(&render(&masked(&s, 25.)), &apply(&s, 25.));
            println!("ds={downsample} legacy={legacy} EV={ev} H={h} local={mask} exposure={exposure} parity={parity}");
            assert!(h <= 1 && mask <= 1 && exposure <= 3 && parity <= 1);
        }
    }
}

#[test]
fn single_clipped_blue_channel_stays_at_white_when_highlights_increase() {
    let mut raw = synth_raw(48, 36, 65535, [1.; 4], None, |x, y| {
        [22911, 45822, 45822, 65535][2 * (y % 2) + x % 2]
    });
    raw.metadata.color_matrix = color::invert3(&color::SRGB_TO_XYZ_D65).unwrap();
    let cpu = CpuRenderer::default();
    let mut s = linear();
    s.exposure = 0.;
    let center = |highlights, smooth_linear_highlights| {
        let edit = DevelopSettings {
            highlights,
            smooth_linear_highlights,
            ..s.clone()
        };
        let image = cpu
            .render(&raw, &edit, &RenderParams::full())
            .unwrap()
            .image;
        let i = 4 * (18 * image.width + 24);
        [image.rgba[i], image.rgba[i + 1], image.rgba[i + 2]]
    };
    let zero = center(0., false);
    let old = center(0.001, false);
    assert!(old[0] > zero[0] + 30 && old[2] < 245);
    for h in [-0.001, 0., 0.001, 1.] {
        let current = center(h, true);
        println!("H={h}: {current:?}, previous positive step {old:?}");
        assert_eq!(current[2], 255);
        assert!(current.iter().zip(zero).all(|(v, z)| v.abs_diff(z) <= 1));
    }
}

#[test]
fn native_window_matches_full_output_on_a_masked_highlight() {
    let cpu = CpuRenderer::default();
    let raw = chart();
    let (x, y, w, h) = (61, 7, 91, 81);
    for s in [linear(), masked(&linear(), 25.)] {
        let full = cpu.render(&raw, &s, &RenderParams::full()).unwrap().image;
        let window = (x, y, w, h);
        let params = viewport::params(&raw, &s, window).unwrap();
        let head = cpu
            .working_image_for_settings(&raw, &params, &s, None)
            .unwrap();
        let native = viewport::render_checked(&cpu, &head, &raw, &s, window, None)
            .unwrap()
            .unwrap();
        for i in 0..h {
            let begin = 4 * ((i + y) * full.width + x);
            assert_eq!(
                native.rgba[4 * i * w..4 * (i + 1) * w],
                full.rgba[begin..begin + 4 * w]
            );
        }
    }
}

#[test]
fn earlier_versions_and_other_profiles_keep_their_encoding() {
    let cpu = CpuRenderer::default();
    let raw = chart();
    let p = RenderParams {
        downsample: 3,
        region: None,
    };
    let render = |s: &DevelopSettings| cpu.render(&raw, s, &p).unwrap().image;
    for version in [ProcessVersion::V1, ProcessVersion::V2] {
        for profile in Profile::ALL {
            let mut s = linear();
            s.set_adaptive_tone(false);
            s.process_version = version;
            s.set_adaptive_tone(true);
            s.set_profile(profile);
            s.smooth_linear_highlights = false;
            let saved = s.to_json().unwrap();
            assert!(!saved.contains("smooth_linear_highlights"));
            let mut old = DevelopSettings::from_json(&saved).unwrap();
            if version == ProcessVersion::V2 {
                assert!(!plain_v2(&mut old));
                old.set_adaptive_tone(false);
                old.set_adaptive_tone(true);
                assert!(!old.smooth_linear_highlights);
            }
            let mut new = old.clone();
            new.smooth_linear_highlights = true;
            if version == ProcessVersion::V2 && profile == Profile::Linear {
                assert!(render(&old) != render(&new));
                assert!(old.set_working_space(color::WorkingSpace::LinearProPhoto));
                assert!(new.set_working_space(color::WorkingSpace::LinearProPhoto));
            }
            assert!(render(&old) == render(&new));
        }
    }
}
