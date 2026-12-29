use super::*;
use crate::denoise_preview::{DenoiseCache, DenoiseFailure};
use std::time::Duration;

fn settings(amount: f32) -> DevelopSettings {
    let mut s = DevelopSettings::default();
    s.ai_denoise.enabled = true;
    s.ai_denoise.amount = amount;
    s.color_nr = 70.0;
    s.luma_nr = 35.0;
    s
}

pub(super) fn request(s: DevelopSettings) -> Request {
    Request {
        motion: motion::Phase::Still,
        ticket: None,
        window: None,
        reuse_base: None,
        screen: None,
        catalog: None,
        generation: 1,
        id: 1,
        path: PathBuf::from("synthetic.arw"),
        version: 1,
        frame: 0,
        settings: s,
        downsample: Some(1),
        sharpen_mask: false,
        mask_overlay: None,
        cancel: Arc::new(AtomicBool::new(false)),
        action: None,
    }
}

pub(super) fn caches(width: usize, supported: bool) -> Caches {
    let mut metadata = crate::smoke_helpers::fake_asset().metadata;
    metadata.width = width as u32;
    metadata.height = 32;
    metadata.active_area = None;
    metadata.crop_area = None;
    Caches {
        decoded: Some((
            1,
            PathBuf::from("synthetic.arw"),
            Arc::new(DecodedRaw {
                metadata,
                width,
                height: 32,
                samples: (0..width * 32)
                    .map(|i| 1800 + ((i * 37) % 900) as u16)
                    .collect(),
                dng_baseline_ev: None,
                as_shot_estimate: Default::default(),
            }),
        )),
        version: Some(1),
        ai: DenoiseCache::configured(None, supported),
        ..Default::default()
    }
}

fn failure() -> DenoiseStatus {
    DenoiseStatus::Unavailable(DenoiseFailure::new(
        "AI denoise processing failed.",
        "Injected inference failure; choose Retry.",
        true,
    ))
}

#[test]
fn screen_transform_is_applied_only_to_the_photo_texture() {
    let renderer = CpuRenderer::default();
    let mut caches = caches(64, true);
    let mut req = request(DevelopSettings::default());
    let profile =
        rpe_icc::Profile::from_bytes(&moxcms::ColorProfile::new_display_p3().encode().unwrap())
            .unwrap();
    let transform =
        rpe_icc::Transform::display(&profile, rpe_icc::Intent::RelativeColorimetric).unwrap();
    for ds in [2, 1] {
        req.screen = None;
        let (base, hist, _, _, screen) = render_pass(&renderer, &mut caches, &req, ds)
            .unwrap()
            .unwrap();
        assert!(screen.is_none());
        req.screen = Some(transform.clone());
        let (original, managed_hist, _, _, screen) = render_pass(&renderer, &mut caches, &req, ds)
            .unwrap()
            .unwrap();
        assert_eq!(original, base);
        assert_eq!(hist.r, managed_hist.r);
        assert_eq!(hist.g, managed_hist.g);
        assert_eq!(hist.b, managed_hist.b);
        let raw = &caches.decoded.as_ref().unwrap().2;
        let head = &caches
            .heads
            .iter()
            .find(|(_, scale, _)| *scale == ds)
            .unwrap()
            .2;
        let convert = super::screen::converter(&transform);
        let separate = renderer
            .render_working_with_output(head, raw, &req.settings, Some(&convert), None)
            .unwrap()
            .unwrap();
        assert_ne!(separate, original);
        assert_eq!(screen.unwrap(), separate.rgba);
    }
    req.sharpen_mask = true;
    let (_, _, _, _, screen) = render_pass(&renderer, &mut caches, &req, 1)
        .unwrap()
        .unwrap();
    assert!(screen.is_none());
}

