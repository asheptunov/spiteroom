//! Global and masked Vibrance across process versions. Run with
//! --nocapture for per-group changes at each signed slider setting.
use rpe_core::{
    color, decode, test_support::fixtures_or_skip, CpuRenderer, DecodedRaw, DevelopSettings,
    LocalAdjustments, Mask, MaskComponent, MaskGeometry, ProcessVersion, Profile, RenderParams,
    RenderedImage,
};

type Rgb = [u8; 3];
const CELL: usize = 6;
const COLS: usize = 25;
const ROWS: usize = 40;

fn patch_rgb(index: usize) -> [f32; 3] {
    let values = [0, 12, 40, 70, 95, 121, 149, 178, 215, 255];
    [index / 100, index / 10 % 10, index % 10]
        .map(|i| color::srgb_linearize(values[i] as f32 / 255.))
}

// One thousand colors, including neutrals, channel endpoints and every
// permutation of the same RGB values. Sample centers clear the Bayer kernel.
fn chart() -> DecodedRaw {
    let width = CELL * COLS;
    let height = CELL * ROWS;
    let samples = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let index = (y / CELL) * COLS + x / CELL;
            let channel = x % 2 + y % 2;
            let v = patch_rgb(index)[channel];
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
        v2_minor: rpe_core::V2Minor::LATEST,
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

#[derive(Default)]
struct Response {
    n: usize,
    lightness: f64,
    lightness_squared: f64,
    chroma: f64,
    new_endpoints: usize,
}

impl Response {
    fn add(&mut self, before: Rgb, after: Rgb, dl: f32, dc: f32) {
        self.n += 1;
        self.lightness += f64::from(dl);
        self.lightness_squared += f64::from(dl).powi(2);
        self.chroma += f64::from(dc);
        // Count a newly pinned channel even on a previously clipped pixel.
        self.new_endpoints += before
            .into_iter()
            .zip(after)
            .filter(|(a, b)| *a > 0 && *a < 255 && (*b == 0 || *b == 255))
            .count();
    }

    fn rms(&self) -> f64 {
        (self.lightness_squared / self.n as f64).sqrt()
    }

    fn report(&self, name: &str) {
        if self.n == 0 {
            return;
        }
        let n = self.n as f64;
        println!(
            "{name} n={} mean dL*={:.2} RMS dL*={:.2} mean dC*={:.2} new endpoints={}",
            self.n,
            self.lightness / n,
            self.rms(),
            self.chroma / n,
            self.new_endpoints
        );
    }
}

fn measure(before: &[Rgb], after: &[Rgb]) -> [Response; 6] {
    assert_eq!(before.len(), after.len());
    let mut result: [Response; 6] = Default::default();
    for (&p, &q) in before.iter().zip(after) {
        let [l, a, b] = color::srgb8_to_lab(p);
        let [ll, aa, bb] = color::srgb8_to_lab(q);
        let c = a.hypot(b);
        let hue = b.atan2(a).to_degrees();
        let colorful = c >= 12. && (20.0..90.0).contains(&l);
        let groups = [
            true,
            c <= 8.,
            colorful && c < 55. && (30.0..75.0).contains(&hue),
            colorful && (95.0..155.0).contains(&hue),
            c >= 45.,
            p.iter().any(|&v| v == 0 || v == 255),
        ];
        for (group, matched) in result.iter_mut().zip(groups) {
            if matched {
                group.add(p, q, ll - l, aa.hypot(bb) - c);
            }
        }
    }
    result
}

fn is_blue(rgb: Rgb) -> bool {
    let [_, a, b] = color::srgb8_to_lab(rgb);
    (200.0..310.0).contains(&b.atan2(a).to_degrees().rem_euclid(360.))
}

const LABELS: [&str; 6] = [
    "all",
    "neutral",
    "skin-like",
    "foliage-like",
    "vivid",
    "at endpoint",
];

#[test]
fn signed_response_across_exposure_and_saturation() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    for exposure in [-1.5_f32, 0., 1.5] {
        // This scene has identity linear RGB primaries. Check known values
        // above the display ceiling before clipping or 8-bit quantization.
        let gain = exposure.exp2();
        let outside: Vec<_> = (0..COLS * ROWS)
            .filter(|&i| patch_rgb(i).iter().any(|c| c * gain > 1.))
            .collect();
        let bright = |rgb: &[Rgb]| outside.iter().map(|&i| rgb[i]).collect::<Vec<_>>();
        for saturation in [-100., -50., 0., 50., 100.] {
            let render = |vibrance| {
                let edit = DevelopSettings {
                    vibrance,
                    saturation,
                    exposure,
                    ..settings()
                };
                centers(&cpu.render_working(&head, &raw, &edit, None).unwrap())
            };
            let before = render(0.);
            for vibrance in [-100., -50., -25., 25., 50., 100.] {
                let after = render(vibrance);
                let stats = measure(&before, &after);
                println!("EV {exposure} saturation {saturation} vibrance {vibrance}");
                for (s, name) in stats.iter().zip(LABELS) {
                    s.report(name);
                }
                if !outside.is_empty() {
                    let subset = measure(&bright(&before), &bright(&after));
                    subset[0].report("above display range");
                    assert!(subset[0].rms().is_finite());
                }
                // R, G and B take the same level at each repeated digit.
                for i in (0..COLS * ROWS).step_by(111) {
                    let rgb = after[i];
                    assert!(rgb.iter().max().unwrap() - rgb.iter().min().unwrap() <= 1);
                }
                if saturation == -100. {
                    assert_eq!(before, after);
                    continue;
                }
                // Require the correct sign for all colors, skin-like tones
                // and foliage, including when Saturation is already high.
                for sample in [&stats[0], &stats[2], &stats[3]] {
                    assert!(sample.n > 0 && sample.chroma * f64::from(vibrance) > 0.);
                }
                if saturation == 0. {
                    // Bound lightness drift without requiring constant L*.
                    assert!(stats[0].rms() < 5.5);
                    let allowed = if vibrance > 0. { 525 } else { 20 };
                    assert!(stats[0].new_endpoints <= allowed);
                }
            }
        }
    }
}

