//! Compare two native demosaic heads on one private, pre-orientation RAW crop.
//! cargo run -p rpe-core --example demosaic_probe -- INPUT.RAW X Y NEW_DIR [SIZE [default|edge]]

use rpe_core::{decode, micro, render::demosaic, CpuRenderer, DevelopSettings, RenderParams};
use std::{env, error::Error, fs, path::PathBuf, time::Instant};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or("expected RAW path")?);
    let x = args.next().ok_or("expected x")?.to_string_lossy().parse()?;
    let y = args.next().ok_or("expected y")?.to_string_lossy().parse()?;
    let dest = PathBuf::from(args.next().ok_or("expected new output directory")?);
    let size: usize = args
        .next()
        .map(|s| s.to_string_lossy().parse())
        .transpose()?
        .unwrap_or(512);
    let methods: &[(&str, bool)] = match args.next() {
        Some(mode) if mode == "edge" => &[("edge", true)],
        Some(mode) if mode == "default" => &[("default", false)],
        None => &[("default", false), ("edge", true)],
        Some(_) => return Err("expected default or edge".into()),
    };
    if args.next().is_some() || size < 32 {
        return Err("expected INPUT.RAW X Y NEW_DIR [SIZE [default|edge]], minimum size 32".into());
    }
    let raw = decode(&path)?;
    if !demosaic::supported(&raw.metadata) {
        return Err("expected a Bayer or X-Trans photo".into());
    }
    let cpu = CpuRenderer::default();
    let params = RenderParams::for_region(x, y, size, size);
    let mut settings = DevelopSettings {
        color_nr: 0.,
        luma_nr: 0.,
        ..Default::default()
    };
    settings.upgrade_process();
    settings.sharpen.amount = 0.;
    let mut render = |trial| {
        settings.edge_demosaic = trial;
        let start = Instant::now();
        let head = cpu.working_image_for_settings(&raw, &params, &settings, None);
        let ms = start.elapsed().as_secs_f64() * 1000.;
        let head = head.ok_or("cancelled")?;
        if head.width != size || head.height != size {
            return Err::<_, Box<dyn Error>>("crop exceeds the render area".into());
        }
        let image = cpu
            .render_working(&head, &raw, &settings, None)
            .ok_or("render failed")?;
        Ok((ms, image))
    };
    // Isolate a single method when measuring the process high-water mark.
    for &(_, trial) in methods.iter().rev() {
        render(trial)?;
    }
    fs::create_dir(&dest)?;
    println!("method head_ms flat_chroma false_color luma_acutance");
    for &(name, trial) in methods {
        let (ms, image) = render(trial)?;
        let m = micro::measure(&image);
        println!(
            "{name} {ms:.2} {:.4} {:.4} {:.4}",
            m.chroma_noise, m.false_color, m.luma_acutance
        );
        image::save_buffer_with_format(
            dest.join(format!("{name}.png")),
            &image.rgba,
            image.width as u32,
            image.height as u32,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
    }
    Ok(())
}
