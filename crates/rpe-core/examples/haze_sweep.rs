//! Offline #495 comparison. See docs/spatial-haze.md for the exact protocol.
use rpe_core::{
    decode, render::haze::Candidate, CpuRenderer, DecodedRaw, DevelopSettings, RenderParams,
    RenderedImage,
};
use std::{env, error::Error, fs, path::Path, time::Instant};

/// An RGGB landscape target with a bright sky, dark branches and a depth
/// gradient over a textured foreground. No photograph or reference required.
fn synthetic() -> DecodedRaw {
    let (width, height) = (1920usize, 1080usize);
    let mut samples = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let c = [[0, 1], [1, 2]][y % 2][x % 2];
            let u = x as f32 / width as f32;
            let v = y as f32 / height as f32;
            let sky = [0.335, 0.42, 0.50][c];
            let radiance = if y < 360 {
                if x.abs_diff(650 + y / 2) < 3 || x.abs_diff(996 - y) < 2 {
                    0.007
                } else {
                    sky
                }
            } else {
                let far = 0.55 * u;
                let j = if (x / 24 + y / 24) & 1 == 0 {
                    0.018
                } else {
                    0.135
                };
                (j + 0.012 * v) * (1. - far) + far * sky
            };
            samples.push((radiance * 4095.) as u16);
        }
    }
    let metadata = serde_json::from_value(serde_json::json!({
            "make":"Synthetic","model":"Haze chart","orientation":"Normal",
            "width":width,"height":height,"cfa_pattern":"RGGB","cpp":1,
            "bits_per_sample":12,"white_level":4095,"black_levels":[0,0,0,0],
            "wb_coeffs":[1.,1.,1.,1.],
            "color_matrix":[[3.24045,-1.53714,-0.49853],[-0.96927,1.87601,0.04156],[0.05564,-0.20403,1.05723]]
        })).unwrap();
    DecodedRaw {
        metadata,
        width,
        height,
        samples,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
    }
}

fn report(dir: &Path, name: &str, image: &RenderedImage) -> Result<(), Box<dyn Error>> {
    let (mut black, mut white) = (0usize, 0usize);
    for px in image.rgba.chunks_exact(4) {
        black += usize::from(px[..3].contains(&0));
        white += usize::from(px[..3].contains(&255));
    }
    println!(
        "{name}: {}x{} any_channel_zero={black} any_channel_255={white}",
        image.width, image.height
    );
    image::save_buffer_with_format(
        dir.join(format!("{name}.png")),
        &image.rgba,
        image.width.try_into()?,
        image.height.try_into()?,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )?;
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [source, amount, max_dim, dir] = args.as_slice() else {
        return Err("usage: haze_sweep RAW|--synthetic AMOUNT MAX_DIM NEW_DIRECTORY".into());
    };
    let amount = amount.to_string_lossy().parse::<f32>()?;
    let size = max_dim.to_string_lossy().parse::<usize>()?;
    if !(-100.0..=100.0).contains(&amount) || size == 0 {
        return Err("Use a slider value from -100 to 100 and a positive size.".into());
    }
    let dir = Path::new(dir);
    if dir.exists() {
        return Err("Choose a new output directory.".into());
    }
    let raw = if source == "--synthetic" {
        synthetic()
    } else {
        decode(Path::new(source))?
    };
    let cpu = CpuRenderer::default();
    let head = cpu
        .working_image(&raw, &RenderParams::for_max_dim(&raw, size), None)
        .ok_or("head failed")?;
    let settings = DevelopSettings {
        dehaze: amount,
        ..Default::default()
    };
    let start = Instant::now();
    let baseline = cpu
        .render_working(&head, &raw, &settings, None)
        .ok_or("baseline failed")?;
    let baseline_time = start.elapsed();
    let start = Instant::now();
    let plan = Candidate::prepare(&cpu, &head, &raw, &settings, None).ok_or("analysis failed")?;
    let prepare = start.elapsed();
    let start = Instant::now();
    let trial = plan.render(amount, None).ok_or("candidate failed")?;
    let render = start.elapsed();
    println!("amount={amount} map={:?} airlight={:?} baseline={baseline_time:?} prepare={prepare:?} render={render:?}",
        plan.field().dimensions(),plan.field().airlight());
    if (trial.width, trial.height) != (baseline.width, baseline.height)
        || (amount == 0. && trial != baseline)
    {
        return Err("Geometry or zero-amount comparison failed.".into());
    }
    fs::create_dir(dir)?;
    report(dir, "baseline", &baseline)?;
    report(dir, "candidate", &trial)
}
