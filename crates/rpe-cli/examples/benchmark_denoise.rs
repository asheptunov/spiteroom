//! Release-mode RAW evaluation: RAW MODEL_DIR OUTPUT_DIR [cpu] [full] [sweep].
use anyhow::{Context, Result};
use rpe_ai::{denoise::Model, denoise_store, denoise_tiles};
use rpe_core::{denoise_color::DenoiseColor, AiPlate, CpuRenderer, DevelopSettings, RenderParams};
use std::{path::PathBuf, time::Instant};
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    anyhow::ensure!(
        args.len() >= 3,
        "RAW MODEL_DIR OUTPUT_DIR [cpu] [full] [sweep]"
    );
    let out = PathBuf::from(&args[2]);
    std::fs::create_dir_all(&out)?;
    let raw = rpe_core::decode(std::path::Path::new(&args[0])).context("decode evaluation RAW")?;
    println!(
        "source={} camera={} {} iso={:?} sensor={}x{}",
        args[0], raw.metadata.make, raw.metadata.model, raw.metadata.iso, raw.width, raw.height
    );
    let cpu = args.iter().any(|s| s == "cpu");
    let full = args.iter().any(|s| s == "full");
    let crop = args
        .iter()
        .find_map(|s| s.strip_prefix("crop="))
        .map(|s| {
            let values: Vec<usize> = s
                .split(',')
                .map(str::parse)
                .collect::<std::result::Result<_, _>>()?;
            anyhow::ensure!(values.len() == 4, "crop=x,y,width,height");
            Ok::<_, anyhow::Error>((values[0], values[1], values[2], values[3]))
        })
        .transpose()?;
    let params = RenderParams {
        downsample: 1,
        region: if full {
            None
        } else {
            Some(crop.unwrap_or((raw.width / 2 - 256, raw.height / 2 - 256, 512, 512)))
        },
    };
    let renderer = CpuRenderer::default();
    let color = DenoiseColor::new(&raw.metadata);
    let started = Instant::now();
    let mut head = renderer
        .working_image(&raw, &params, None)
        .context("head")?;
    let mut settings = DevelopSettings {
        color_nr: 60.0,
        luma_nr: 35.0,
        ..Default::default()
    };
    if args.iter().any(|s| s == "sweep") {
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        rpe_core::develop::set_ai_denoise(&mut edit, true);
        let model_path = denoise_store::verified(std::path::Path::new(&args[1]))?;
        let started = Instant::now();
        let mut model = Model::load(&model_path, cpu)?;
        println!(
            "provider={} model_load_seconds={}",
            model.provider,
            started.elapsed().as_secs_f64()
        );
        let started = Instant::now();
        let pixels = denoise_tiles::run_cached(
            &mut model,
            head.camera_rgb(),
            (head.width, head.height),
            |p| color.prepare(p),
            |s, c, p| color.decode_prepared(s, c, p),
            || false,
            |p| {
                if p.completed % 20 == 0 {
                    eprintln!("tiles={}/{}", p.completed, p.total)
                }
            },
        )?;
        println!("inference_seconds={}", started.elapsed().as_secs_f64());
        drop(model);
        let plate = AiPlate::new(head.width, head.height, pixels).context("plate")?;
        renderer.set_ai_plate(&mut head, Some(plate));
        // Same plate, process and sharpening as the new edits. Zero
        // reproduces the unfiltered sensor contribution for comparison.
        let mut legacy = edit.clone();
        legacy.ai_denoise.prior_manual = None;
        for amount in [0, 50, 100] {
            legacy.ai_denoise.set_amount(amount as f32);
            let image = renderer
                .render_working(&head, &raw, &legacy, None)
                .context("legacy render")?;
            save(&out.join(format!("ai-legacy-{amount}.png")), &image)?;
        }
        for (amount, luma, color) in [
            (1, 0, 0),
            (30, 0, 0),
            (50, 0, 0),
            (75, 0, 0),
            (100, 0, 0),
            (50, 50, 0),
            (50, 0, 25),
            (50, 50, 25),
        ] {
            edit.ai_denoise.set_amount(amount as f32);
            edit.luma_nr = luma as f32;
            edit.color_nr = color as f32;
            let started = Instant::now();
            let image = renderer
                .render_working(&head, &raw, &edit, None)
                .context("AI render")?;
            println!(
                "amount={amount} luma={luma} color={color} cached_render_seconds={}",
                started.elapsed().as_secs_f64()
            );
            save(
                &out.join(format!("ai-{amount}-luma-{luma}-color-{color}.png")),
                &image,
            )?;
        }
        return Ok(());
    }
    let manual = renderer
        .render_working(&head, &raw, &settings, None)
        .context("ordinary render")?;
    println!(
        "ordinary_full_resolution_seconds={}",
        started.elapsed().as_secs_f64()
    );
    save(&out.join("manual-color60-luma35.png"), &manual)?;
    let path = denoise_store::verified(std::path::Path::new(&args[1]))?;
    for trial in 1..=3 {
        let started = Instant::now();
        let mut model = Model::load(&path, cpu)?;
        let load = started.elapsed().as_secs_f64();
        let started = Instant::now();
        let pixels = denoise_tiles::run(
            &mut model,
            head.camera_rgb(),
            (head.width, head.height),
            |p| color.encode(p),
            |s, p| color.decode(s, p),
            || false,
            |p| {
                if p.completed % 20 == 0 || p.completed == p.total {
                    eprintln!("trial={trial} tiles={}/{}", p.completed, p.total);
                }
            },
        )?;
        let inference = started.elapsed().as_secs_f64();
        let plate = AiPlate::new(head.width, head.height, pixels).context("plate")?;
        renderer.set_ai_plate(&mut head, Some(plate));
        settings.ai_denoise.enabled = true;
        for amount in [50.0, 100.0] {
            settings.ai_denoise.amount = amount;
            let started = Instant::now();
            let image = renderer
                .render_working(&head, &raw, &settings, None)
                .context("AI render")?;
            let latency = started.elapsed().as_secs_f64();
            println!("trial={trial} provider={} dimensions={}x{} model_load_seconds={load} inference_seconds={inference} amount={amount} cached_render_seconds={latency}",model.provider,head.width,head.height);
            if trial == 3 {
                save(&out.join(format!("ai-amount{}.png", amount as u32)), &image)?;
            }
        }
    }
    Ok(())
}
fn save(path: &std::path::Path, image: &rpe_core::RenderedImage) -> Result<()> {
    image::save_buffer(
        path,
        &image.rgba,
        image.width as u32,
        image.height as u32,
        image::ColorType::Rgba8,
    )?;
    Ok(())
}
