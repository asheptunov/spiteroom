//! Synthetic global and masked Vibrance across both process versions.
use rpe_core::{
    color, CpuRenderer, DecodedRaw, DevelopSettings, LocalAdjustments, Mask, MaskComponent,
    MaskGeometry, ProcessVersion, Profile, RenderParams, RenderedImage,
};

type Rgb = [u8; 3];
const CELL: usize = 6;
const COLS: usize = 25;
const ROWS: usize = 40;

// One thousand colors, including neutrals, channel endpoints and every
// permutation of the same RGB values. Sample centers clear the Bayer kernel.
fn chart() -> DecodedRaw {
    let width = CELL * COLS;
    let height = CELL * ROWS;
    let values = [0, 12, 40, 70, 95, 121, 149, 178, 215, 255];
    let samples = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let index = (y / CELL) * COLS + x / CELL;
            let channel = x % 2 + y % 2;
            let level = [index / 100, index / 10 % 10, index % 10][channel];
            let v = color::srgb_linearize(values[level] as f32 / 255.);
            (v * 65535.).round() as u16
        })
        .collect();
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Vibrance","orientation":"Normal","width":width,"height":height,
        "cfa_pattern":"RGGB","bits_per_sample":16,"white_level":65535,
        "black_levels":([0.;4]),"wb_coeffs":([1.;4]),
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    DecodedRaw {
        width,
        height,
        samples,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn settings() -> DevelopSettings {
    let mut s = DevelopSettings {
        process_version: ProcessVersion::V2,
        color_nr: 0.,
        profile: Profile::Linear,
        ..Default::default()
    };
    s.sharpen.amount = 0.;
    s
}

fn centers(image: &RenderedImage) -> Vec<Rgb> {
    (0..COLS * ROWS)
        .map(|i| {
            let x = i % COLS * CELL + CELL / 2;
            let y = i / COLS * CELL + CELL / 2;
            let k = 4 * (y * image.width + x);
            image.rgba[k..k + 3].try_into().unwrap()
        })
        .collect()
}

fn right_half(saturation: f32, vibrance: f32) -> Mask {
    Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Rect {
            min: [0.5, 0.],
            max: [1., 1.],
            feather: 0.,
        })],
        adjustments: LocalAdjustments {
            saturation,
            vibrance,
            ..Default::default()
        },
        invert: false,
        opacity: 1.,
    }
}

#[test]
fn vibrance_cannot_restore_color_after_complete_desaturation() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let render = |s| cpu.render_working(&head, &raw, &s, None).unwrap();
    let gray = render(DevelopSettings {
        saturation: -100.,
        ..settings()
    });
    assert!(gray
        .rgba
        .chunks_exact(4)
        .all(|p| p[0] == p[1] && p[1] == p[2]));
    for saturation in [-100., -98., -95.] {
        let neutral = render(DevelopSettings {
            saturation,
            ..settings()
        });
        assert_eq!(gray.rgba, neutral.rgba);
        for vibrance in [-100., -90., -50., 25., 100.] {
            let current = DevelopSettings {
                saturation,
                vibrance,
                ..settings()
            };
            let legacy = render(DevelopSettings {
                process_version: ProcessVersion::V1,
                ..current.clone()
            });
            let image = render(current);
            if saturation == -100. && vibrance == -100. {
                // The 255,178,178 patch historically kept a red tint.
                assert_eq!(centers(&legacy)[977], [195, 194, 194]);
                assert_eq!(centers(&image)[977], [194, 194, 194]);
            } else if vibrance >= -50. {
                assert_eq!(legacy.rgba, image.rgba);
            }
            let changed = image
                .rgba
                .chunks_exact(4)
                .filter(|p| p[0] != p[1] || p[1] != p[2])
                .count();
            assert_eq!(changed, 0, "S {saturation}, V {vibrance}");
            assert_eq!(image.rgba, gray.rgba);
        }
    }
}

#[test]
fn masks_match_global_color_adjustments_in_both_process_versions() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    let render = |s| cpu.render_working(&head, &raw, &s, None).unwrap();
    let stride = 4 * raw.width;
    for process_version in [ProcessVersion::V1, ProcessVersion::V2] {
        let initial = DevelopSettings {
            process_version,
            ..settings()
        };
        let base = render(initial.clone());
        for (saturation, vibrance) in [
            (-100., -100.),
            (-100., 100.),
            (-93., -100.),
            (0., -100.),
            (-50., 50.),
            (50., -50.),
            (100., 100.),
        ] {
            let edit = DevelopSettings {
                vibrance,
                saturation,
                ..initial.clone()
            };
            let expected = render(edit.clone());
            let masked = DevelopSettings {
                masks: vec![right_half(saturation, vibrance)],
                ..initial.clone()
            };
            let local = render(masked);
            for y in 0..raw.height {
                let left = y * stride;
                let mid = left + stride / 2;
                let end = left + stride;
                assert_eq!(local.rgba[left..mid], base.rgba[left..mid]);
                assert_eq!(local.rgba[mid..end], expected.rgba[mid..end]);
            }
            if process_version == ProcessVersion::V2 && saturation >= -93. {
                let legacy = render(DevelopSettings {
                    process_version: ProcessVersion::V1,
                    ..edit
                });
                assert_eq!(expected.rgba, legacy.rgba);
            }
        }
    }
}