#[test]
fn real_model_worker_keeps_full_image_and_applies_latest_edits_when_configured() {
    let Some(dir) = std::env::var_os("RPE_DENOISE_MODELS_DIR") else {
        assert!(
            std::env::var_os("RPE_DENOISE_REQUIRE_MODEL").is_none(),
            "real denoise model path required"
        );
        return;
    };
    let download = std::env::var_os("RPE_DENOISE_TEST_DOWNLOAD").is_some();
    let installed = tempfile::tempdir().unwrap();
    let dir = if download {
        installed.path().into()
    } else {
        PathBuf::from(dir)
    };
    let mut cached = caches(32, true);
    cached.ai = DenoiseCache::in_dir(dir.clone());
    let (tx, rx) = mpsc::channel();
    let (results, responses) = mpsc::channel();
    let ctx = Context::default();
    let worker = thread::spawn(move || super::worker::worker_loop_cached(rx, results, ctx, cached));
    let mut req = request(settings(50.0));
    req.action = download.then_some(DenoiseAction::Retry(Some(
        crate::denoise_job::Download::Model,
    )));
    tx.send(req.clone()).unwrap();
    let first = responses.recv_timeout(Duration::from_secs(15)).unwrap();
    assert!(first.finished && !first.status_only);
    assert_eq!(first.result.unwrap().whole().0.width, 32);
    assert_ne!(first.denoise, DenoiseStatus::Applied);
    req.cancel.store(true, Ordering::Relaxed);
    req.action = None;
    req.cancel = Arc::new(AtomicBool::new(false));
    req.generation = 2;
    req.settings.exposure = 1.0;
    req.settings.ai_denoise.amount = 25.0;
    tx.send(req.clone()).unwrap();
    // Only a hang should reach this. A worker that dies ends the wait at once,
    // and one real inference can take minutes while other builds run.
    let deadline = Instant::now() + Duration::from_secs(1800);
    let applied = loop {
        assert!(Instant::now() < deadline, "real worker did not finish AI");
        // There is no progress message within an individual inference.
        // Bound the complete operation by the deadline above, while keeping
        // the short limits on the fallback and cached edit responses.
        let response = responses
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("real denoise worker did not finish before the deadline");
        if let DenoiseStatus::Unavailable(failure) = &response.denoise {
            panic!("real denoise worker failed: {failure:?}");
        }
        if response.generation == 2
            && !response.status_only
            && response.denoise == DenoiseStatus::Applied
        {
            break response;
        }
    };
    assert!(applied.result.is_ok());
    assert!(rpe_ai::denoise_store::verified(&dir).is_ok());
    req.generation = 3;
    req.settings.ai_denoise.amount = 75.0;
    tx.send(req.clone()).unwrap();
    let response = responses.recv_timeout(Duration::from_secs(15)).unwrap();
    assert_eq!(response.generation, 3);
    assert_eq!(response.denoise, DenoiseStatus::Applied);
    drop(tx);
    worker.join().unwrap();
}

#[test]
fn full_resolution_fallback_matches_manual_noise_reduction_for_missing_and_unsupported_ai() {
    let renderer = CpuRenderer::default();
    for supported in [false, true] {
        let mut caches = caches(64, supported);
        let req = request(settings(50.0));
        let saved = req.settings.to_json().unwrap();
        let (fallback, _, ds, _, _) = render_pass(&renderer, &mut caches, &req, 1)
            .unwrap()
            .unwrap();
        assert_eq!(ds, 1);
        assert!(matches!(caches.ai.status, DenoiseStatus::Unavailable(_)));
        assert_eq!(
            req.settings.to_json().unwrap(),
            saved,
            "fallback preserves requested edits"
        );
        let mut ordinary = request(req.settings.clone());
        ordinary.settings.ai_denoise.enabled = false;
        let (expected, _, _, _, _) = render_pass(&renderer, &mut caches, &ordinary, 1)
            .unwrap()
            .unwrap();
        assert_eq!(fallback.rgba, expected.rgba);
        let mut changed = request(req.settings.clone());
        changed.settings.exposure = 1.0;
        let (edited, _, _, _, _) = render_pass(&renderer, &mut caches, &changed, 1)
            .unwrap()
            .unwrap();
        assert_ne!(fallback.rgba, edited.rgba);
    }
}

