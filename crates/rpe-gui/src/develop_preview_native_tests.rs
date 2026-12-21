use super::*;
use crate::develop_preview::{
    denoise_tests::{caches, request},
    tests::headless,
};
use egui::vec2;
use std::time::Duration;

#[test]
fn worker_pan_reuses_base_and_full_frame_fallback_is_unchanged() {
    let mut req = request(DevelopSettings::default());
    req.settings.upgrade_process();
    req.settings.edge_demosaic = true;
    req.settings.luma_nr = 35.;
    req.settings.color_nr = 50.;
    req.window = Some((320, 0, 256, 32));
    let cached = caches(1603, true);
    let raw = &cached.decoded.as_ref().unwrap().2;
    let (_, params) = target(&req, raw, 1, 3).unwrap();
    assert!(params.region.unwrap().2 < raw.width);
    let renderer = CpuRenderer::default();
    let head = renderer
        .working_image_for_settings(raw, &RenderParams::full(), &req.settings, None)
        .unwrap();
    let whole = renderer
        .render_working(&head, raw, &req.settings, None)
        .unwrap();
    let reduced = RenderParams::for_max_dim(raw, PROXY_MAX_DIM);
    let background = renderer
        .working_image_for_settings(raw, &reduced, &req.settings, None)
        .unwrap();
    let expected = renderer
        .render_working(&background, raw, &req.settings, None)
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let (results, responses) = mpsc::channel();
    let handle =
        thread::spawn(move || worker::worker_loop_cached(rx, results, Context::default(), cached));
    let receive = || responses.recv_timeout(Duration::from_secs(15)).unwrap();
    tx.send(req.clone()).unwrap();
    let proxy = receive();
    assert!(!proxy.finished);
    let Frame::Whole((image, hist, _, _, _), (1603, 32)) = proxy.result.unwrap() else {
        panic!("missing whole preview")
    };
    assert_eq!(image, expected);
    assert_eq!(hist, expected.histogram(HISTOGRAM_BINS));
    for x in [320, 800] {
        let patch = receive();
        assert!(patch.finished);
        assert_eq!(patch.generation, req.generation);
        let Frame::Patch(image, window, None) = patch.result.unwrap() else {
            panic!("expected a patch")
        };
        assert_eq!(window, (x, 0, 256, 32));
        for y in 0..32 {
            let i = 4 * (y * whole.width + x);
            assert_eq!(image.rgba[y * 1024..][..1024], whole.rgba[i..][..1024]);
        }
        req.generation += 1;
        req.reuse_base = Some(proxy.generation);
        req.window = Some((800, 0, 256, 32));
        if x == 800 {
            req.sharpen_mask = true;
        }
        tx.send(req.clone()).unwrap();
    }
    assert!(
        !receive().finished,
        "sharpen mask cannot use the photo proxy"
    );
    let (img, _, ds, _, _) = receive().result.unwrap().whole();
    assert_eq!((img.width, img.height, ds), (1603, 32, 1));
    drop(tx);
    handle.join().unwrap();
}

fn deliver(tx: &Sender<Response>, generation: u64, frame: Frame, finished: bool) {
    tx.send(Response {
        generation,
        result: Ok(frame),
        render_ms: 1.,
        finished,
        denoise: DenoiseStatus::Off,
        status_only: false,
    })
    .unwrap();
}
fn solid(width: usize, height: usize, n: u8) -> RenderedImage {
    RenderedImage {
        width,
        height,
        rgba: [n, n, n, 255].repeat(width * height),
    }
}

#[test]
fn zoom_during_a_fit_edit_cancels_the_coarse_pass_despite_an_older_fine_texture() {
    let (mut preview, rx, tx) = headless();
    let ctx = Context::default();
    let path = Path::new("synthetic.raw");
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    let view = |ds| PreviewOptions {
        downsample: Some(ds),
        ..Default::default()
    };
    let whole = |ds, value| {
        let image = solid(640 / ds, 320 / ds, value);
        let hist = image.histogram(HISTOGRAM_BINS);
        Frame::Whole((image, hist, ds, None, None), (640, 320))
    };

    preview.update(&ctx, 1, 1, path, &settings, view(2));
    let initial = rx.try_recv().unwrap();
    deliver(&tx, initial.generation, whole(2, 10), true);
    settings.set_slider("color_nr", 63.);
    preview.update(&ctx, 1, 1, path, &settings, view(5));
    let fit = rx.try_recv().unwrap();
    assert_eq!(preview.shown_downsample, Some(2));

    // Return to 50% before either the Fit proxy or its final image arrives.
    preview.update(&ctx, 1, 1, path, &settings, view(2));
    assert!(fit.cancel.load(Ordering::Relaxed));
    let zoom = rx.try_recv().unwrap();
    assert_eq!(zoom.downsample, Some(2));
    assert_eq!(zoom.settings, settings);
    deliver(&tx, fit.generation, whole(5, 20), true);
    // Repaints and a brief zoom out can keep this pending finer request.
    for ds in [2, 2, 5, 2] {
        preview.update(&ctx, 1, 1, path, &settings, view(ds));
    }
    assert!(preview.is_rendering());
    assert!(!zoom.cancel.load(Ordering::Relaxed));
    assert_eq!(preview.rgba_for(1, 1, path).unwrap().2[0], 10);
    assert!(rx.try_recv().is_err());
    deliver(&tx, zoom.generation, whole(2, 30), true);
    preview.update(&ctx, 1, 1, path, &settings, view(5));
    assert!(!preview.is_rendering());
    assert_eq!(preview.rgba_for(1, 1, path).unwrap().2[0], 30);
    assert!(rx.try_recv().is_err(), "settled finer image covers Fit");
}

