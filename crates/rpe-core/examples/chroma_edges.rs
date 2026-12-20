//! Reproduce #480 in isolated 1:1 crops. Output is private, local diagnostics.
//! cargo run -p rpe-core --example chroma_edges -- INPUT.RAW X Y NEW_FOLDER
use rpe_core::{
    decode, micro, render::render_chroma_working, CpuRenderer, DevelopSettings, RenderParams,
    Renderer,
};
use std::{env, error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().ok_or("expected RAW path")?;
    let raw = decode(Path::new(&path))?;
    let cpu = CpuRenderer::default();
    let x = args.next().ok_or("expected x")?;
    if x == "--preview" {
        let dst = args.next().ok_or("expected new output directory")?;
        fs::create_dir(&dst)?;
        let r = cpu
            .render(
                &raw,
                &DevelopSettings::default(),
                &RenderParams::for_max_dim(&raw, 960),
            )?
            .image;
        println!(
            "{}x{} preview {}x{}",
            raw.width, raw.height, r.width, r.height
        );
        image::save_buffer_with_format(
            Path::new(&dst).join("preview.png"),
            &r.rgba,
            r.width as u32,
            r.height as u32,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
        return Ok(());
    };
    let x: usize = x.to_string_lossy().parse()?;
    let y: usize = args.next().ok_or("expected y")?.to_string_lossy().parse()?;
    let dest = args.next().ok_or("expected output directory")?;
    let dest = Path::new(&dest);
    let head = cpu
        .working_image(&raw, &RenderParams::for_region(x, y, 512, 512), None)
        .ok_or("head failed")?;
    if (head.width, head.height) != (512, 512) {
        return Err("crop outside image".into());
    }
    fs::create_dir(dest)?;
    println!("source color luma sharpening flat_chroma false_color acutance");
    for (color_nr, luma_nr, sharp) in [
        (0., 0., false),
        (60., 0., false),
        (0., 35., true),
        (20., 35., true),
        (40., 35., true),
        (60., 35., true),
        (60., 0., true),
        (60., 70., true),
    ] {
        let mut s = DevelopSettings {
            color_nr,
            luma_nr,
            ..Default::default()
        };
        if !sharp {
            s.sharpen.amount = 0.;
        }
        let old = cpu
            .render_working(&head, &raw, &s, None)
            .ok_or("render failed")?;
        let new = render_chroma_working(&cpu, &head, &raw, &s)?;
        if color_nr == 0. {
            assert_eq!(old, new);
        }
        for (name, r) in [("v1", old), ("joint", new)] {
            let m = micro::measure(&r);
            let sh = s.sharpen.amount;
            println!(
                "{name} {color_nr} {luma_nr} {sh} {:.3} {:.3} {:.3}",
                m.chroma_noise, m.false_color, m.luma_acutance
            );
            image::save_buffer_with_format(
                dest.join(format!("{name}-c{color_nr}-l{luma_nr}-s{sh}.png")),
                &r.rgba,
                r.width as u32,
                r.height as u32,
                image::ColorType::Rgba8,
                image::ImageFormat::Png,
            )?;
        }
    }
    Ok(())
}