#[test]
fn zero_is_continuous_with_other_color_controls_active() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::full(), None)
        .unwrap();
    for saturation in [-100., -50., 0., 50., 100.] {
        let render = |vibrance| {
            let s = DevelopSettings {
                vibrance,
                saturation,
                ..settings()
            };
            cpu.render_working(&head, &raw, &s, None).unwrap()
        };
        let before = render(0.);
        for vibrance in [-0.01, 0.01] {
            let near = render(vibrance);
            assert!(before
                .rgba
                .iter()
                .zip(near.rgba)
                .all(|(a, b)| a.abs_diff(b) <= 1));
        }
    }
}

#[test]
fn real_mosaic_previews_respond_in_both_directions() {
    let Some(paths) =
        fixtures_or_skip(&["canon.CR2", "fuji_xt1.RAF", "nikon_d2h.NEF", "sigma_fp.DNG"])
    else {
        return;
    };
    for path in paths {
        let raw = decode(&path).unwrap();
        let cpu = CpuRenderer::default();
        let params = RenderParams::for_max_dim(&raw, 256);
        let head = cpu.working_image(&raw, &params, None).unwrap();
        let render = |vibrance| {
            let mut s = DevelopSettings {
                vibrance,
                ..Default::default()
            };
            s.upgrade_process();
            let frame = cpu.render_working(&head, &raw, &s, None).unwrap();
            frame
                .rgba
                .chunks_exact(4)
                .map(|p| p[..3].try_into().unwrap())
                .collect::<Vec<Rgb>>()
        };
        let before = render(0.);
        let mut previous = f64::NEG_INFINITY;
        for vibrance in [-100., -50., -25., 25., 50., 100.] {
            println!("{} vibrance {vibrance}", raw.metadata.model);
            let after = render(vibrance);
            let stats = measure(&before, &after);
            for (s, name) in stats.iter().zip(LABELS) {
                s.report(name);
            }
            let all = &stats[0];
            assert!(all.chroma * f64::from(vibrance) > 0.);
            assert!(
                all.chroma > previous,
                "average chroma must increase across the sweep"
            );
            previous = all.chroma;
            // Real profiles may clip some channels. Reject a large increase
            // in clipping or lightness drift in either direction.
            if vibrance > 0. {
                // Since V2.2, strong blues get darker, as in Lightroom.
                // All other colors keep their lightness.
                let (blue, other): (Vec<_>, Vec<_>) =
                    before.iter().zip(&after).partition(|(&p, _)| is_blue(p));
                let drift = |pairs: Vec<(&Rgb, &Rgb)>| {
                    let (p, q): (Vec<Rgb>, Vec<Rgb>) = pairs.into_iter().unzip();
                    let all = &measure(&p, &q)[0];
                    (all.rms(), all.lightness)
                };
                let ((blue, change), (other, _)) = (drift(blue), drift(other));
                println!("RMS dL* of blues {blue:.2}, of other colors {other:.2}");
                assert!(other < 5. && blue < 14. && all.new_endpoints < all.n);
                assert!(blue < 5. || change < 0.);
            } else {
                assert!(all.rms() < 10. && all.new_endpoints < all.n / 100);
            }
        }
    }
}