#[test]
fn both_shells_draw_native_pixels_with_a_stable_base_and_no_history_changes() {
    for gallery in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.dng");
        std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
        let (mut app, id) = crate::smoke_helpers::app_with_asset_path(&path);
        let version = app.develop.working_version.unwrap();
        let (preview, rx, tx) = headless();
        *app.preview_state.preview_mut() = preview;
        let mut h = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut crate::RpeApp| {
                app.photo_surface(ui, &ui.ctx().clone(), id, gallery);
            },
            app,
        );
        h.set_size(vec2(800., 600.));
        h.step();
        let first = rx.try_iter().last().unwrap();
        let image = solid(800, 600, 20);
        let hist = image.histogram(HISTOGRAM_BINS);
        let full = vec2(6399., 4798.);
        deliver(
            &tx,
            first.generation,
            Frame::Whole((image, hist.clone(), 8, None, None), (6399, 4798)),
            true,
        );
        h.step();
        h.state_mut().preview_state.zoom_mut().toggle(None);
        h.step();
        let req = rx.try_iter().last().unwrap();
        let window = req.window.expect("zoom into a subregion");
        assert_eq!(req.reuse_base, Some(first.generation));
        let patch = || Frame::Patch(solid(window.2, window.3, 150), window, None);
        deliver(&tx, req.generation, patch(), true);
        h.step();
        let app = h.state();
        let preview = app.preview_state.preview();
        let tile = preview.native.patch.as_ref().unwrap();
        assert!(h
            .output()
            .shapes
            .iter()
            .any(|s| s.shape.texture_id() == tile.texture.id()));
        assert_eq!(preview.histogram(id, version, &path), Some(&hist));
        assert_eq!(preview.full_size_for(id, version, &path), Some(full));
        assert_eq!(preview.rgba_for(id, version, &path).unwrap().2[0], 20);
        if gallery {
            let photo = crate::ui_preview::photo_rect(&h.ctx).unwrap();
            let (w, h, buf, x, y) =
                crate::v2_develop::picker::patch(app, &h.ctx, id, photo.center()).unwrap();
            assert_eq!((w, h, buf[0]), (window.2, window.3, 150));
            assert_eq!((x, y), (3199 - window.0, 2399 - window.1));
        }
        h.state_mut().preview_state.zoom_mut().pan(vec2(20., 0.));
        h.step();
        assert!(rx.try_recv().is_err(), "tiny pan within overscan");
        h.state_mut().preview_state.zoom_mut().pan(vec2(400., 0.));
        h.step();
        let pan = rx.try_recv().unwrap();
        assert_ne!(pan.window, req.window);
        assert_eq!(pan.reuse_base, Some(first.generation));
        assert!(h.state().develop.history.undo.is_empty());

        h.state_mut().develop.working_mut().color_nr += 1.;
        h.step();
        let edit = rx.try_recv().unwrap();
        assert_eq!(edit.reuse_base, None);
        assert!(pan.cancel.load(Ordering::Relaxed));
        assert!(h.state().preview_state.preview().native.patch.is_none());
        deliver(&tx, req.generation, patch(), true);
        h.step();
        assert!(h.state().preview_state.preview().native.patch.is_none());
        h.state_mut().preview_state.clip_mut().resolve(true);
        h.step();
        let clip = rx.try_recv().unwrap();
        assert_eq!(clip.window, None);
        assert!(edit.cancel.load(Ordering::Relaxed));
    }
}

