//! Headless comparison for a resident Camera preview while Exposure moves.
//! cargo run --profile ci-release -p rpe-gui --example exposure_gpu -- samples/DSC00121.ARW 480 high
//! The last two arguments select the proxy cap (up to 1600) and adapter
//! preference (low/high). Windows uses Direct3D 12 like the desktop app.
//! RGB errors use 8-bit codes. Pass "off" as a fourth argument for zero Amount.
//! No UI, monitor conversion, histogram or export runs.

use eframe::wgpu::{self, PowerPreference};
use rpe_core::{
    render::exposure_preview::ExposurePreview, CpuRenderer, DevelopSettings, RenderParams,
};
use rpe_gui::preview_compute::{Pipeline, Sweep};
use std::{path::PathBuf, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn open(power_preference: wgpu::PowerPreference) -> Result<(wgpu::Device, wgpu::Queue)> {
    let mut options = wgpu::InstanceDescriptor::new_without_display_handle();
    if cfg!(windows) {
        options.backends = wgpu::Backends::DX12;
    }
    let instance = wgpu::Instance::new(options);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference,
        ..Default::default()
    }))?;
    let info = adapter.get_info();
    println!(
        "adapter={} backend={:?} type={:?}",
        info.name, info.backend, info.device_type
    );
    if matches!(info.device_type, wgpu::DeviceType::Cpu) {
        return Err("A software adapter cannot measure hardware acceleration".into());
    }
    let required_features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
    Ok(pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            required_features,
            ..Default::default()
        },
    ))?)
}

#[derive(Default)]
struct ErrorStats {
    total: u64,
    count: u64,
    max: u8,
    above_one: u64,
}

impl ErrorStats {
    fn add(&mut self, a: &[u8], b: &[u8]) {
        assert_eq!(a.len(), b.len());
        for (left, right) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
            assert_eq!(left[3], right[3]);
            for k in 0..3 {
                let error = left[k].abs_diff(right[k]);
                self.total += u64::from(error);
                self.max = self.max.max(error);
                self.above_one += u64::from(error > 1);
                self.count += 1;
            }
        }
    }

    fn report(&self, label: &str) {
        println!(
            "{label} mean_abs={:.5} max={} above_one_pct={:.5}",
            self.total as f64 / self.count as f64,
            self.max,
            100. * self.above_one as f64 / self.count as f64
        );
    }
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}
fn report(label: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let n = times.len();
    println!(
        "{label} n={n} median_ms={:.3} p95_ms={:.3}",
        times[n / 2],
        times[(95 * n).div_ceil(100) - 1]
    );
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let raw_path = PathBuf::from(args.next().ok_or("Expected a RAW path")?);
    let cap = args
        .next()
        .unwrap_or_else(|| "480".into())
        .to_string_lossy()
        .parse::<usize>()?;
    if !(1..=1600).contains(&cap) {
        return Err("Expected a cap from 1 through 1600".into());
    }
    let power = match args.next().unwrap_or_else(|| "high".into()).to_str() {
        Some("high") => PowerPreference::HighPerformance,
        Some("low") => PowerPreference::LowPower,
        _ => return Err("Expected high or low".into()),
    };
    let raw = rpe_core::decode(&raw_path)?;
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.edge_demosaic = false;
    match args.next().as_deref().and_then(|v| v.to_str()) {
        None | Some("on") => (),
        Some("off") => edit.sharpen.amount = 0.,
        _ => return Err("Expected on or off".into()),
    }
    println!("sharpen_amount={}", edit.sharpen.amount);
    let params = RenderParams::for_max_dim(&raw, cap);
    let cpu = CpuRenderer::default();
    let start = Instant::now();
    let head = cpu
        .working_image_for_settings(&raw, &params, &edit, None)
        .ok_or("Cannot reconstruct proxy")?;
    println!(
        "size={}x{} head_ms={:.3}",
        head.width,
        head.height,
        ms(start)
    );
    let start = Instant::now();
    let data = ExposurePreview::prepare(&cpu, &head, &raw, &edit, None)
        .ok_or("Unsupported exposure preview")?;
    println!(
        "prepare_ms={:.3} input_bytes={}",
        ms(start),
        data.source.len() + data.look.len()
    );
    let start = Instant::now();
    let (device, queue) = open(power)?;
    let stage = Pipeline::new(&device)?;
    println!("device_and_pipeline_ms={:.3}", ms(start));
    let start = Instant::now();
    let mut sweep = Sweep::new(&device, &queue, &stage, &data)?;
    let exposure = data.into_gain();
    sweep.render(&device, &queue, &stage, exposure.gain(&raw, 0.))?;
    println!("upload_and_first_readback_ms={:.3}", ms(start));
    let mut reference = ErrorStats::default();
    let (mut gpu, mut compute, mut matching) = (vec![], vec![], vec![]);
    // Prewarm the CPU once too. Measure a sequence of equally spaced edits.
    cpu.render_working(&head, &raw, &edit, None)
        .ok_or("CPU warmup failed")?;
    for i in -10..=10 {
        edit.exposure = i as f32 * 0.2;
        let start = Instant::now();
        let (mut actual, elapsed) =
            sweep.render(&device, &queue, &stage, exposure.gain(&raw, edit.exposure))?;
        let orientation = raw.metadata.orientation;
        if orientation != rpe_core::metadata::Orientation::Normal {
            actual = rpe_core::geometry::apply_orientation(
                &actual,
                head.width,
                head.height,
                orientation,
            )
            .0;
        }
        gpu.push(ms(start));
        compute.extend(elapsed);
        let start = Instant::now();
        let expected = cpu
            .render_working(&head, &raw, &edit, None)
            .ok_or("CPU render failed")?;
        matching.push(ms(start));
        reference.add(&actual, &expected.rgba);
    }
    if !compute.is_empty() {
        report("gpu_kernel", compute)
    }
    report("gpu_with_readback", gpu);
    report("cpu", matching);
    reference.report("error_vs_cpu");
    if reference.max > 2 || reference.total as f64 / reference.count as f64 > 0.01 {
        return Err("Unexpected exposure color difference".into());
    }
    Ok(())
}