#[test]
fn zero_amount_bypasses_ai_and_matches_ai_off() {
    let renderer = CpuRenderer::default();
    let mut caches = caches(64, false);
    let req = request(settings(0.0));
    let (zero, _, _, _, _) = render_pass(&renderer, &mut caches, &req, 1)
        .unwrap()
        .unwrap();
    assert_eq!(caches.ai.status, DenoiseStatus::Off);
    let mut off = request(req.settings.clone());
    off.settings.ai_denoise.enabled = false;
    let (ordinary, _, _, _, _) = render_pass(&renderer, &mut caches, &off, 1)
        .unwrap()
        .unwrap();
    assert_eq!(zero.rgba, ordinary.rgba);
}

#[test]
fn canceled_preparation_does_not_remember_a_failure_for_the_next_edit() {
    let renderer = CpuRenderer::default();
    let mut caches = caches(64, true);
    let req = request(settings(50.0));
    let _ = worker::render_pass_with_ai(&renderer, &mut caches, &req, 1, |ai, req, ds, head| {
        ai.prepare(&req.settings, ds, head, || true)
    })
    .unwrap()
    .unwrap();
    assert_eq!(caches.ai.status, DenoiseStatus::Pending);
    render_pass(&renderer, &mut caches, &req, 1)
        .unwrap()
        .unwrap();
    assert!(matches!(caches.ai.status, DenoiseStatus::Unavailable(_)));
}

#[test]
fn relinked_source_with_same_asset_id_is_decoded_again() {
    let mut caches = caches(64, true);
    let file = tempfile::NamedTempFile::new().unwrap();
    assert!(
        caches.ensure_decoded(1, file.path(), 0).is_err(),
        "a changed path is not the old decoded RAW"
    );
}

#[test]
fn inference_failure_falls_back_and_cancellation_does_not_publish_it() {
    let renderer = CpuRenderer::default();
    let mut caches = caches(64, true);
    let req = request(settings(100.0));
    let (image, _, _, _, _) =
        worker::render_pass_with_ai(&renderer, &mut caches, &req, 1, |ai, _, _, _| {
            ai.status = failure();
            None
        })
        .unwrap()
        .unwrap();
    let mut off = request(req.settings.clone());
    off.settings.ai_denoise.enabled = false;
    let (expected, _, _, _, _) = render_pass(&renderer, &mut caches, &off, 1)
        .unwrap()
        .unwrap();
    assert_eq!(image.rgba, expected.rgba);
    assert!(
        worker::render_pass_with_ai(&renderer, &mut caches, &req, 1, |ai, req, _, _| {
            ai.status = failure();
            req.cancel.store(true, Ordering::Relaxed);
            None
        })
        .is_none()
    );
}

#[test]
fn successful_ai_plate_is_applied_and_removed_when_ai_becomes_unavailable() {
    let renderer = CpuRenderer::default();
    let mut caches = caches(64, true);
    let req = request(settings(100.0));
    let (ai, _, _, _, _) =
        worker::render_pass_with_ai(&renderer, &mut caches, &req, 1, |cache, _, _, head| {
            cache.status = DenoiseStatus::Applied;
            AiPlate::new(
                head.width,
                head.height,
                vec![[0; 3]; head.width * head.height],
            )
        })
        .unwrap()
        .unwrap();
    let (fallback, _, _, _, _) =
        worker::render_pass_with_ai(&renderer, &mut caches, &req, 1, |cache, _, _, _| {
            cache.status = failure();
            None
        })
        .unwrap()
        .unwrap();
    assert_ne!(ai.rgba, fallback.rgba);
    let mut off = request(req.settings.clone());
    off.settings.ai_denoise.enabled = false;
    let (ordinary, _, _, _, _) = render_pass(&renderer, &mut caches, &off, 1)
        .unwrap()
        .unwrap();
    assert_eq!(fallback.rgba, ordinary.rgba);
}

