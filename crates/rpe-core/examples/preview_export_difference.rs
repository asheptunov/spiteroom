//! Compare early-reduced fit with full-resolution export resampled to its
//! dimensions. Run with `cargo run --release -p rpe-core --example preview_export_difference`.
use rpe_core::{
    render::bounded_preview::BoundedPreview, test_support::fixtures_or_skip, CpuRenderer,
    DevelopSettings, RenderParams, Renderer,
};

fn main() {
    let Some(paths) = fixtures_or_skip(&["canon.CR2", "fuji_xt1.RAF"]) else {
        return;
    };
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.exposure = 0.5;
    settings.highlights = -45.;
    let renderer = CpuRenderer::default();
    let mut preview = BoundedPreview::new(1080, 1080 * 720).unwrap();
    for path in paths {
        let raw = rpe_core::decode(&path).unwrap();
        let head = preview.prepare(&renderer, &raw, &settings, None).unwrap();
        let fit = preview
            .render(&renderer, &head, &raw, &settings, None)
            .unwrap()
            .unwrap();
        let full = renderer
            .render(&raw, &settings, &RenderParams::full())
            .unwrap()
            .image;
        let image =
            image::RgbaImage::from_raw(full.width as u32, full.height as u32, full.rgba).unwrap();
        let down = image::imageops::resize(
            &image,
            fit.width as u32,
            fit.height as u32,
            image::imageops::FilterType::Triangle,
        );
        let mut sum = 0u64;
        let mut max = 0;
        let mut count = 0u64;
        for (a, b) in fit.rgba.chunks_exact(4).zip(down.as_raw().chunks_exact(4)) {
            for (&x, &y) in a[..3].iter().zip(&b[..3]) {
                let delta = x.abs_diff(y);
                sum += u64::from(delta);
                max = max.max(delta);
                count += 1;
            }
        }
        eprintln!(
            "{}: RGB MAE {:.3} / 255, max {max}",
            path.file_name().unwrap().to_string_lossy(),
            sum as f64 / count as f64
        );
    }
}
