//! Compare the original and bounded production tile loops through the real native worker.
use anyhow::{Context, Result};
use rpe_core::{denoise_color::DenoiseColor, CpuRenderer, RenderParams};
use std::{path::Path, time::Instant};

fn main() -> Result<()> {
    if let Some(result) = rpe_ai::denoise_worker::entry() {
        return result.map_err(anyhow::Error::msg);
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    anyhow::ensure!(args.len() == 3, "RAW MODELS_DIRECTORY REPORT_JSON");
    let start = Instant::now();
    let raw = rpe_core::decode(Path::new(&args[0]))?;
    let renderer = CpuRenderer::default();
    let head = renderer
        .working_image(
            &raw,
            &RenderParams {
                downsample: 1,
                region: None,
            },
            None,
        )
        .context("working image")?;
    let raw_seconds = start.elapsed().as_secs_f64();
    let path = rpe_ai::denoise_store::verified(Path::new(&args[1]))?;
    let start = Instant::now();
    let mut model = rpe_ai::denoise::Model::load(&path, false)?;
    let startup = start.elapsed().as_secs_f64();
    anyhow::ensure!(
        model.provider == "TensorRT RTX",
        "TensorRT not active: {}",
        model.provider
    );
    let color = DenoiseColor::new(&raw.metadata);
    let mut baseline = None;
    let mut rows = Vec::new();
    for cached in [false, true] {
        for trial in 1..=3 {
            let start = Instant::now();
            let pixels = if cached {
                rpe_ai::denoise_tiles::run_cached(
                    &mut model,
                    head.camera_rgb(),
                    (head.width, head.height),
                    |s| color.prepare(s),
                    |s, prepared, p| color.decode_prepared(s, prepared, p),
                    || false,
                    |_| {},
                )?
            } else {
                rpe_ai::denoise_tiles::run(
                    &mut model,
                    head.camera_rgb(),
                    (head.width, head.height),
                    |s| color.encode(s),
                    |s, p| color.decode(s, p),
                    || false,
                    |_| {},
                )?
            };
            let processing = start.elapsed().as_secs_f64();
            let different = baseline.as_ref().map_or(0, |reference: &Vec<[u16; 3]>| {
                reference
                    .iter()
                    .zip(&pixels)
                    .filter(|(a, b)| a != b)
                    .count()
            });
            anyhow::ensure!(
                different == 0,
                "{different} changed pixels in cached/reference or repeated inference"
            );
            if baseline.is_none() {
                baseline = Some(pixels);
            }
            let row = serde_json::json!({"cached":cached,"trial":trial,"processing_seconds":processing,"changed_pixels":different});
            println!("{row}");
            rows.push(row);
        }
    }
    std::fs::write(
        &args[2],
        serde_json::to_vec_pretty(
            &serde_json::json!({"provider":model.provider,"raw":args[0],"dimensions":[head.width,head.height],"raw_and_working_seconds":raw_seconds,"session_startup_seconds":startup,"trials":rows,"excluded":["final develop render","GUI texture upload"],"prepared_color_cache_cap_bytes":128*1024*1024}),
        )?,
    )?;
    Ok(())
}
