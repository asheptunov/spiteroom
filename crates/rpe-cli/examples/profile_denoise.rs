//! Diagnostic-only Windows denoise benchmark; accepts an explicit ONNX graph.
//! Never replaces the application model or changes its verified download pins.
use anyhow::{Context, Result};
use rpe_ai::{denoise::Backend, denoise_tiles};
use rpe_core::{denoise_color::DenoiseColor, AiPlate, CpuRenderer, DevelopSettings, RenderParams};
use std::{path::PathBuf, time::Instant};
fn main() -> Result<()> {
    println!("runtime={}", ort::info());
    let args: Vec<_> = std::env::args().skip(1).collect();
    anyhow::ensure!(
        args.len() >= 3,
        "RAW GRAPH OUTPUT_DIR [cpu] [full] [crop=x,y,width,height] [profile]"
    );
    let out = PathBuf::from(&args[2]);
    std::fs::create_dir_all(&out)?;
    let decoding = Instant::now();
    let raw = rpe_core::decode(std::path::Path::new(&args[0])).context("decode evaluation RAW")?;
    println!(
        "source={} camera={} {} iso={:?} sensor={}x{}",
        args[0], raw.metadata.make, raw.metadata.model, raw.metadata.iso, raw.width, raw.height
    );
    println!("raw_decode_seconds={}", decoding.elapsed().as_secs_f64());
    let cpu = args.iter().any(|s| s == "cpu");
    anyhow::ensure!(
        cpu || cfg!(target_os = "windows"),
        "accelerated profiling currently supports Windows DirectML; use cpu for a CPU diagnostic"
    );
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
    let manual = renderer
        .render_working(&head, &raw, &settings, None)
        .context("ordinary render")?;
    println!(
        "ordinary_full_resolution_seconds={}",
        started.elapsed().as_secs_f64()
    );
    save(&out.join("manual-color60-luma35.png"), &manual)?;
    let path = PathBuf::from(&args[1]);
    for trial in 1..=3 {
        let started = Instant::now();
        let mut model = Measured::load(
            &path,
            cpu,
            if args.iter().any(|s| s == "profile") {
                Some(out.join(format!("ort-trial-{trial}")))
            } else {
                None
            },
        )?;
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
        println!(
            "trial={trial} native_inference_seconds={} preparation_assembly_seconds={}",
            model.native,
            inference - model.native
        );
        if args.iter().any(|s| s == "profile") {
            println!("profile={}", model.session.end_profiling()?);
        }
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

struct Measured {
    session: ort::session::Session,
    provider: String,
    native: f64,
}
impl Measured {
    fn load(path: &std::path::Path, cpu: bool, profile: Option<PathBuf>) -> Result<Self> {
        let mut builder = ort::session::Session::builder()?
            .with_intra_threads(2)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?
            .with_parallel_execution(false)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?
            .with_memory_pattern(false)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?
            .with_dimension_override("batch", 1)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?
            .with_dimension_override("height", 512)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?
            .with_dimension_override("width", 512)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        #[cfg(windows)]
        if !cpu {
            builder = builder
                .with_execution_providers([ort::ep::DirectML::default().build().error_on_failure()])
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        }
        if let Some(path) = profile {
            builder = builder
                .with_profiling(path)
                .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        }
        Ok(Self {
            session: builder
                .commit_from_file(path)
                .map_err(|e| anyhow::anyhow!(e.to_string()))?,
            provider: if cpu { "CPU" } else { "DirectML" }.into(),
            native: 0.0,
        })
    }
}
impl Backend for Measured {
    fn infer(&mut self, input: Vec<f32>) -> Result<Vec<f32>, rpe_ai::AiError> {
        let fail = |e: ort::Error| rpe_ai::AiError::Inference(e.to_string());
        let tensor =
            ort::value::Tensor::from_array(([1usize, 3, 512, 512], input)).map_err(fail)?;
        let started = Instant::now();
        let output = self
            .session
            .run(ort::inputs!["image"=>tensor])
            .map_err(fail)?;
        let (shape, values) = output
            .get("denoised")
            .ok_or_else(|| rpe_ai::AiError::Inference("missing output".into()))?
            .try_extract_tensor::<f32>()
            .map_err(fail)?;
        if shape.as_ref() != [1, 3, 512, 512] || values.iter().any(|v| !v.is_finite()) {
            return Err(rpe_ai::AiError::Inference("invalid output".into()));
        }
        let result = values.to_vec();
        self.native += started.elapsed().as_secs_f64();
        Ok(result)
    }
}
