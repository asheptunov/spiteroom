use super::*;
use crate::develop_preview::{
    denoise_tests::{caches, request},
    tests::headless,
};
use rpe_core::Renderer;
use std::time::Duration;

fn edit(exposure: f32) -> DevelopSettings {
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.exposure = exposure;
    settings
}

fn fit(downsample: usize, dragging: bool) -> PreviewOptions<'static> {
    PreviewOptions {
        downsample: Some(downsample),
        dragging,
        ..Default::default()
    }
}

/// A preview that is showing a finished photo at `downsample`.
fn showing(downsample: usize) -> (LivePreview, Receiver<Request>, Sender<Response>) {
    let (mut preview, requests, deliver) = headless();
    let ctx = Context::default();
    preview.update(
        &ctx,
        1,
        1,
        Path::new("a"),
        &edit(0.),
        fit(downsample, false),
    );
    let req = requests.try_recv().unwrap();
    let img = RenderedImage {
        width: 1,
        height: 1,
        rgba: vec![0, 0, 0, 255],
    };
    let hist = img.histogram(HISTOGRAM_BINS);
    let photo = (img, hist, downsample, None, None);
    deliver
        .send(Response {
            generation: req.generation,
            short_white: None,
            result: Ok(native::Frame::Whole(photo, (10, 10))),
            render_ms: 1.,
            finished: true,
            denoise: DenoiseStatus::Off,
            status_only: false,
        })
        .unwrap();
    preview.poll(&ctx);
    (preview, requests, deliver)
}

#[test]
fn a_smaller_view_prepares_once_and_keeps_the_photo_on_screen() {
    let (mut preview, requests, _deliver) = showing(2);
    let ctx = Context::default();
    let mut update = |settings: &DevelopSettings, options| {
        preview.update(&ctx, 1, 1, Path::new("a"), settings, options);
        (preview.is_rendering(), preview.shown_generation())
    };
    assert_eq!(update(&edit(0.), fit(3, false)), (false, 1));
    let first = requests.try_recv().unwrap();
    assert_eq!(
        (first.motion, first.downsample),
        (motion::Phase::Prepare, Some(3))
    );
    // Repaints ask for nothing more. Another size replaces the first one.
    assert_eq!(update(&edit(0.), fit(3, false)), (false, 1));
    assert!(requests.try_recv().is_err());
    assert_eq!(update(&edit(0.), fit(4, false)), (false, 1));
    assert!(first.cancel.load(Ordering::Relaxed));
    let second = requests.try_recv().unwrap();
    assert_eq!(second.downsample, Some(4));
    // The slider can go straight to its drag pictures, ahead of preparation.
    assert!(update(&edit(0.1), fit(4, true)).0);
    assert!(second.cancel.load(Ordering::Relaxed));
    assert_eq!(requests.try_recv().unwrap().motion, motion::Phase::Drag);
}

#[test]
fn a_view_that_needs_new_pixels_renders_instead_of_preparing() {
    let (mut preview, requests, _deliver) = showing(4);
    let ctx = Context::default();
    preview.update(&ctx, 1, 1, Path::new("a"), &edit(0.), fit(2, false));
    assert_eq!(requests.try_recv().unwrap().motion, motion::Phase::Still);
}

#[test]
fn preparation_skips_other_photos_and_stops_when_cancelled() {
    let mut cached = caches(3200, true);
    let mut req = request(edit(0.));
    req.downsample = Some(4);
    req.cancel.store(true, Ordering::Relaxed);
    build(&mut cached, &req);
    assert!(cached.heads.is_empty());
    req.cancel.store(false, Ordering::Relaxed);
    req.id = 2;
    build(&mut cached, &req);
    assert!(cached.heads.is_empty());
    req.id = 1;
    build(&mut cached, &req);
    build(&mut cached, &req);
    assert_eq!(cached.heads.len(), 1);
}

#[test]
fn the_first_release_at_a_smaller_size_is_ready_and_exact() {
    let cached = worker::Caches {
        quick_from: Some(0),
        ..caches(3200, true)
    };
    let raw = Arc::clone(&cached.decoded.as_ref().unwrap().2);
    let (tx, requests) = mpsc::sync_channel(REQUEST_DEPTH);
    let (responses, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        worker::worker_loop_cached(requests, responses, Context::default(), cached)
    });
    let send = |motion, exposure, downsample| {
        let mut req = request(edit(exposure));
        req.motion = motion;
        req.downsample = Some(downsample);
        tx.send(req).unwrap();
    };
    let photo = || {
        let response = rx.recv_timeout(Duration::from_secs(60)).unwrap();
        let Ok(native::Frame::Whole((image, _, scale, _, _), _)) = response.result else {
            panic!("expected a whole photo")
        };
        (response.finished, scale, image)
    };
    send(motion::Phase::Still, 0., 2);
    while !photo().0 {}
    send(motion::Phase::Prepare, 0., 5);
    assert!(rx.recv_timeout(Duration::from_secs(2)).is_err());
    send(motion::Phase::Release, 0.5, 5);
    // A missing head would send a rough picture first.
    let (finished, scale, image) = photo();
    assert_eq!((finished, scale), (true, 5));
    let params = RenderParams {
        downsample: 5,
        region: None,
    };
    let expected = CpuRenderer::default()
        .render(&raw, &edit(0.5), &params)
        .unwrap()
        .image;
    assert!(image == expected);
    drop(tx);
    handle.join().unwrap();
}
