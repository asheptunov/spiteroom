use super::*;
use crate::develop::{LocalAdjustments, MaskComponent, MaskGeometry};
use crate::render::tests::{synth_raw, XTRANS};

const W: usize = 384;
const H: usize = 128;

fn texture(x: usize, y: usize) -> f32 {
    let period = match x / H {
        0 => return 0.,
        1 => 6.,
        _ => 24.,
    };
    (std::f32::consts::TAU * (x as f32 + y as f32 * 0.25) / period).cos()
}

// A dark flat and two slanted gratings with independent photosite noise.
// Values are arbitrary 12-bit codes and make no camera calibration claim.
fn chart() -> DecodedRaw {
    let mut state = 490_u32;
    let samples: Vec<_> = (0..W * H)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let noise = 65. * (2. * state as f32 / u32::MAX as f32 - 1.);
            (200. + 40. * texture(i % W, i / W) + noise).round() as u16
        })
        .collect();
    let mut raw = synth_raw(W, H, 4095, [1.; 4], None, |x, y| samples[y * W + x]);
    raw.metadata.cfa_pattern = XTRANS.into();
    raw.metadata.black_levels = vec![0.; 36];
    raw
}

fn settings() -> DevelopSettings {
    let mut s = DevelopSettings {
        process_version: ProcessVersion::V2,
        edge_demosaic: true,
        color_nr: 100.,
        luma_nr: 100.,
        ..Default::default()
    };
    s.sharpen.amount = 0.;
    s
}

#[test]
fn edge_x_trans_reduces_dark_flat_variation_and_keeps_coherent_detail() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    let s = settings();
    let head = cpu
        .working_image_for_settings(&raw, &RenderParams::full(), &s, None)
        .unwrap();
    let y: Vec<_> = head
        .camera_rgb()
        .iter()
        .map(|p| (p[0] + 2. * p[1] + p[2]) * 0.25)
        .collect();
    let compare = |model, amount, detail, contrast| {
        dct::correction(
            &y,
            W,
            (0, 0),
            Luminance {
                amount,
                detail,
                contrast,
            },
            model,
            None,
        )
        .unwrap()
    };
    use dct::Spectrum::{EdgeXTrans, White};
    // Leave low settings and explicit detail/contrast retention alone.
    for (amount, detail, contrast) in [(0.5, 0., 0.), (1., 1., 0.), (1., 0., 1.)] {
        assert!(
            compare(White, amount, detail, contrast)
                == compare(EdgeXTrans, amount, detail, contrast)
        );
    }
    let measure = |model| {
        let removed = compare(model, 1., 0., 0.);
        let value = |x: usize, row: usize| y[row * W + x] - removed[row * W + x];
        let mut measures = [0.; 4];
        for row in 16..H - 16 {
            for x in 16..H - 16 {
                for (i, d) in [3, 6].into_iter().enumerate() {
                    measures[i] += (value(x, row) - value(x + d, row)).powi(2);
                }
                for (i, col) in [H + x, 2 * H + x].into_iter().enumerate() {
                    measures[i + 2] += value(col, row) * texture(col, row);
                }
            }
        }
        [
            measures[0].sqrt(),
            measures[1].sqrt(),
            measures[2],
            measures[3],
        ]
    };
    let old = measure(White);
    let new = measure(EdgeXTrans);
    println!("Dark patch at 3 and 6 px, 6 and 24 px texture, previous {old:?}, current {new:?}");
    for i in 0..2 {
        assert!(old[i] > 0. && new[i] < 0.95 * old[i]);
        assert!(old[i + 2] > 0. && new[i + 2] > 0.97 * old[i + 2]);
    }
}

#[test]
fn edge_x_trans_local_and_global_noise_match_inside_native_crops() {
    let raw = chart();
    let cpu = CpuRenderer::default();
    let render = |s: &DevelopSettings, p| cpu.render(&raw, s, &p).unwrap().image;
    let global = settings();
    let off = DevelopSettings {
        luma_nr: 0.,
        ..global.clone()
    };
    let mut local = off.clone();
    local.masks.push(Mask {
        name: None,
        components: vec![MaskComponent::new(MaskGeometry::Rect {
            min: [0.125, 0.],
            max: [1., 1.],
            feather: 0.,
        })],
        adjustments: LocalAdjustments {
            noise: 100.,
            ..Default::default()
        },
        invert: false,
        opacity: 1.,
    });
    let baseline = render(&off, RenderParams::full());
    let filtered = render(&global, RenderParams::full());
    let masked = render(&local, RenderParams::full());
    assert_ne!(baseline.rgba, filtered.rgba);
    for j in 0..H {
        let a = 4 * j * W;
        let b = a + 4 * (W / 8);
        let c = a + 4 * W;
        assert_eq!(masked.rgba[a..b], baseline.rgba[a..b]);
        assert_eq!(masked.rgba[b..c], filtered.rgba[b..c]);
    }
    for mut s in [global, local] {
        s.float_sharpen = true;
        s.sharpen.amount = 40.;
        let full = render(&s, RenderParams::full());
        for (x, y, w, h) in [(19, 27, 173, 83), (0, 8, 89, 53), (W - 40, H - 26, 40, 26)] {
            let crop = render(&s, RenderParams::for_region(x, y, w, h));
            for (j, row) in crop.rgba.chunks_exact(4 * w).enumerate() {
                let first = 4 * ((y + j) * W + x);
                assert_eq!(row, &full.rgba[first..first + 4 * w]);
            }
        }
    }
}
