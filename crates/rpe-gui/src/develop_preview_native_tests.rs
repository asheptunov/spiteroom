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
        let Frame::Patch(image, window, None, None) = patch.result.unwrap() else {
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
        short_white: None,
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
fn short_neutral_tracks_the_accepted_source_through_proxy_pan_and_errors() {
    use rpe_core::{dcp::ProfileId, Profile};
    let (mut preview, rx, tx) = headless();
    let ctx = Context::default();
    let path = Path::new("synthetic.dng");
    let profile = ProfileId::from_sha256([7; 32]);
    let selected = Profile::Dcp(profile);
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.set_profile(selected);
    let read = |p: &LivePreview| short_gains_for(p, 1, 2, path, selected);
    let request = |p: &mut LivePreview, s: &DevelopSettings| {
        p.update(&ctx, 1, 2, path, s, PreviewOptions::default());
        rx.try_recv().unwrap().generation
    };
    let send = |generation, result, gains, finished| {
        tx.send(Response {
            generation,
            result,
            finished,
            short_white: Some((selected, gains)),
            render_ms: 0.,
            denoise: DenoiseStatus::Off,
            status_only: false,
        })
        .unwrap()
    };
    let frame = || {
        let image = solid(4, 3, 50);
        let hist = image.histogram(HISTOGRAM_BINS);
        Ok(Frame::Whole((image, hist, 2, None, None), (8, 6)))
    };
    let initial = request(&mut preview, &settings);
    let gains = [1.4, 1., 1.25];
    send(initial, frame(), gains, false);
    preview.poll(&ctx);
    assert_eq!(read(&preview), Some(gains));
    for (id, version, source, p) in [
        (2, 2, path, selected),
        (1, 1, path, selected),
        (1, 2, Path::new("other.dng"), selected),
        (1, 2, path, Profile::Camera),
        (1, 2, path, Profile::Dcp(ProfileId::from_sha256([8; 32]))),
    ] {
        assert!(short_gains_for(&preview, id, version, source, p).is_none());
    }
    settings.exposure = 0.2;
    let next = request(&mut preview, &settings);
    send(initial, frame(), [3.; 3], true);
    tx.send(Response::status(next, DenoiseStatus::Off)).unwrap();
    preview.poll(&ctx);
    assert_eq!(read(&preview), Some(gains));
    send(next, frame(), gains, true);
    preview.poll(&ctx);
    preview.requested.as_mut().unwrap().window = Some((0, 0, 2, 2));
    send(
        next,
        Ok(Frame::Patch(solid(2, 2, 60), (0, 0, 2, 2), None, None)),
        [3.; 3],
        true,
    );
    preview.poll(&ctx);
    assert!(preview.native.patch.is_some());
    assert_eq!(read(&preview), Some(gains));
    send(next, Err("missing profile".into()), gains, true);
    preview.poll(&ctx);
    assert!(read(&preview).is_none());
    settings.exposure = 0.4;
    let retry = request(&mut preview, &settings);
    send(retry, frame(), gains, true);
    preview.poll(&ctx);
    assert_eq!(read(&preview), Some(gains));
    preview.invalidate();
    assert!(read(&preview).is_none());
}

#[test]
fn short_neutral_seeds_custom_white_balance_in_both_interfaces() {
    use egui_kittest::kittest::Queryable;
    use rpe_core::{dcp::ProfileId, Profile, WhiteBalance};
    for (gallery, profile) in [false, true].into_iter().flat_map(|gallery| {
        [
            Profile::Camera,
            Profile::Linear,
            Profile::Monochrome,
            Profile::Dcp(ProfileId::from_sha256([7; 32])),
        ]
        .map(|profile| (gallery, profile))
    }) {
        let path = Path::new("synthetic.dng");
        let (mut app, id) = crate::smoke_helpers::app_with_asset_path(path);
        let version = app.develop.working_version.unwrap();
        let settings = app.develop.working_mut();
        settings.upgrade_process();
        settings.set_profile(profile);
        // This valid SHORT white has a calibrated Tint outside the slider.
        let extreme = matches!(profile, Profile::Camera | Profile::Dcp(_));
        let gains = if extreme {
            [65535_u16, 48000, 57400].map(|v| (f32::from(v) / 65535.).recip())
        } else {
            [1.03, 1., 1.13]
        };
        let m = &app.asset(id).unwrap().metadata.color_matrix;
        let (t, tint) = rpe_core::color::estimate_temp_tint(m, gains);
        let (temperature, tint) =
            rpe_core::calibration::Calibration::default().as_shot_wb_label(t, tint);
        if extreme {
            assert!(tint < -150.);
        }
        let p = app.preview_state.preview_mut();
        p.shown = Some((id, version, path.to_owned()));
        p.native.short_white = Some((profile, gains));
        let mut h = egui_kittest::Harness::new_ui_state(
            move |ui, app: &mut crate::RpeApp| {
                app.develop_wb_controls(ui, id, false);
            },
            app,
        );
        crate::v2::enable(&h.ctx, gallery);
        h.set_size(vec2(400., 300.));
        h.run();
        assert_eq!(crate::ui_dcp::as_shot_gains(h.state(), id), Some(gains));
        assert_eq!(
            h.state().develop.working().white_balance,
            WhiteBalance::AsShot
        );
        h.get_by_label("Custom").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(
            h.state().develop.working().white_balance,
            WhiteBalance::Custom { temperature, tint }
        );
        h.get_by_label("As shot").click();
        h.run();
        assert_eq!(
            h.state().develop.working().white_balance,
            WhiteBalance::AsShot
        );
        // Changing from a local profile or restoring an older built-in edit
        // must stop using the cached unit-scale gains immediately.
        let edit = h.state_mut().develop.working_mut();
        if matches!(profile, Profile::Dcp(_)) {
            edit.set_profile(Profile::Camera);
        } else {
            edit.normalize_short_neutral = false;
        }
        assert_eq!(
            crate::ui_dcp::as_shot_gains(h.state(), id),
            Some([2., 1., 1.7])
        );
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
    // The settled finer image covers Fit, so only prepare for the next edit.
    assert_eq!(rx.try_recv().unwrap().motion, motion::Phase::Prepare);
    assert!(rx.try_recv().is_err());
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
        let patch = || Frame::Patch(solid(window.2, window.3, 150), window, None, None);
        deliver(&tx, req.generation, patch(), true);
        h.step();
        let app = h.state();
        let preview = app.preview_state.preview();
        let tile = preview.native.patch.as_ref().unwrap();
        let painted = h
            .output()
            .shapes
            .iter()
            .find(|s| s.shape.texture_id() == tile.texture.id())
            .expect("native patch drawn");
        let egui::Shape::Rect(rect) = &painted.shape else {
            panic!("expected a textured rectangle");
        };
        assert_eq!(
            (rect.rect.size() * h.ctx.pixels_per_point()).round(),
            vec2(window.2 as f32, window.3 as f32)
        );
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
fn native_tiles_keep_pixel_alignment_across_overscan_boundaries() {
    use egui::emath::GuiRounding;
    let ctx = Context::default();
    let (mut preview, _rx, _tx) = headless();
    let full = vec2(6000., 4000.);
    let texture = rgba_to_texture(&ctx, "base", [1, 1], &[0; 4]);
    let base = texture.id();
    preview.texture = Some(texture);
    preview.shown = Some((1, 1, "synthetic.dng".into()));
    preview.native.geometry = Some((full, None));
    for ppp in [1., 1.25, 1.5, 1.75, 2.] {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(895., 601.) / ppp);
        let mut zoom = crate::zoom::PreviewZoom::default();
        zoom.image_rect(viewport, full, ppp);
        zoom.toggle(None);
        let mut previous = None;
        for (delta, reuse) in [(0., false), (34.25, true), (210.5, false), (-1.3, true)] {
            zoom.pan(vec2(delta, -0.4 * delta));
            let photo = zoom.image_rect(viewport, full, ppp);
            let (visible, _) = zoom.visible_window().unwrap();
            let window = overscan(visible, previous, (6000, 4000)).unwrap();
            assert_eq!(previous == Some(window), reuse);
            previous = Some(window);
            let (x, y, w, h) = window;
            // Only geometry matters here. The shell test checks real textures.
            preview.native.patch = Some(Patch {
                coverage: None,
                texture: preview.texture.clone().unwrap(),
                img: solid(1, 1, 0),
                window,
            });
            let (_, rect) = patch_for(&preview, base, photo).unwrap();
            let painted = rect.round_to_pixels(ppp);
            assert_eq!((painted.size() * ppp).round(), vec2(w as f32, h as f32));
            assert_eq!(
                ((painted.min - photo.min) * ppp).round(),
                vec2(x as f32, y as f32)
            );
        }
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
    settings.ai_denoise.amount = 0.;
    preview.update(&ctx, 1, 1, path, &settings, options(1100));
    assert!(rx.try_recv().unwrap().window.is_some());
    settings.ai_denoise.amount = 60.;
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
        let Frame::Patch(patch, _, Some(converted), None) = native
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
        assert!(native.head.matches(&cpu, raw, &target.1, &zoom.settings));
    }
}

#[test]
fn upgraded_v2_keeps_standard_sharpening_in_srgb_for_proof_and_display() {
    use moxcms::{ColorProfile, ToneReprCurve};
    use rpe_icc::{Intent, Profile, Transform};

    let mut linear = ColorProfile::new_srgb();
    linear.cicp = None;
    let trc = Some(ToneReprCurve::Parametric(vec![1.]));
    linear.red_trc = trc.clone();
    linear.green_trc = trc.clone();
    linear.blue_trc = trc;
    let display = Profile::from_bytes(&linear.encode().unwrap()).unwrap();
    let proof = Profile::from_bytes(&ColorProfile::new_srgb().encode().unwrap()).unwrap();
    let intent = Intent::RelativeColorimetric;

    let mut cached = caches(905, true);
    let renderer = CpuRenderer::default();
    let mut req = request(DevelopSettings::default());
    req.settings.upgrade_process();
    req.settings.sharpen.amount = 120.;
    let mut mask = rpe_core::Mask::from_geometry(rpe_core::MaskGeometry::Linear {
        start: [0.2, 0.],
        end: [0.7, 0.],
    });
    mask.adjustments.sharpness = 100.;
    req.settings.masks.push(mask);
    let window = (333, 4, 160, 16);
    req.window = Some(window);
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
        let Frame::Patch(patch, _, Some(device), None) = native
            .render(&renderer, raw, &req, target)
            .unwrap()
            .unwrap()
        else {
            panic!("missing color-managed native preview")
        };
        let screen = screen.unwrap();
        let (x, y, w, h) = window;
        for row in 0..h {
            let pos = 4 * ((y + row) * srgb.width + x);
            let i = 4 * w * row;
            assert_eq!(patch.rgba[i..][..4 * w], srgb.rgba[pos..][..4 * w]);
            assert_eq!(device[i..][..4 * w], screen[pos..][..4 * w]);
        }
        // The comparison starts from the quantized picker. Its half-code
        // error can become just over one level near linear white.
        let worst = patch
            .rgba
            .iter()
            .zip(&device)
            .map(|(s, d)| {
                let expected =
                    (rpe_core::color::srgb_linearize(f32::from(*s) / 255.) * 255.).round() as u8;
                d.abs_diff(expected)
            })
            .max()
            .unwrap();
        assert!(worst <= 2, "linear display differed by {worst} levels");
    }
}

#[path = "develop_preview_mask_zoom_tests.rs"]
mod mask_zoom;

#[test]
fn a_full_queue_keeps_the_last_accepted_color_and_native_refinement_live() {
    let (mut preview, rx, tx) = headless();
    let ctx = Context::default();
    let path = Path::new("synthetic.raw");
    let update = |p: &mut LivePreview, color, ds| {
        let mut s = DevelopSettings::default();
        s.upgrade_process();
        s.color_nr = color;
        p.update(
            &ctx,
            1,
            1,
            path,
            &s,
            PreviewOptions {
                downsample: Some(ds),
                visible: Some(((500, 250, 100, 70), vec2(1600., 800.))),
                ..Default::default()
            },
        );
    };
    // Fill the actual request channel with a drag ending at Color 25.
    for step in 0..REQUEST_DEPTH {
        update(&mut preview, 25. - (REQUEST_DEPTH - step - 1) as f32, 4);
    }
    update(&mut preview, 60., 4);
    update(&mut preview, 25., 1);
    update(&mut preview, 25., 4);
    let fit = rx.try_iter().last().unwrap();
    assert_eq!(fit.settings.color_nr, 25.);
    assert_eq!(preview.generation, fit.generation);
    assert!(!fit.cancel.load(Ordering::Relaxed));
    let whole = |value| {
        let img = solid(400, 200, value);
        let hist = img.histogram(HISTOGRAM_BINS);
        Frame::Whole((img, hist, 4, None, None), (1600, 800))
    };
    deliver(&tx, fit.generation, whole(10), true);
    update(&mut preview, 25., 4);
    assert!(!preview.is_rendering());
    assert!(rx.try_recv().is_err());
    update(&mut preview, 25., 1);
    let native = rx.try_recv().unwrap();
    assert_eq!(native.reuse_base, Some(fit.generation));
    let window = native.window.unwrap();
    let patch = || Frame::Patch(solid(window.2, window.3, 20), window, None, None);
    deliver(&tx, native.generation, patch(), true);
    preview.poll(&ctx);
    assert!(preview.native.patch.is_some());

    for _ in 0..REQUEST_DEPTH {
        assert!(preview
            .worker
            .as_ref()
            .unwrap()
            .tx
            .try_send(native.clone())
            .is_ok());
    }
    update(&mut preview, 60., 4);
    assert_eq!(preview.native.base, Some(fit.generation));
    assert!(preview.native.patch.is_some());
    assert!(!native.cancel.load(Ordering::Relaxed));
    assert_eq!(rx.try_iter().count(), REQUEST_DEPTH);
    update(&mut preview, 60., 4);
    let replacement = rx.try_recv().unwrap();
    assert!(native.cancel.load(Ordering::Relaxed));
    assert!(preview.native.base.is_none() && preview.native.patch.is_none());
    deliver(&tx, native.generation, patch(), true);
    deliver(&tx, fit.generation, whole(30), true);
    preview.poll(&ctx);
    assert!(preview.is_rendering());
    assert_eq!(preview.rgba_for(1, 1, path).unwrap().2[0], 10);
    deliver(&tx, replacement.generation, whole(40), true);
    preview.poll(&ctx);
    assert!(!preview.is_rendering());
    assert_eq!(preview.rgba_for(1, 1, path).unwrap().2[0], 40);
}

#[test]
fn pan_matches_independent_windows_after_diagonal_motion_and_edit() {
    let (raw, scale) = match std::env::var_os("RPE_PREVIEW_PROBE_RAW") {
        Some(path) => (
            Arc::new(rpe_core::decode(std::path::Path::new(&path)).unwrap()),
            1,
        ),
        None => {
            let mut raw = caches(640, true).decoded.unwrap().2;
            let r = Arc::get_mut(&mut raw).unwrap();
            r.height = 448;
            r.metadata.height = 448;
            r.samples = (0..r.width * r.height)
                .map(|i| 1800 + ((i * 37) % 900) as u16)
                .collect();
            (raw, 8)
        }
    };
    let mut req = request(DevelopSettings::default());
    req.settings.upgrade_process();
    let renderer = CpuRenderer::default();
    let mut cache = Cache {
        base: Some(1),
        ..Default::default()
    };
    req.reuse_base = Some(1);
    for (n, (x, y, width, height)) in [
        (640, 535, 3616, 2194),
        (1040, 695, 3616, 2194),
        (640, 535, 3616, 2194),
        (1408, 895, 3488, 2194),
        (1276, 829, 3616, 2194),
        (1144, 763, 3616, 2194),
        (880, 631, 3616, 2194),
        (880, 631, 3616, 2194),
        (1040, 695, 3616, 2194),
    ]
    .into_iter()
    .enumerate()
    {
        let w = (x / scale, y / scale, width / scale, height / scale);
        if n == 7 {
            req.settings.exposure = 1.5;
            req.reuse_base = None;
            cache.base = Some(8);
        }
        if n == 8 {
            req.reuse_base = Some(8);
        }
        req.window = Some(w);
        let t = target(&req, &raw, 1, 5).unwrap();
        let Frame::Patch(actual, _, _, _) =
            cache.refine(&renderer, &raw, &req, t).unwrap().unwrap()
        else {
            panic!()
        };
        let Frame::Patch(expected, _, _, _) = Cache::default()
            .render(&renderer, &raw, &req, t)
            .unwrap()
            .unwrap()
        else {
            panic!()
        };
        assert!(actual == expected, "pan {n} differs");
    }
}
