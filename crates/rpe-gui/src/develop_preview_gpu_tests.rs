use super::*;
use crate::develop_preview::denoise_tests::{caches, request};
use std::time::Duration;

fn recipe() -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.upgrade_process();
    s.edge_demosaic = false;
    s
}

#[test]
fn only_exposure_can_change_on_the_same_source_and_scale() {
    let raw = caches(1200, true).decoded.unwrap().2;
    let key = Key {
        source: Arc::downgrade(&raw),
        scale: 4,
        recipe: recipe(),
    };
    let mut edit = recipe();
    edit.exposure = 1.25;
    assert!(key.matches(&raw, 4, &edit));
    assert!(!key.matches(&raw, 3, &edit));
    assert!(!key.matches(&caches(1200, true).decoded.unwrap().2, 4, &edit));
    for i in 0..6 {
        let mut other = edit.clone();
        match i {
            0 => other.orientation = Some(Orientation::Rotate90),
            1 => other.sharpen.amount = 0.,
            2 => other.contrast += 20.,
            3 => other.color_nr += 10.,
            4 => other.crop = Some(Default::default()),
            _ => other.luma_nr += 35.,
        }
        assert!(!key.matches(&raw, 4, &other));
    }
}

#[test]
fn overlays_and_display_transforms_require_cpu_rendering() {
    let mut req = request(recipe());
    assert!(eligible(&req));
    req.sharpen_mask = true;
    assert!(!eligible(&req));
    req.sharpen_mask = false;
    req.mask_overlay = Some(0);
    assert!(!eligible(&req));
    req.mask_overlay = None;
    let profile =
        rpe_icc::Profile::from_bytes(&moxcms::ColorProfile::new_srgb().encode().unwrap()).unwrap();
    req.screen =
        Some(rpe_icc::Transform::display(&profile, rpe_icc::Intent::RelativeColorimetric).unwrap());
    assert!(!eligible(&req));
}

#[test]
fn first_comparison_checks_shape_alpha_outliers_and_mean_error() {
    let image = || RenderedImage {
        width: 100,
        height: 1,
        rgba: vec![255; 400],
    };
    let mut changed = image();
    changed.rgba[0] -= 2;
    assert!(agrees(&image(), &changed));
    for channel in [0, 3, 4] {
        let mut other = image();
        other.rgba[0] -= 2;
        other.rgba[channel] -= 2;
        assert!(!agrees(&image(), &other));
    }
    changed.width = 99;
    assert!(!agrees(&image(), &changed));
}

#[test]
fn gpu_failure_falls_back_without_dropping_a_drag_or_its_histogram() {
    let ctx = Context::default();
    graphics::enable_for_test(&ctx);
    assert!(graphics::preview_enabled(&ctx));
    let mut c = caches(1200, true);
    c.gpu.failed(&ctx, "test device failure");
    assert!(!graphics::preview_enabled(&ctx));
    let mut req = request(recipe());
    req.motion = motion::Phase::Drag;
    let cpu = CpuRenderer::default();
    let (image, hist, scale, _, _) = motion::render(&ctx, &cpu, &mut c, &mut req, 2, 3)
        .unwrap()
        .unwrap();
    assert_eq!(hist, image.histogram(HISTOGRAM_BINS));
    assert_eq!(
        image,
        worker::render_pass(&cpu, &mut c, &req, scale)
            .unwrap()
            .unwrap()
            .0
    );
}

/// Optional physical device for the existing real-RAW worker probe. Never
/// open a second device in the desktop app or on ordinary CI.
pub(in crate::develop_preview) struct Probe(Arc<Graphics>);

pub(in crate::develop_preview) fn probe(ctx: &Context) -> Option<Probe> {
    let power_preference = match std::env::var("RPE_PREVIEW_PROBE_GPU").ok()?.as_str() {
        "high" => wgpu::PowerPreference::HighPerformance,
        "low" => wgpu::PowerPreference::LowPower,
        _ => panic!("expected high or low"),
    };
    let mut options = wgpu::InstanceDescriptor::new_without_display_handle();
    if cfg!(windows) {
        options.backends = wgpu::Backends::DX12;
    }
    let adapter = pollster::block_on(wgpu::Instance::new(options).request_adapter(
        &wgpu::RequestAdapterOptions {
            power_preference,
            ..Default::default()
        },
    ))
    .unwrap();
    let info = adapter.get_info();
    assert_ne!(info.device_type, wgpu::DeviceType::Cpu);
    println!("adapter={} backend={:?}", info.name, info.backend);
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    graphics::enable_for_test(ctx);
    install(ctx, device, queue);
    Some(Probe(
        ctx.data(|d| d.get_temp::<Arc<Graphics>>(slot())).unwrap(),
    ))
}

impl Probe {
    pub(in crate::develop_preview) fn wait_for_ready(&self) {
        let start = Instant::now();
        while !self.0.verified.load(Ordering::Acquire) {
            if let Some(Err(error)) = self.0.pipeline.get() {
                panic!("{error}");
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "GPU verification failed"
            );
            thread::sleep(Duration::from_millis(10));
        }
        println!("idle_to_verified_ms={}", start.elapsed().as_millis());
    }

    pub(in crate::develop_preview) fn check_draws(&self) {
        let draws = self.0.draws.load(Ordering::Relaxed);
        assert!(draws > 0, "no GPU drag was completed");
        println!("gpu_draws={draws}");
    }
}

#[test]
fn warming_never_blocks_the_first_drag_and_a_comparison_never_warms() {
    let ctx = Context::default();
    graphics::enable_for_test(&ctx);
    let (device, queue) = wgpu::Device::noop(&Default::default());
    install(&ctx, device, queue);
    let mut c = caches(1200, true);
    let mut req = request(recipe());
    c.gpu.comparison = true;
    c.gpu.schedule(3);
    c.gpu.idle(&ctx, &req, &c.decoded);
    assert!(c.gpu.building.is_none());
    c.gpu.comparison = false;
    let (tx, rx) = mpsc::channel();
    c.gpu.building = Some(thread::spawn(move || {
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        Ok(None)
    }));
    req.motion = motion::Phase::Drag;
    let raw = &c.decoded.as_ref().unwrap().2;
    assert!(c.gpu.drag(&ctx, &req, raw, 4).is_none());
    tx.send(()).unwrap();
    assert!(c
        .gpu
        .building
        .take()
        .unwrap()
        .join()
        .unwrap()
        .unwrap()
        .is_none());
    req.motion = motion::Phase::Release;
    c.gpu.failed(&ctx, "failed setup");
    c.gpu.idle(&ctx, &req, &c.decoded);
    assert_eq!(c.gpu.pending, Some(3));
    graphics::enable_for_test(&ctx);
    c.gpu.idle(&ctx, &req, &c.decoded);
    assert!(c.gpu.building.is_some());
    req.cancel.store(true, Ordering::Relaxed);
    let _ = c.gpu.building.take().unwrap().join().unwrap();
}
