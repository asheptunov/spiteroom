//! Compare V2 exposure edits on a cached Fit head, larger preview or native window.
//! cargo run --profile ci-release -p rpe-core --example preview_exposure -- RAW fit large native
//! Run one view per process to compare peak memory. Compare digests on the same target.
use rpe_core::{render::viewport, CpuRenderer, DevelopSettings, RenderParams};
use std::{
    env,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    time::Instant,
};

fn main() {
    let mut args = env::args_os().skip(1);
    let file = args
        .next()
        .expect("expected a RAW file and one or more views");
    let raw = rpe_core::decode(Path::new(&file)).expect("decode");
    let cpu = CpuRenderer::default();
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    let (w, h) = viewport::full_size(&raw, &edit);
    println!("view,width,height,head_ms,initial_ms,exposure_ms,histogram_ms,digest");
    for view in args {
        edit.exposure = 0.;
        let view = view.to_str().expect("expected a view name");
        let mut window = None;
        let params = match view {
            "fit" => RenderParams::for_max_dim(&raw, 1600),
            "large" => RenderParams {
                downsample: 4,
                region: None,
            },
            "full" => RenderParams::full(),
            "native" => {
                // Include the worker's overscan for a Full HD viewport.
                let (width, height) = (2176.min(w), 1336.min(h));
                let rect = ((w - width) / 2, (h - height) / 2, width, height);
                window = Some(rect);
                viewport::params(&raw, &edit, rect).expect("unsupported window")
            }
            _ => panic!("expected fit, large, native or full"),
        };
        let start = Instant::now();
        let head = cpu
            .working_image_for_settings(&raw, &params, &edit, None)
            .unwrap();
        let head_ms = start.elapsed().as_secs_f64() * 1000.;
        let mut digest = DefaultHasher::new();
        let mut times = Vec::new();
        let mut hist = Vec::new();
        for i in 0..=if view == "full" { 0 } else { 7 } {
            edit.exposure = i as f32 * 0.08;
            let start = Instant::now();
            let image = if let Some(rect) = window {
                viewport::render_checked(&cpu, &head, &raw, &edit, rect, None)
                    .unwrap()
                    .unwrap()
            } else {
                cpu.render_working(&head, &raw, &edit, None).unwrap()
            };
            times.push(start.elapsed().as_secs_f64() * 1000.);
            if window.is_none() && view != "full" {
                let start = Instant::now();
                std::hint::black_box(image.histogram(256));
                hist.push(start.elapsed().as_secs_f64() * 1000.);
            }
            image.rgba.hash(&mut digest);
        }
        let first = times.remove(0);
        println!(
            "{view},{},{},{head_ms:.2},{first:.2},{},{},{:016x}",
            head.width,
            head.height,
            median(times),
            median(hist),
            digest.finish()
        );
    }
}

fn median(mut values: Vec<f64>) -> String {
    if values.is_empty() {
        return String::new();
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    format!("{:.2}", (values[n / 2] + values[(n - 1) / 2]) * 0.5)
}
