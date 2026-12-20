//! Headless, opt-in DCP diagnostic. See docs/dcp.md for scope and usage.
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use rpe_core::{dcp::CameraProfile, decode, geometry, raw::dcp_input, CpuRenderer, RenderParams};
use std::{env, error::Error, fs::File, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if !(3..=4).contains(&args.len()) {
        return Err("usage: dcp_preview RAW PROFILE.dcp OUTPUT.png [max_edge]".into());
    }
    let max_edge: usize = args
        .get(3)
        .map(|arg| arg.to_string_lossy().parse())
        .transpose()?
        .unwrap_or(960);
    if max_edge == 0 {
        return Err("expected positive max_edge".into());
    }
    let source = Path::new(&args[0]);
    let profile = CameraProfile::read(Path::new(&args[1]))?;
    let raw = decode(source)?;
    if !raw.metadata.is_renderable() {
        return Err("expected RGB mosaic".into());
    }
    let input = dcp_input(source, &raw.metadata)?;
    let transform = profile.transform(&input)?;
    let head = CpuRenderer::default()
        .working_image(&raw, &RenderParams::for_max_dim(&raw, max_edge), None)
        .ok_or("preview failed")?;
    let mut pixels = Vec::with_capacity(head.width * head.height * 4);
    for &camera in head.camera_rgb() {
        let rgb = transform.render_srgb(camera);
        pixels.extend(rgb.map(|v| (255. * v).round() as u8));
        pixels.push(255);
    }
    let (pixels, w, h) =
        geometry::apply_orientation(&pixels, head.width, head.height, raw.metadata.orientation);
    let output = File::create_new(&args[2])?;
    PngEncoder::new(output).write_image(
        &pixels,
        w.try_into()?,
        h.try_into()?,
        ExtendedColorType::Rgba8,
    )?;
    println!(
        "{} / {} | {w}×{h} | {:.0} K | forward={} | RAW EV={:?} profile EV={:?} | tone={}",
        input.unique_camera_model,
        profile.name,
        transform.temperature,
        transform.prepared.forward_matrix.is_some(),
        input.baseline_exposure,
        profile.baseline_exposure_offset,
        profile.tone_curve.is_some()
    );
    Ok(())
}