#[test]
fn proxy_generation_is_not_carried_through_unfinished_edits() {
    let (mut preview, rx, tx) = headless();
    let ctx = Context::default();
    let path = Path::new("synthetic.raw");
    let options = |x| PreviewOptions {
        visible: Some(((x, 250, 100, 70), vec2(4000., 3200.))),
        downsample: Some(1),
        ..Default::default()
    };
    let mut settings = DevelopSettings::default();
    preview.update(&ctx, 1, 1, path, &settings, PreviewOptions::default());
    let first = rx.try_recv().unwrap();
    let image = solid(10, 8, 100);
    let hist = image.histogram(HISTOGRAM_BINS);
    deliver(
        &tx,
        first.generation,
        Frame::Whole((image, hist, 400, None, None), (4000, 3200)),
        true,
    );
    settings.luma_nr = 60.;
    for x in [500, 1100] {
        preview.update(&ctx, 1, 1, path, &settings, options(x));
        let req = rx.try_recv().unwrap();
        assert!(req.window.is_some());
        assert_eq!(req.reuse_base, None);
    }
    let mut mask = options(1100);
    mask.mask_overlay = Some(0);
    preview.update(&ctx, 1, 1, path, &settings, mask);
    assert_eq!(rx.try_recv().unwrap().window, None);
    settings.ai_denoise.enabled = true;
    preview.update(&ctx, 1, 1, path, &settings, options(1100));
    assert_eq!(rx.try_recv().unwrap().window, None);
    settings.ai_denoise.enabled = false;
    preview.update(&ctx, 1, 2, path, &settings, options(1100));
    assert_eq!(rx.try_recv().unwrap().window, None);
}

#[test]
fn screen_and_proof_windows_match_whole_texture_and_keep_picker_srgb() {
    use rpe_icc::{Intent, Profile, Transform};
    let mut req = request(DevelopSettings::default());
    let window = (333, 4, 160, 16);
    req.window = Some(window);
    let mut cached = caches(905, true);
    let renderer = CpuRenderer::default();
    let display =
        Profile::from_bytes(&moxcms::ColorProfile::new_display_p3().encode().unwrap()).unwrap();
    let proof = Profile::from_bytes(&moxcms::ColorProfile::new_srgb().encode().unwrap()).unwrap();
    let intent = Intent::RelativeColorimetric;
    let mut native = Cache::default();
    for transform in [
        Transform::display(&display, intent).unwrap(),
        Transform::proof(&proof, Some(&display), intent).unwrap(),
    ] {
        req.screen = Some(transform);
        let (srgb, _, _, _, screen) = render_pass(&renderer, &mut cached, &req, 1)
            .unwrap()
            .unwrap();
        let raw = &cached.decoded.as_ref().unwrap().2;
        let target = target(&req, raw, 1, 2).unwrap();
        let Frame::Patch(patch, _, Some(converted)) = native
            .render(&renderer, raw, &req, target)
            .unwrap()
            .unwrap()
        else {
            panic!("missing screen transform")
        };
        assert_ne!(patch.rgba, converted);
        let screen = screen.unwrap();
        let (x, y, w, h) = window;
        for row in 0..h {
            let pos = 4 * ((y + row) * srgb.width + x);
            let i = 4 * w * row;
            assert_eq!(patch.rgba[i..][..4 * w], srgb.rgba[pos..][..4 * w]);
            assert_eq!(converted[i..][..4 * w], screen[pos..][..4 * w]);
        }
    }
}

#[test]
fn transient_fit_proxy_cannot_authorize_reuse_and_native_head_tracks_reconstruction() {
    let ctx = Context::default();
    let (mut preview, rx, tx) = headless();
    let mut req = request(DevelopSettings::default());
    req.settings.upgrade_process();
    req.settings.edge_demosaic = true;
    preview.update(
        &ctx,
        req.id,
        1,
        &req.path,
        &req.settings,
        PreviewOptions::default(),
    );
    let first = rx.try_recv().unwrap();
    let image = solid(320, 8, 20);
    let hist = image.histogram(HISTOGRAM_BINS);
    deliver(
        &tx,
        first.generation,
        Frame::Whole((image, hist, 4, None, None), (1280, 32)),
        false,
    );
    let options = PreviewOptions {
        downsample: Some(1),
        visible: Some(((320, 0, 128, 32), vec2(1280., 32.))),
        ..Default::default()
    };
    preview.update(&ctx, req.id, 1, &req.path, &req.settings, options);
    let mut zoom = rx.try_recv().unwrap();
    assert!(zoom.window.is_some());
    assert_eq!(zoom.reuse_base, None);
    let cached = caches(1280, true);
    let raw = &cached.decoded.as_ref().unwrap().2;
    let mut native = Cache::default();
    let cpu = CpuRenderer::default();
    for enabled in [true, false, true] {
        zoom.settings.edge_demosaic = enabled;
        let target = target(&zoom, raw, 1, 2).unwrap();
        let result = native.render(&cpu, raw, &zoom, target).unwrap().unwrap();
        assert!(matches!(result, Frame::Patch(..)));
        assert!(native
            .head
            .as_ref()
            .unwrap()
            .1
            .matches_demosaic(raw, &zoom.settings));
    }
}