#[test]
fn worker_delivers_proxy_then_full_resolution_despite_missing_model() {
    let (tx, requests) = mpsc::channel();
    let (responses, rx) = mpsc::channel();
    let caches = caches(1024, true);
    let ctx = Context::default();
    let worker =
        thread::spawn(move || worker::worker_loop_cached(requests, responses, ctx, caches));
    tx.send(request(settings(50.0))).unwrap();
    let proxy = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(!proxy.finished);
    assert!(proxy.result.unwrap().whole().2 > 1);
    let full = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(full.finished);
    assert!(matches!(full.denoise, DenoiseStatus::Unavailable(_)));
    let (image, _, ds, _, _) = full.result.unwrap().whole();
    assert_eq!(ds, 1);
    assert_eq!(image.width, 1024);
    drop(tx);
    worker.join().unwrap();
}

#[test]
fn proxy_does_not_finish_request_and_failure_remains_visible_after_full_image() {
    let ctx = Context::default();
    let (mut preview, requests, responses) = super::tests::headless();
    let req = request(settings(50.0));
    preview.update(
        &ctx,
        req.id,
        1,
        &req.path,
        &req.settings,
        PreviewOptions {
            downsample: Some(1),
            ..Default::default()
        },
    );
    let sent = requests.recv().unwrap();
    for (finished, downsample) in [(false, 4), (true, 1)] {
        let image = RenderedImage {
            width: 2,
            height: 2,
            rgba: vec![128; 16],
        };
        let hist = image.histogram(HISTOGRAM_BINS);
        responses
            .send(Response {
                generation: sent.generation,
                result: Ok(native::Frame::Whole(
                    (image, hist, downsample, None, None),
                    (2, 2),
                )),
                render_ms: 1.0,
                finished,
                status_only: false,
                short_white: None,
                denoise: failure(),
            })
            .unwrap();
        preview.poll(&ctx);
        assert_eq!(preview.is_rendering(), !finished);
        assert_eq!(
            preview.denoise_status_for(1, 1, &req.path, 0, None, &req.settings),
            failure()
        );
        assert!(preview.texture_for(1, 1, &req.path).is_some());
        assert!(
            preview.error().is_none(),
            "AI failure is not a render failure"
        );
    }
    preview.update(
        &ctx,
        1,
        1,
        &req.path,
        &req.settings,
        PreviewOptions {
            downsample: Some(1),
            ..Default::default()
        },
    );
    assert!(
        requests.try_recv().is_err(),
        "no automatic retry each frame"
    );
    preview.status.pending = Some(recovery::Pending::for_request(
        &sent,
        DenoiseAction::Retry(None),
    ));
    preview.update(
        &ctx,
        1,
        1,
        &req.path,
        &req.settings,
        PreviewOptions {
            downsample: Some(1),
            ..Default::default()
        },
    );
    let retry = requests.recv().unwrap();
    assert_eq!(retry.action, Some(DenoiseAction::Retry(None)));
    assert!(retry.generation > sent.generation);
    assert_eq!(retry.settings, req.settings);
}

#[test]
fn old_photo_failure_and_results_do_not_leak_into_new_photo_or_catalog() {
    let ctx = Context::default();
    let (mut preview, requests, responses) = super::tests::headless();
    let req = request(settings(50.0));
    preview.update(
        &ctx,
        1,
        1,
        &req.path,
        &req.settings,
        PreviewOptions::default(),
    );
    let old = requests.recv().unwrap();
    preview.update(
        &ctx,
        2,
        2,
        Path::new("new.arw"),
        &req.settings,
        PreviewOptions::default(),
    );
    requests.recv().unwrap();
    responses
        .send(Response {
            generation: old.generation,
            result: Err("old render".into()),
            render_ms: 1.0,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: failure(),
        })
        .unwrap();
    preview.poll(&ctx);
    assert!(preview.error().is_none());
    assert!(preview.is_rendering());
    assert_eq!(
        preview.denoise_status_for(2, 2, Path::new("new.arw"), 0, None, &req.settings),
        DenoiseStatus::Pending
    );
    let cancel = preview.cancel.as_ref().unwrap().clone();
    drop(preview); // catalog switching drops the old PreviewState/worker handles
    assert!(cancel.load(Ordering::Relaxed));
    assert!(responses
        .send(Response {
            generation: old.generation,
            result: Err("late catalog render".into()),
            render_ms: 1.0,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: failure()
        })
        .is_err());
}

