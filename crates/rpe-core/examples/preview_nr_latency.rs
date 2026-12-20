//! Synthetic fit-preview benchmark for cached develop slider drags (#491).
//! cargo run -p rpe-core --example preview_nr_latency -- 5
//! The optional downsample defaults to 5. Same camera data, five threads,
//! no filesystem inputs. Compare checksums only on the same build target.
use rpe_core::{
    color, CpuRenderer, DecodedRaw, DevelopSettings, ProcessVersion, RenderParams, Sharpen,
};
use std::time::Instant;

fn synthetic(width: usize, height: usize) -> DecodedRaw {
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"RGGB","orientation":"Normal",
        "width":width, "height":height, "cfa_pattern":"RGGB","bits_per_sample":12,
        "white_level":4095, "black_levels":([0.;4]),"wb_coeffs":[2.0,1.0,1.5,1.0],
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let mut rng = 491_u32;
    let samples = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            let level = if (x / 63 + y / 105) & 1 == 0 {
                220
            } else {
                900
            };
            level + (rng % 320) as u16
        })
        .collect();
    DecodedRaw {
        width,
        height,
        samples,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn main() {
    let ds = std::env::args()
        .nth(1)
        .map(|s| s.parse::<usize>().unwrap())
        .unwrap_or(5);
    assert!((2..=8).contains(&ds));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(5)
        .build()
        .unwrap();
    let raw = synthetic(1280 * ds, 800 * ds);
    let cpu = CpuRenderer::default();
    let head = pool.install(|| {
        cpu.working_image(
            &raw,
            &RenderParams {
                downsample: ds,
                region: None,
            },
            None,
        )
        .unwrap()
    });
    for run in [
        "V1",
        "V2 exposure",
        "V2 luminance",
        "V2 detail",
        "V2 radius",
    ] {
        let mut times = Vec::new();
        let mut checksum = 0u64;
        for i in 0..=10 {
            let mut edits = DevelopSettings {
                process_version: if run == "V1" {
                    ProcessVersion::V1
                } else {
                    ProcessVersion::V2
                },
                color_nr: 25.,
                luma_nr: 50.,
                sharpen: Sharpen {
                    amount: 0.,
                    ..Default::default()
                },
                ..Default::default()
            };
            match run {
                "V2 luminance" => edits.luma_nr = 10. * i as f32,
                "V2 detail" => {
                    edits.luma_detail = 10. * i as f32;
                    edits.luma_contrast = 5. * i as f32;
                }
                "V2 radius" => edits.color_nr = 25. + 7.5 * i as f32,
                _ => edits.exposure = i as f32 * 0.1 - 0.5,
            }
            let start = Instant::now();
            let image = pool.install(|| cpu.render_working(&head, &raw, &edits, None).unwrap());
            times.push(start.elapsed().as_secs_f64() * 1e3);
            for byte in image.rgba {
                checksum = checksum.wrapping_mul(31).wrapping_add(u64::from(byte));
            }
        }
        let first = times.remove(0);
        times.sort_by(f64::total_cmp);
        println!(
            "1/{ds} {run:>12}: first {first:>6.2} ms, median {:>6.2} ms, checksum {checksum:016x}",
            (times[4] + times[5]) * 0.5
        );
    }
}
