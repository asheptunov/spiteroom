//! V2 Color NR must distinguish fine hue boundaries from broad color mottling.
use rpe_core::{
    color, CpuRenderer, DecodedRaw, DevelopSettings, ProcessVersion, Profile, RenderParams, Sharpen,
};

const W: usize = 288;
const H: usize = 96;

fn scene(tint: impl Fn(usize) -> i32) -> DecodedRaw {
    let samples = (0..W * H)
        .map(|i| {
            let x = i % W;
            let y = i / W;
            let color = match (x % 2, y % 2) {
                (0, 0) => tint(x),
                (1, 1) => -tint(x),
                _ => 0,
            };
            (1600 + color) as u16
        })
        .collect();
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Color","orientation":"Normal","width":W,"height":H,
        "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4095,
        "black_levels":([0.;4]),"wb_coeffs":([1.;4]),
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    DecodedRaw {
        width: W,
        height: H,
        metadata,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn settings(detail: f32, smoothness: f32) -> DevelopSettings {
    DevelopSettings {
        process_version: ProcessVersion::V2,
        profile: Profile::Linear,
        color_nr: 25.,
        color_detail: detail,
        color_smoothness: smoothness,
        sharpen: Sharpen {
            amount: 0.,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn color_defaults_preserve_old_json_and_v1_rejects_new_controls() {
    let mut s = DevelopSettings::default();
    for key in ["color_detail", "color_smoothness"] {
        assert!(!s.set_slider(key, 85.));
        assert!(!s.to_json().unwrap().contains(key));
    }
    s.upgrade_process();
    let old = s.to_json().unwrap();
    let restored = DevelopSettings::from_json(&old).unwrap();
    assert_eq!(
        (restored.color_detail, restored.color_smoothness),
        (50., 50.)
    );
    assert!(s.set_slider("color_detail", 85.));
    assert!(s.set_slider("color_smoothness", 18.));
    assert_eq!(
        s,
        DevelopSettings::from_json(&s.to_json().unwrap()).unwrap()
    );
}

#[test]
fn fine_color_borders_and_broad_tints_respond_separately() {
    let cpu = CpuRenderer::default();
    let stripes = scene(|x| if (x / 12) & 1 == 0 { 180 } else { -180 });
    let patches = scene(|x| if (x / 24) & 1 == 0 { 50 } else { -50 });
    for downsample in [1, 2, 3, 4, 6] {
        let measure = |raw: &DecodedRaw, detail: bool| {
            let head = cpu
                .working_image(
                    raw,
                    &RenderParams {
                        downsample,
                        region: None,
                    },
                    None,
                )
                .unwrap();
            [0., 50., 100.].map(|value| {
                let s = if detail {
                    settings(value, 50.)
                } else {
                    settings(50., value)
                };
                let image = cpu.render_working(&head, raw, &s, None).unwrap();
                let mut total = 0.;
                for x in 48 / downsample..240 / downsample {
                    let i = (image.height / 2 * image.width + x) * 4;
                    total += image.rgba[i].abs_diff(image.rgba[i + 2]) as f32;
                }
                total * downsample as f32 / 192.
            })
        };
        let fine = measure(&stripes, true);
        let broad = measure(&patches, false);
        println!("1/{downsample} detail {fine:?}, smoothness {broad:?}");
        assert!(fine[2] > fine[0] + 1.);
        assert!(broad[0] > broad[2] + 1.);
    }
}

#[test]
fn maximum_preview_smoothing_preserves_a_strong_equal_luma_boundary() {
    let raw = scene(|x| if x < 144 { 920 } else { -920 });
    let cpu = CpuRenderer::default();
    for downsample in [2, 3, 4, 6] {
        let head = cpu
            .working_image(
                &raw,
                &RenderParams {
                    downsample,
                    region: None,
                },
                None,
            )
            .unwrap();
        let baseline = cpu
            .render_working(
                &head,
                &raw,
                &DevelopSettings {
                    color_nr: 0.,
                    ..settings(50., 50.)
                },
                None,
            )
            .unwrap();
        for detail in [0., 50., 100.] {
            let tuned = DevelopSettings {
                color_nr: 100.,
                ..settings(detail, 100.)
            };
            let image = cpu.render_working(&head, &raw, &tuned, None).unwrap();
            assert_eq!(image, baseline);
        }
    }
}

#[test]
fn tuning_is_scoped_to_v2_color_and_ignores_nonfinite_amounts() {
    let raw = scene(|x| if x < 144 { 180 } else { -180 });
    let cpu = CpuRenderer::default();
    for downsample in [1, 2, 5] {
        let head = cpu
            .working_image(
                &raw,
                &RenderParams {
                    downsample,
                    region: None,
                },
                None,
            )
            .unwrap();
        let render = |s: &DevelopSettings| cpu.render_working(&head, &raw, s, None).unwrap();
        let mut tuned = settings(100., 100.);
        assert_eq!(render(&tuned), render(&settings(130., 110.)));
        assert_eq!(
            render(&settings(50., 50.)),
            render(&settings(f32::NAN, f32::INFINITY))
        );
        let confirm = |s: &DevelopSettings| {
            let base = DevelopSettings {
                color_detail: 50.,
                color_smoothness: 50.,
                ..s.clone()
            };
            assert_eq!(render(s), render(&base));
        };
        tuned.process_version = ProcessVersion::V1;
        confirm(&tuned);
        tuned.process_version = ProcessVersion::V2;
        tuned.ai_denoise.enabled = true;
        confirm(&tuned);
        tuned.ai_denoise.enabled = false;
        tuned.color_nr = 0.;
        tuned.luma_nr = 85.;
        confirm(&tuned);
    }
}