#[test]
fn detail_panel_shows_reason_with_an_image_and_retry_preserves_edits() {
    use egui_kittest::kittest::Queryable;
    let (mut app, id) = crate::smoke_helpers::app_in_develop();
    app.develop.replace_working(settings(50.0), &mut app.canvas);
    let path = app.asset(id).unwrap().path.clone();
    let version = app.develop.working_version.unwrap();
    let (mut preview, _requests, responses) = super::tests::headless();
    preview.generation = 1;
    preview.requested = Some(RequestKey {
        frame: 0,
        window: None,
        catalog: None,
        id,
        version,
        path,
        settings: app.develop.working().clone(),
        downsample: Some(1),
        sharpen_mask: false,
        mask_overlay: None,
    });
    let image = RenderedImage {
        width: 2,
        height: 2,
        rgba: vec![128; 16],
    };
    let hist = image.histogram(HISTOGRAM_BINS);
    responses
        .send(Response {
            generation: 1,
            result: Ok(native::Frame::Whole((image, hist, 1, None, None), (2, 2))),
            render_ms: 1.0,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: failure(),
        })
        .unwrap();
    preview.poll(&Context::default());
    *app.preview_state.preview_mut() = preview;
    let saved = app.develop.working().to_json().unwrap();
    let mut harness = crate::smoke_helpers::detail_harness(app, id);
    harness.get_by_label("AI denoise not applied");
    harness.get_by_label("AI denoise processing failed.");
    let rail = harness
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Color")
        .rect();
    let before = harness.state().develop.working().color_nr;
    crate::smoke_helpers::primary_clicks(
        &mut harness,
        rail.left_center() + egui::vec2(10.0, 0.0),
        1,
    );
    assert_ne!(
        harness.state().develop.working().color_nr,
        before,
        "manual controls remain enabled after AI failure"
    );
    harness.state_mut().undo();
    assert_eq!(harness.state().develop.working().color_nr, before);
    harness.state_mut().redo();
    assert_ne!(harness.state().develop.working().color_nr, before);
    harness.state_mut().undo();
    harness.run();
    harness.get_by_label("Retry denoise").click();
    harness.run();
    assert_eq!(harness.state().develop.working().to_json().unwrap(), saved);
    assert!(harness
        .state()
        .preview_state
        .preview()
        .status
        .pending
        .is_some());
}

#[test]
fn switching_photos_keeps_finished_results_and_a_failed_open_keeps_the_current_one() {
    let dir = tempfile::tempdir().unwrap();
    let photo = |id: AssetId| {
        let mut req = request(settings(50.0));
        req.id = id;
        req.version = id;
        req.path = dir.path().join(format!("{id}.dng"));
        req
    };
    let (first, second, missing) = (photo(1), photo(2), photo(3));
    for req in [&first, &second] {
        std::fs::write(&req.path, rpe_core::test_support::dcp_pair().0).unwrap();
    }
    let plate = AiPlate::new(1, 1, vec![[7; 3]]).unwrap();
    let mut caches = Caches::default();
    caches.select(&first).unwrap();
    caches.ai.plate = Some(plate.clone());

    caches.select(&second).unwrap();
    assert!(caches.ai.plate.is_none());
    assert!(caches.select(&missing).is_err());
    caches.select(&first).unwrap();
    assert_eq!(caches.ai.plate.as_ref().unwrap().rgb, plate.rgb);

    assert!(caches.select(&missing).is_err());
    assert_eq!(caches.ai.plate.as_ref().unwrap().rgb, plate.rgb);

    // An edited file is a different photo, even under the same name.
    caches.select(&second).unwrap();
    let mut changed = std::fs::read(&first.path).unwrap();
    changed.push(0);
    std::fs::write(&first.path, changed).unwrap();
    caches.select(&first).unwrap();
    assert!(caches.ai.plate.is_none());

    // Another catalog may use the same numbers for other photos.
    caches.ai.plate = Some(plate);
    caches.select(&second).unwrap();
    let mut elsewhere = first.clone();
    elsewhere.catalog = Some(dir.path().join("other.rpedb"));
    caches.select(&elsewhere).unwrap();
    assert!(caches.ai.plate.is_none());
}
