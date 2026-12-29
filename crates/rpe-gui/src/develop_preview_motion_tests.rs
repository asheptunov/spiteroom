use super::*;
use crate::develop_preview::{
    denoise_tests::{caches, request},
    tests::headless,
};

fn edit(exposure: f32) -> DevelopSettings {
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.exposure = exposure;
    settings
}

fn fit(dragging: bool) -> PreviewOptions<'static> {
    PreviewOptions {
        downsample: Some(4),
        dragging,
        ..Default::default()
    }
}

fn picture(req: &Request) -> Response {
    let img = RenderedImage {
        width: 1,
        height: 1,
        rgba: vec![0, 0, 0, 255],
    };
    let hist = img.histogram(HISTOGRAM_BINS);
    Response {
        generation: req.generation,
        short_white: None,
        result: Ok(native::Frame::Whole((img, hist, 10, None, None), (10, 10))),
        render_ms: 1.,
        finished: true,
        denoise: DenoiseStatus::Off,
        status_only: false,
    }
}

#[test]
fn a_busy_slider_finishes_one_picture_then_picks_up_the_latest_value() {
    let (mut preview, requests, deliver) = headless();
    let ctx = Context::default();
    let update = |p: &mut LivePreview, exposure, dragging| {
        p.update(&ctx, 1, 1, Path::new("a"), &edit(exposure), fit(dragging));
    };
    update(&mut preview, 0., false);
    let original = requests.try_recv().unwrap();
    update(&mut preview, 0.1, true);
    let first = requests.try_recv().unwrap();
    assert!(original.cancel.load(Ordering::Relaxed));
    assert_eq!(first.motion, Phase::Drag);
    for i in 2..30 {
        update(&mut preview, i as f32 * 0.1, true);
    }
    assert!(requests.try_recv().is_err());
    assert!(!first.cancel.load(Ordering::Relaxed));
    deliver.send(picture(&first)).unwrap();
    update(&mut preview, 3., true);
    assert_eq!(preview.shown_generation(), 1);
    let next = requests.try_recv().unwrap();
    assert_eq!(next.settings.exposure, 3.);
    assert_eq!(next.motion, Phase::Drag);
    deliver.send(picture(&next)).unwrap();
    update(&mut preview, 3., true);
    assert!(!preview.is_rendering());
    assert_eq!(preview.shown_generation(), 2);
    update(&mut preview, 3., false);
    let released = requests.try_recv().unwrap();
    assert_eq!(released.motion, Phase::Release);
    assert_eq!(released.settings, next.settings);
    assert!(preview.is_rendering());
    assert_eq!(released.reuse_base, None);
}

#[test]
fn interrupted_drags_cannot_deliver_a_late_proxy() {
    let ctx = Context::default();
    for change in 0..13 {
        let (mut preview, requests, deliver) = headless();
        let (mut id, mut version, mut path) = (1, 1, Path::new("a"));
        preview.update(&ctx, id, version, path, &edit(0.), fit(false));
        let _ = requests.try_recv().unwrap();
        preview.update(&ctx, id, version, path, &edit(0.1), fit(true));
        let first = requests.try_recv().unwrap();
        assert_eq!(first.motion, Phase::Drag);
        deliver.send(picture(&first)).unwrap();
        let mut options = fit(true);
        let mut settings = edit(0.2);
        match change {
            0 => id += 1,
            1 => version += 1,
            2 => path = Path::new("b"),
            3 => options.frame += 1,
            4 => options.catalog = Some(Path::new("other.rpedb")),
            5 => options.mask_overlay = Some(0),
            6 => options.sharpen_mask = true,
            7 => options.downsample = Some(2),
            8 => settings.orientation = Some(rpe_core::Orientation::Rotate90),
            9 => settings.crop = Some(rpe_core::Crop::default()),
            10 => rpe_core::develop::set_ai_denoise(&mut settings, true),
            11 => settings = DevelopSettings::default(),
            _ => options.dragging = false,
        }
        preview.update(&ctx, id, version, path, &settings, options);
        let replacement = requests.try_recv().unwrap();
        assert_ne!(replacement.motion, Phase::Drag);
        assert!(first.cancel.load(Ordering::Relaxed));
        preview.poll(&ctx);
        assert_eq!(preview.shown_generation(), 0, "change {change}");
    }
}

#[test]
fn the_small_proxy_reuses_its_slot_and_keeps_exact_fit_ready_for_release() {
    let cpu = CpuRenderer::default();
    let mut c = caches(3200, true);
    let mut req = request(edit(0.));
    req.downsample = Some(2);
    for ds in [2, 4] {
        render_pass(&cpu, &mut c, &req, ds).unwrap().unwrap();
    }
    let exact = c.heads[0].2.camera_rgb().as_ptr();
    let mut previous = None;
    for ev in [0.1, 0.2] {
        let mut moving = req.clone();
        moving.settings.exposure = ev;
        moving.motion = Phase::Drag;
        let (image, _, scale, _, _) = render(&Context::default(), &cpu, &mut c, &mut moving, 2, 4)
            .unwrap()
            .unwrap();
        assert!(image.width <= DRAG_MAX_DIM && scale > 4);
        assert_eq!(c.heads.len(), 2);
        assert_eq!(c.heads[0].2.camera_rgb().as_ptr(), exact);
        let address = c.heads[1].2.camera_rgb().as_ptr();
        if let Some(saved) = previous.replace(address) {
            assert_eq!(address, saved);
        }
    }
    req.motion = Phase::Release;
    assert!(quick::stages(&c, &req, 4, 2, false).is_empty());
    assert!(!quick::stages(&c, &req, 4, 1, true).is_empty());
    c.heads.clear();
    assert!(!quick::stages(&c, &req, 4, 2, false).is_empty());
}

#[test]
fn both_editors_request_motion_on_the_rail_and_refine_on_release() {
    use crate::a11y_harness::{drag_named_slider, launch_at, open_adjust, UIS};
    for gallery in UIS {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.dng");
        std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
        let (mut app, _) = crate::smoke_helpers::app_with_asset_path(&path);
        app.session.enter_module(rpe_catalog::Module::Develop);
        app.develop.working_mut().upgrade_process();
        let (preview, requests, _deliver) = headless();
        *app.preview_state.preview_mut() = preview;
        let mut h = launch_at(app, gallery, 0.016);
        open_adjust(&mut h, gallery);
        drag_named_slider(&mut h, "Exposure");
        let sent = requests.try_iter().collect::<Vec<_>>();
        assert!(sent.iter().any(|r| r.motion == Phase::Drag));
        let released = sent.last().unwrap();
        assert_eq!(released.motion, Phase::Release);
        assert_eq!(&released.settings, h.state().develop.working());
    }
}
