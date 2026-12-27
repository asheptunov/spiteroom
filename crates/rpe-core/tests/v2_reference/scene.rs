//! Synthetic RAW mosaics for the released-render references.
//!
//! Everything here is integer arithmetic, so the input is the same on every
//! platform. **Never change an existing scene**: the stored references were
//! rendered from these exact samples (the manifest records their hash). Add a
//! new scene instead.

use rpe_core::{test_support::XTRANS, DecodedRaw, ImageMetadata, Orientation};

pub const WIDTH: usize = 384;
pub const HEIGHT: usize = 256;

/// Scene value that maps to the sensor's white level.
const WHITE: i64 = 65_536;
/// Camera response to neutral light, the inverse of the white balance below.
const NEUTRAL: [(i64, i64); 3] = [(1, 2), (1, 1), (2, 3)];
const WB: [f32; 4] = [2.0, 1.0, 1.5, 1.0];
const XYZ_TO_CAMERA: [[f32; 3]; 3] = [
    [0.73, -0.24, -0.05],
    [-0.41, 1.23, 0.20],
    [-0.05, 0.14, 0.62],
];

/// `name`, sensor layout, noise strength, bit depth.
pub const SCENES: &[(&str, &str, i64, u32)] = &[
    ("bayer-low", "RGGB", 1, 14),
    ("bayer-high", "RGGB", 8, 14),
    ("bayer-12bit", "RGGB", 8, 12),
    ("xtrans-low", XTRANS, 1, 14),
    ("xtrans-high", XTRANS, 8, 14),
];

/// Triangle wave in -1024..=1024.
fn wave(t: usize, period: usize) -> i64 {
    let phase = (t % period) as i64 * 4096 / period as i64;
    (phase - 2048).abs() - 1024
}

/// Noise-free light at one photosite, before the camera's color response.
fn light(x: usize, y: usize) -> [i64; 3] {
    let gray = |v: i64| [v, v, v];
    match y / 64 {
        // Flat patches from deep shadow to clipped.
        0 => gray([160, 700, 2_600, 9_000, 30_000, 140_000][x / 64]),
        // Fine gratings: vertical, then slanted, for moire and false color.
        1 => {
            let period = [2, 3, 4, 5, 7, 12][x / 64];
            let t = if y < 96 { x } else { x + y / 2 };
            let base = if (y / 16).is_multiple_of(2) {
                2_400
            } else {
                16_000
            };
            gray(base + base * 3 / 4 * wave(t, period) / 1024)
        }
        // Saturated blocks, thin colored lines and small lights.
        2 => {
            let colors = [
                [30_000, 4_000, 3_000],
                [3_000, 6_000, 34_000],
                [4_000, 24_000, 5_000],
                [36_000, 30_000, 3_000],
                [20_000, 3_000, 24_000],
                [1_600, 900, 500],
            ];
            if y < 160 {
                if x % 64 < 48 || y % 7 < 2 {
                    colors[x / 64]
                } else {
                    gray(5_000)
                }
            } else if x % 13 < 3 && y % 11 < 3 {
                colors[(x / 13) % 6]
            } else {
                gray(700)
            }
        }
        // A backlit edge with a purple fringe, a gradient and color mottling.
        _ => {
            if x < 128 {
                let edge = 56 + (y - 192) / 4;
                if x < edge {
                    gray(1_100)
                } else if x < edge + 3 {
                    [52_000, 30_000, 90_000]
                } else {
                    gray(100_000)
                }
            } else if x < 256 {
                gray(200 + (x as i64 - 128) * 300)
            } else {
                let a = wave(x + y / 3, 46);
                let b = wave(y * 2 + x / 5, 34);
                [3_000 + a, 3_000 - (a + b) / 3, 3_000 + b]
            }
        }
    }
}

fn channel(cfa: &str, x: usize, y: usize) -> usize {
    let side = if cfa.len() == 4 { 2 } else { 6 };
    match cfa.as_bytes()[(y % side) * side + x % side] {
        b'R' => 0,
        b'B' => 2,
        _ => 1,
    }
}

fn isqrt(v: i64) -> i64 {
    let (mut low, mut high) = (0, 1 << 16);
    while low < high {
        let mid = (low + high + 1) / 2;
        if mid * mid <= v {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
}

/// The clean camera color at one photosite, 0..=65535. Stands in for the AI
/// model's output, which must not depend on the renderer under test.
pub fn clean_camera(x: usize, y: usize) -> [u16; 3] {
    let light = light(x, y);
    std::array::from_fn(|c| {
        let (num, den) = NEUTRAL[c];
        (light[c] * num / den).clamp(0, WHITE - 1) as u16
    })
}

fn mosaic(cfa: &str, strength: i64, (black, white): (u32, u32)) -> Vec<u16> {
    let mut seed = 0x701_u32;
    let mut uniform = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        i64::from(seed >> 22) - 512
    };
    (0..WIDTH * HEIGHT)
        .map(|i| {
            let (x, y) = (i % WIDTH, i / WIDTH);
            let c = channel(cfa, x, y);
            let (num, den) = NEUTRAL[c];
            let signal = light(x, y)[c] * num / den;
            // Four uniform draws give a bell shape. The standard deviation
            // is about `sigma`: shot noise plus a read floor.
            let bell = uniform() + uniform() + uniform() + uniform();
            let sigma = strength * (isqrt(signal) / 2 + 20);
            let value = signal + bell * sigma / 591;
            let sensor = i64::from(black) + value * i64::from(white - black) / WHITE;
            sensor.clamp(0, i64::from(white)) as u16
        })
        .collect()
}

fn levels(bits: u32) -> (u32, u32) {
    (1 << (bits - 5), (1 << bits) - 1)
}

pub fn scene(name: &str) -> DecodedRaw {
    let (_, cfa, strength, bits) = *SCENES
        .iter()
        .find(|scene| scene.0 == name)
        .unwrap_or_else(|| panic!("unknown scene {name}"));
    let (black, white) = levels(bits);
    DecodedRaw {
        width: WIDTH,
        height: HEIGHT,
        samples: mosaic(cfa, strength, (black, white)),
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
        metadata: ImageMetadata {
            make: "Synthetic".into(),
            model: "Reference chart".into(),
            lens: None,
            iso: Some(if strength == 1 { 100 } else { 6400 }),
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: Orientation::Normal,
            width: WIDTH as u32,
            height: HEIGHT as u32,
            cfa_pattern: cfa.into(),
            cpp: 1,
            bits_per_sample: bits as u8,
            white_level: white,
            black_levels: vec![black as f32; 4],
            wb_coeffs: WB,
            color_matrix: XYZ_TO_CAMERA,
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        },
    }
}
