//! Compare manual Luminance settings on the same noisy Bayer frame (#490).
//! Run `cargo test -p rpe-core --test manual_nr -- --nocapture` for the table.
//! A synthetic contrast measurement complements the real 1:1 crops in
//! micro_samples, where noise itself can increase measured acutance.

use rpe_core::{
    color, CpuRenderer, DecodedRaw, DevelopSettings, ImageMetadata, Orientation, Profile,
    RenderParams, RenderedImage, Renderer, Sharpen,
};

const PATCH: usize = 128;
const WIDTH: usize = 3 * PATCH;
const MARGIN: usize = 16;

// Flat, fine and coarse. Slant the gratings to sample different Bayer and
// filter-grid phases. The inner 96 columns contain whole cycles in each row.
fn pattern(x: usize, y: usize) -> f64 {
    let period = match x / PATCH {
        0 => return 0.0,
        1 => 6.0,
        _ => 24.0,
    };
    (std::f64::consts::TAU * (x as f64 + y as f64 / 4.0) / period).cos()
}

fn chart() -> DecodedRaw {
    let mut seed = 490_u32;
    let samples = (0..WIDTH * PATCH)
        .map(|i| {
            // Fixed uniform noise per photosite, independent of the signal.
            // The synthetic noise has no camera or ISO calibration.
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = 150.0 * (2.0 * f64::from(seed) / f64::from(u32::MAX) - 1.0);
            (820.0 + 100.0 * pattern(i % WIDTH, i / WIDTH) + noise).round() as u16
        })
        .collect();
    DecodedRaw {
        width: WIDTH,
        height: PATCH,
        samples,
        as_shot_estimate: Default::default(),
        metadata: ImageMetadata {
            make: "Synthetic".into(),
            model: "Noise chart".into(),
            lens: None,
            iso: None,
            shutter_speed: None,
            aperture: None,
            focal_length: None,
            captured_at: None,
            orientation: Orientation::Normal,
            width: WIDTH as u32,
            height: PATCH as u32,
            cfa_pattern: "RGGB".into(),
            cpp: 1,
            bits_per_sample: 12,
            white_level: 4095,
            black_levels: vec![0.0; 4],
            wb_coeffs: [1.0; 4],
            color_matrix: color::invert3(&color::SRGB_TO_XYZ_D65).unwrap(),
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        },
    }
}

// Standard deviation of the flat patch and the signed amplitude of each
// grating in L*. Projecting onto the input cosine rejects unrelated detail.
fn measure(image: &RenderedImage) -> [f64; 3] {
    assert_eq!((image.width, image.height), (WIDTH, PATCH));
    let mut mean = 0.0;
    let mut energy = 0.0;
    let mut amplitude = [0.0; 2];
    for y in MARGIN..PATCH - MARGIN {
        for x in MARGIN..PATCH - MARGIN {
            let lightness = |x| {
                let i = (y * WIDTH + x) * 4;
                let rgb = image.rgba[i..i + 3].try_into().unwrap();
                f64::from(color::srgb8_to_lab(rgb)[0])
            };
            let flat = lightness(x);
            mean += flat;
            energy += flat * flat;
            for (j, sum) in amplitude.iter_mut().enumerate() {
                let col = x + (j + 1) * PATCH;
                *sum += lightness(col) * pattern(col, y);
            }
        }
    }
    let n = (PATCH - 2 * MARGIN).pow(2) as f64;
    let noise = (energy / n - (mean / n).powi(2)).max(0.0).sqrt();
    [noise, 2.0 * amplitude[0] / n, 2.0 * amplitude[1] / n]
}

#[test]
fn manual_luminance_reduces_flat_noise_and_preserves_visible_structure() {
    let raw = chart();
    let renderer = CpuRenderer::default();
    let render = |luma_nr| {
        let settings = DevelopSettings {
            profile: Profile::Linear,
            color_nr: 25.0,
            luma_nr,
            sharpen: Sharpen {
                amount: 0.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let output = renderer
            .render(&raw, &settings, &RenderParams::full())
            .unwrap();
        measure(&output.image)
    };
    let [noise, fine, coarse] = render(0.0);
    assert!(
        noise > 1.0 && fine > 1.0 && coarse > 1.0,
        "chart must resolve all three signals"
    );
    println!("Luminance | flat SD (L*) | 6 px contrast | 24 px contrast");
    println!("        0 | {noise:12.3} |        100.0% |         100.0%");
    for amount in [25.0, 50.0, 75.0, 100.0] {
        let [sd, a, b] = render(amount);
        println!(
            "{amount:9} | {sd:12.3} | {:12.1}% | {:13.1}%",
            100.0 * a / fine,
            100.0 * b / coarse
        );
        assert!(sd < noise, "Luminance {amount} did not reduce flat noise");
        assert!(b > 0.5 * coarse, "Luminance {amount} erased broad stripes");
        if amount == 25.0 {
            assert!(a > 0.5 * fine, "mild denoising erased fine stripes");
        }
    }
}
