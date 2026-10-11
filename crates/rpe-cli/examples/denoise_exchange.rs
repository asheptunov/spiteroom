//! Diagnostic exchange with isolated Python ONNX backends; never used by the app.
use anyhow::{Context, Result};
use rpe_core::{denoise_color::DenoiseColor, AiPlate, CpuRenderer, DevelopSettings, RenderParams};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::Path,
    time::Instant,
};
#[path = "denoise_exchange/bridge.rs"]
mod bridge;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    anyhow::ensure!(
        args.len() >= 3,
        "export|srgb|camera RAW DIRECTORY [PREDICTION_F32]"
    );
    let out = Path::new(&args[2]);
    std::fs::create_dir_all(out)?;
    let raw = rpe_core::decode(Path::new(&args[1]))?;
    let renderer = CpuRenderer::default();
    let start = Instant::now();
    let mut head = renderer
        .working_image(
            &raw,
            &RenderParams {
                downsample: 1,
                region: None,
            },
            None,
        )
        .context("working image")?;
    let color = DenoiseColor::new(&raw.metadata);
    println!("working_image_seconds={}", start.elapsed().as_secs_f64());
    if args[0] == "export" {
        let start = Instant::now();
        let mut rgb = BufWriter::new(File::create(out.join("srgb.f32"))?);
        for &pixel in head.camera_rgb() {
            for value in color.encode(pixel) {
                rgb.write_all(&value.to_le_bytes())?;
            }
        }
        rgb.flush()?;
        println!(
            "encode_and_export_seconds={}",
            start.elapsed().as_secs_f64()
        );
        let mut mosaic = BufWriter::new(File::create(out.join("sensor.u16"))?);
        for &value in &raw.samples {
            mosaic.write_all(&value.to_le_bytes())?;
        }
        mosaic.flush()?;
        let m = &raw.metadata;
        let rect =
            m.crop_area
                .or(m.active_area)
                .unwrap_or([0, 0, raw.width as u32, raw.height as u32]);
        std::fs::write(out.join("metadata.json"), format!(
            "{{\"width\":{},\"height\":{},\"sensor_width\":{},\"sensor_height\":{},\"cfa\":\"{}\",\"white\":{},\"black\":{:?},\"wb\":{:?},\"crop\":{:?},\"camera_matrix\":{:?}}}",
            head.width,head.height,raw.width,raw.height,m.cfa_pattern,m.white_level,m.black_levels,m.wb_coeffs,rect,m.color_matrix))?;
    } else if args[0] == "bridge" {
        anyhow::ensure!(args.len() == 6, "bridge RAW DIRECTORY PYTHON SCRIPT CONFIG");
        for trial in 1..=3 {
            let (mut backend, load) = bridge::Bridge::new(&args[3], &args[4], &args[5])?;
            let start = Instant::now();
            let pixels = rpe_ai::denoise_tiles::run(
                &mut backend,
                head.camera_rgb(),
                (head.width, head.height),
                |p| color.encode(p),
                |s, p| color.decode(s, p),
                || false,
                |_| {},
            )?;
            let processing = start.elapsed().as_secs_f64();
            println!("trial={trial} model_load_seconds={load} native_seconds={} engine_processing_seconds={processing} bridge_overhead_seconds={} engine_preparation_assembly_seconds={}",backend.native,backend.exchange-backend.native,processing-backend.exchange);
            let plate = AiPlate::new(head.width, head.height, pixels).context("AI plate")?;
            renderer.set_ai_plate(&mut head, Some(plate));
        }
    } else {
        anyhow::ensure!(
            args[0] == "srgb" || args[0] == "camera",
            "unknown exchange mode"
        );
        let path = args.get(3).context("prediction path required")?;
        let mut input = BufReader::new(File::open(path)?);
        let start = Instant::now();
        let mut pixels = Vec::with_capacity(head.width * head.height);
        for &source in head.camera_rgb() {
            let mut predicted = [0.0f32; 3];
            for value in &mut predicted {
                let mut bytes = [0u8; 4];
                input.read_exact(&mut bytes)?;
                *value = f32::from_le_bytes(bytes);
                anyhow::ensure!(value.is_finite(), "nonfinite prediction");
            }
            pixels.push(if args[0] == "srgb" {
                color.decode(source, predicted)
            } else {
                predicted.map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
            });
        }
        let mut extra = [0u8; 1];
        anyhow::ensure!(
            input.read(&mut extra)? == 0,
            "unexpected extra prediction data"
        );
        let plate = AiPlate::new(head.width, head.height, pixels).context("AI plate")?;
        renderer.set_ai_plate(&mut head, Some(plate));
        println!(
            "decode_and_import_seconds={}",
            start.elapsed().as_secs_f64()
        );
    }
    for amount in [0.0, 50.0, 100.0] {
        let mut settings = DevelopSettings {
            color_nr: 60.0,
            luma_nr: 35.0,
            ..Default::default()
        };
        settings.ai_denoise.enabled = amount > 0.0;
        settings.ai_denoise.amount = amount;
        let start = Instant::now();
        let image = renderer
            .render_working(&head, &raw, &settings, None)
            .context("render")?;
        println!(
            "amount={amount} render_seconds={}",
            start.elapsed().as_secs_f64()
        );
        image::save_buffer(
            out.join(format!("amount-{}.png", amount as u32)),
            &image.rgba,
            image.width as u32,
            image.height as u32,
            image::ColorType::Rgba8,
        )?;
    }
    Ok(())
}
