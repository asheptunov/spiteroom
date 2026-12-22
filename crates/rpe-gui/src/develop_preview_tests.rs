use super::*;
use std::time::Duration;

use rpe_core::{decode, test_support::fixtures_or_skip};

const ID: AssetId = 1;

#[test]
fn dcp_worker_reuses_the_head_but_checks_profiles_for_each_edit() {
    dcp_worker_with_neutral(rpe_core::test_support::dcp_pair(), None);
}

#[test]
fn dcp_worker_sends_short_neutral_gains_only_for_verified_profiles() {
    let neutral = [65535u16, 48000, 57400];
    dcp_worker_with_neutral(
        rpe_core::test_support::dcp_pair_with_neutral(neutral, None),
        Some(neutral.map(|n| (f32::from(n) / 65535.).recip())),
    );
}

fn dcp_worker_with_neutral((raw, profile): (Vec<u8>, Vec<u8>), expected_gains: Option<[f32; 3]>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("raw.dng");
    let selected = dir.path().join("selected.dcp");
    let catalog = dir.path().join("catalog.rpedb");
    std::fs::write(&path, raw).unwrap();
    std::fs::write(&selected, profile).unwrap();
    let decoded = decode(&path).unwrap();
    let input = rpe_core::raw::dcp_input(&path, &decoded.metadata).unwrap();
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.masks.push(rpe_core::Mask::from_geometry(
        rpe_core::MaskGeometry::Linear {
            start: [0.; 2],
            end: [1.; 2],
        },
    ));
    let store = rpe_catalog::dcp::ProfileStore::for_catalog(&catalog);
    let id = store.bind(&mut settings, &input, &selected).unwrap();
    let expected =
        rpe_catalog::dcp::renderer_for(Some(&catalog), &decoded, &path, &settings).unwrap();
    let (tx, rx) = mpsc::channel();
    let (results, responses) = mpsc::channel();
    let handle = thread::spawn(move || {
        worker::worker_loop_cached(rx, results, Context::default(), Caches::default());
    });
    let run = |generation, ds, sharpen_mask, settings: &DevelopSettings| {
        tx.send(Request {
            window: None,
            reuse_base: None,
            screen: None,
            catalog: Some(catalog.clone()),
            generation,
            id: ID,
            path: path.clone(),
            frame: 0,
            settings: settings.clone(),
            downsample: Some(ds),
            sharpen_mask,
            mask_overlay: Some(0),
            cancel: Arc::new(AtomicBool::new(false)),
            retry_ai: false,
            download_ai: None,
            cancel_ai: false,
        })
        .unwrap();
        let reply = responses.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(reply.generation, generation);
        assert!(reply.finished);
        if reply.result.is_ok() {
            assert_eq!(
                reply.short_white,
                expected_gains.map(|gains| (settings.profile, gains))
            );
        } else {
            assert!(reply.short_white.is_none());
        }
        reply.result.map(native::Frame::whole)
    };
    for (n, ds) in [(1, 2), (2, 1)] {
        let (image, _, scale, mask, _) = run(n, ds, false, &settings).unwrap();
        let params = RenderParams {
            downsample: ds,
            ..Default::default()
        };
        let head = expected.working_image(&decoded, &params, None).unwrap();
        assert_eq!(
            image,
            expected
                .render_working(&head, &decoded, &settings, None)
                .unwrap()
        );
        assert_eq!(scale, ds);
        assert_eq!(mask.unwrap().1.coverage.len(), image.width * image.height);
    }
    assert!(run(3, 1, true, &settings).is_ok());
    std::fs::remove_file(dir.path().join("dcp-profiles").join(format!("{id}.dcp"))).unwrap();
    assert!(run(4, 1, false, &settings).unwrap_err().contains("missing"));
    assert!(run(5, 1, true, &settings).unwrap_err().contains("missing"));
    store
        .bind(&mut settings.clone(), &input, &selected)
        .unwrap();
    assert!(run(6, 1, false, &settings).is_ok());
    use rpe_core::Renderer;
    let mut built_in = settings.clone();
    built_in.set_profile(rpe_core::Profile::Camera);
    for (generation, normalized) in [(7, false), (8, true), (9, false)] {
        built_in.normalize_short_neutral = normalized;
        let image = run(generation, 1, false, &built_in).unwrap().0;
        let fresh = CpuRenderer::default()
            .render(&decoded, &built_in, &RenderParams::full())
            .unwrap()
            .image;
        assert_eq!(image, fresh);
    }
    drop(tx);
    handle.join().unwrap();
}
#[test]
fn dcp_retry_reissues_an_unchanged_edit_and_invalidates_stale_texture() {
    let (mut preview, requests, replies) = headless();
    let ctx = Context::default();
    let id = rpe_core::dcp::ProfileId::from_sha256([1; 32]);
    let settings = DevelopSettings {
        profile: rpe_core::Profile::Dcp(id),
        process_version: rpe_core::ProcessVersion::V2,
        ..Default::default()
    };
    let path = Path::new("raw.dng");
    let update = |preview: &mut LivePreview| {
        preview.update(&ctx, ID, 1, path, &settings, PreviewOptions::default())
    };
    update(&mut preview);
    let req = requests.recv().unwrap();
    preview.shown = Some((ID, 1, path.to_owned()));
    replies
        .send(Response {
            generation: req.generation,
            result: Err("missing profile".into()),
            render_ms: 0.,
            finished: true,
            denoise: DenoiseStatus::Off,
            status_only: false,
            short_white: None,
        })
        .unwrap();
    update(&mut preview);
    assert!(preview.shown.is_none());
    assert_eq!(preview.error(), Some("missing profile"));
    assert!(requests.try_recv().is_err());
    preview.invalidate();
    update(&mut preview);
    assert!(requests.recv().unwrap().generation > req.generation);
}

fn edit(exposure: f32) -> DevelopSettings {
    DevelopSettings {
        exposure,
        ..Default::default()
    }
}

/// Install a fake worker so `update` doesn't spawn a thread; hand back the
/// UI→worker request channel (to inspect what was sent) and the worker→UI
/// response sender (to feed responses in).
pub(super) fn headless() -> (LivePreview, Receiver<Request>, Sender<Response>) {
    let (req_tx, req_rx) = mpsc::sync_channel::<Request>(REQUEST_DEPTH);
    let (resp_tx, resp_rx) = mpsc::channel::<Response>();
    let mut lp = LivePreview::default();
    lp.worker = Some(Worker {
        tx: req_tx,
        rx: resp_rx,
    });
    (lp, req_rx, resp_tx)
}

#[test]
fn a_burst_of_edits_bumps_generation_and_cancels_the_previous() {
    let ctx = Context::default();
    let (mut lp, req_rx, _resp_tx) = headless();
    let path = Path::new("unused.raw");

    for i in 0..4 {
        lp.update(
            &ctx,
            ID,
            1,
            path,
            &edit(i as f32 * 0.1),
            PreviewOptions::default(),
        );
    }

    let reqs: Vec<_> = req_rx.try_iter().collect();
    assert_eq!(reqs.len(), 4, "one request per distinct edit");
    for w in reqs.windows(2) {
        assert!(
            w[1].generation > w[0].generation,
            "generations strictly increase"
        );
        assert!(
            w[0].cancel.load(Ordering::Relaxed),
            "a superseded request is cancelled"
        );
    }
    assert!(
        !reqs.last().unwrap().cancel.load(Ordering::Relaxed),
        "the newest request stays live"
    );
}

#[test]
fn edge_demosaic_replaces_cached_heads_and_keeps_ai_input_standard() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chart.dng");
    std::fs::write(&path, rpe_core::test_support::dcp_pair().0).unwrap();
    let renderer = CpuRenderer::default();
    let mut caches = Caches::default();
    caches.ensure_decoded(ID, &path).unwrap();
    let mut req = Request {
        window: None,
        reuse_base: None,
        screen: None,
        catalog: None,
        generation: 1,
        id: ID,
        path,
        frame: 0,
        settings: DevelopSettings::default(),
        downsample: None,
        sharpen_mask: false,
        mask_overlay: None,
        cancel: Arc::new(AtomicBool::new(false)),
        retry_ai: false,
        download_ai: None,
        cancel_ai: false,
    };
    req.settings.upgrade_process();
    for enabled in [false, true, false, true] {
        req.settings.edge_demosaic = enabled;
        for ds in [2, 1] {
            let (img, _, _, _, _) = render_pass(&renderer, &mut caches, &req, ds)
                .unwrap()
                .unwrap();
            let raw = &caches.decoded.as_ref().unwrap().2;
            let head = &caches.heads.iter().find(|(_, d, _)| *d == ds).unwrap().2;
            assert!(head.matches_demosaic(raw, &req.settings));
            let expected = renderer
                .working_image_for_settings(
                    raw,
                    &RenderParams {
                        downsample: ds,
                        region: None,
                    },
                    &req.settings,
                    None,
                )
                .unwrap();
            assert_eq!(head.camera_rgb(), expected.camera_rgb());
            assert!(
                renderer
                    .render_working(&expected, raw, &req.settings, None)
                    .unwrap()
                    == img
            );
        }
        assert_eq!(caches.heads.len(), 2);
    }
    let address = caches
        .heads
        .iter()
        .find(|(_, ds, _)| *ds == 1)
        .unwrap()
        .2
        .camera_rgb()
        .as_ptr();
    req.settings.exposure = 0.5;
    render_pass(&renderer, &mut caches, &req, 1)
        .unwrap()
        .unwrap();
    assert_eq!(
        address,
        caches
            .heads
            .iter()
            .find(|(_, ds, _)| *ds == 1)
            .unwrap()
            .2
            .camera_rgb()
            .as_ptr()
    );
    req.settings.ai_denoise.enabled = true;
    req.settings.ai_denoise.amount = 60.;
    for ds in [2, 1] {
        worker::render_pass_with_ai(&renderer, &mut caches, &req, ds, |_, _, _, _| None)
            .unwrap()
            .unwrap();
        let raw = &caches.decoded.as_ref().unwrap().2;
        assert!(caches
            .heads
            .iter()
            .all(|(_, _, h)| h.matches_demosaic(raw, &req.settings)));
    }
    req.cancel.store(true, Ordering::Relaxed);
    assert!(render_pass(&renderer, &mut caches, &req, 1).is_none());
}

#[test]
fn process_change_and_undo_invalidate_preview_with_identical_sliders() {
    let ctx = Context::default();
    let (mut preview, requests, _responses) = headless();
    let path = Path::new("unused.raw");
    let before = edit(0.25);
    let mut after = before.clone();
    assert!(after.upgrade_process());
    for settings in [&before, &after, &after, &before] {
        preview.update(&ctx, ID, 1, path, settings, PreviewOptions::default());
    }
    let reqs: Vec<_> = requests.try_iter().collect();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].settings, before);
    assert_eq!(reqs[1].settings, after);
    assert_eq!(reqs[2].settings, before);
    for pair in reqs.windows(2) {
        assert!(pair[0].cancel.load(Ordering::Relaxed));
        assert!(pair[0].generation < pair[1].generation);
    }
}

#[test]
fn unchanged_settings_send_no_new_request() {
    let ctx = Context::default();
    let (mut lp, req_rx, _resp_tx) = headless();
    let path = Path::new("unused.raw");
    let s = edit(0.2);
    lp.update(&ctx, ID, 1, path, &s, PreviewOptions::default());
    lp.update(&ctx, ID, 1, path, &s, PreviewOptions::default());
    lp.update(&ctx, ID, 1, path, &s, PreviewOptions::default());
    assert_eq!(
        req_rx.try_iter().count(),
        1,
        "identical edits coalesce to one request"
    );
}

#[test]
fn mask_overlay_selection_invalidates_the_request_and_hides_stale_coverage() {
    let ctx = Context::default();
    let (mut preview, requests, _responses) = headless();
    let path = Path::new("unused.raw");
    let settings = DevelopSettings::default();
    preview.shown_mask_overlay = Some((
        0,
        RenderedMaskCoverage {
            width: 1,
            height: 1,
            coverage: vec![1.0],
        },
    ));

    preview.update(
        &ctx,
        ID,
        1,
        path,
        &settings,
        PreviewOptions {
            mask_overlay: Some(0),
            ..Default::default()
        },
    );
    preview.update(
        &ctx,
        ID,
        1,
        path,
        &settings,
        PreviewOptions {
            mask_overlay: Some(1),
            ..Default::default()
        },
    );

    let requests: Vec<_> = requests.try_iter().collect();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].mask_overlay, Some(0));
    assert_eq!(requests[1].mask_overlay, Some(1));
    assert!(
        preview.shown_mask_overlay.is_none(),
        "coverage from the older generation must disappear immediately"
    );
}

#[test]
fn stale_responses_are_ignored() {
    let ctx = Context::default();
    let (mut lp, _req_rx, resp_tx) = headless();
    lp.generation = 5;
    // A response for an old generation must not become the shown texture.
    let img = RenderedImage {
        width: 1,
        height: 1,
        rgba: vec![0, 0, 0, 255],
    };
    let hist = img.histogram(HISTOGRAM_BINS);
    resp_tx
        .send(Response {
            generation: 2,
            result: Ok(native::Frame::Whole((img, hist, 1, None, None), (1, 1))),
            render_ms: 1.0,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: DenoiseStatus::Off,
        })
        .unwrap();
    lp.poll(&ctx);
    assert!(
        lp.texture_for(ID, 1, Path::new("unused.raw")).is_none(),
        "stale generation is dropped"
    );
    assert!(lp.error().is_none());
}

#[test]
fn accepted_response_exposes_matching_scalar_mask_coverage() {
    let ctx = Context::default();
    let (mut preview, _requests, responses) = headless();
    let path = PathBuf::from("unused.raw");
    preview.generation = 1;
    preview.requested = Some(RequestKey {
        window: None,
        catalog: None,
        id: ID,
        version: 1,
        path: path.clone(),
        settings: DevelopSettings::default(),
        downsample: Some(1),
        sharpen_mask: false,
        mask_overlay: Some(2),
    });
    let image = RenderedImage {
        width: 2,
        height: 1,
        rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
    };
    let histogram = image.histogram(HISTOGRAM_BINS);
    responses
        .send(Response {
            generation: 1,
            result: Ok(native::Frame::Whole(
                (
                    image,
                    histogram,
                    1,
                    Some((
                        2,
                        RenderedMaskCoverage {
                            width: 2,
                            height: 1,
                            coverage: vec![0.25, 0.75],
                        },
                    )),
                    None,
                ),
                (2, 1),
            )),
            render_ms: 1.0,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: DenoiseStatus::Off,
        })
        .unwrap();

    preview.poll(&ctx);

    assert_eq!(
        preview
            .mask_coverage_for(ID, 1, &path, 2)
            .map(|coverage| coverage.coverage.as_slice()),
        Some([0.25, 0.75].as_slice())
    );
    assert!(preview.mask_coverage_for(ID, 1, &path, 1).is_none());
}

/// End-to-end worker behaviour on a real RAW: a burst of edits converges to
/// the newest generation, and that generation is delivered proxy-first then
/// refined to full resolution (issue #83's acceptance criteria).
#[test]
fn worker_delivers_proxy_then_full_and_converges_to_newest() {
    let Some(paths) = fixtures_or_skip(&["canon.CR2"]) else {
        return;
    };
    let path = paths[0].clone();
    let ctx = Context::default();
    let (req_tx, req_rx) = mpsc::channel::<Request>();
    let (resp_tx, resp_rx) = mpsc::channel::<Response>();
    let handle = thread::spawn(move || {
        worker_loop(
            req_rx,
            resp_tx,
            ctx,
            Arc::new(crate::denoise_job::DenoiseGate::default()),
        )
    });

    // Fire a burst, superseding (cancelling) each previous request.
    const LAST: u64 = 6;
    let mut prev: Option<Arc<AtomicBool>> = None;
    for gen in 1..=LAST {
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(c) = &prev {
            c.store(true, Ordering::Relaxed);
        }
        req_tx
            .send(Request {
                window: None,
                reuse_base: None,
                screen: None,
                catalog: None,
                generation: gen,
                id: ID,
                path: path.clone(),
                frame: 0,
                settings: edit(gen as f32 * 0.05),
                downsample: None,
                sharpen_mask: false,
                mask_overlay: None,
                cancel: cancel.clone(),
                retry_ai: false,
                download_ai: None,
                cancel_ai: false,
            })
            .unwrap();
        prev = Some(cancel);
    }

    // Collect responses for the newest generation until we see its full pass.
    let mut gen_last: Vec<usize> = Vec::new(); // longest side of each such image
    let mut max_gen = 0;
    loop {
        let resp = resp_rx
            .recv_timeout(Duration::from_secs(20))
            .expect("worker should respond");
        max_gen = max_gen.max(resp.generation);
        assert!(
            resp.render_ms >= 0.0,
            "every delivered response carries a real render duration"
        );
        if let Ok(native::Frame::Whole((img, _, _, _, _), _)) = &resp.result {
            if resp.generation == LAST {
                let longest = img.width.max(img.height);
                gen_last.push(longest);
                // The full pass (longest > proxy cap) is the last we need.
                if longest > PROXY_MAX_DIM {
                    break;
                }
            }
        }
    }
    drop(req_tx); // let the worker exit
    let _ = handle.join();

    assert_eq!(
        max_gen, LAST,
        "the burst converges to the newest generation"
    );
    assert!(
        gen_last.len() >= 2,
        "newest generation delivered in two passes, got {gen_last:?}"
    );
    assert!(
        gen_last[0] <= PROXY_MAX_DIM,
        "first pass is the low-res proxy, got {}",
        gen_last[0]
    );
    assert!(
        *gen_last.last().unwrap() > PROXY_MAX_DIM,
        "final pass refines to full resolution, got {}",
        gen_last.last().unwrap()
    );
}

#[test]
fn render_pass_returns_matching_mask_coverage_and_recovers_from_invalid_index() {
    let Some(paths) = fixtures_or_skip(&["canon.CR2"]) else {
        return;
    };
    let path = paths[0].clone();
    let renderer = CpuRenderer::default();
    let mut caches = Caches::default();
    caches.ensure_decoded(ID, &path).unwrap();
    let mask = rpe_core::Mask {
        name: None,
        components: vec![rpe_core::MaskComponent::new(
            rpe_core::MaskGeometry::Brush {
                strokes: vec![rpe_core::BrushStroke {
                    points: vec![rpe_core::StrokePoint {
                        pos: [0.5, 0.5],
                        pressure: 1.0,
                    }],
                    size: 0.2,
                    feather: 0.0,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: true,
                }],
            },
        )],
        adjustments: Default::default(),
        invert: false,
        opacity: 0.5,
    };
    let settings = DevelopSettings {
        masks: vec![mask],
        ..Default::default()
    };
    let request = |mask_overlay| Request {
        window: None,
        reuse_base: None,
        screen: None,
        catalog: None,
        generation: 1,
        id: ID,
        path: path.clone(),
        frame: 0,
        settings: settings.clone(),
        downsample: Some(16),
        sharpen_mask: false,
        mask_overlay,
        cancel: Arc::new(AtomicBool::new(false)),
        retry_ai: false,
        download_ai: None,
        cancel_ai: false,
    };

    let (image, _, _, overlay, _) = render_pass(&renderer, &mut caches, &request(Some(0)), 16)
        .unwrap()
        .unwrap();
    let (_, coverage) = overlay.expect("valid active mask returns coverage");
    assert_eq!(
        (coverage.width, coverage.height),
        (image.width, image.height)
    );
    assert!(
        coverage
            .coverage
            .iter()
            .copied()
            .any(|value| value > 0.0 && value <= 0.5),
        "effective scalar coverage includes the half-opacity painted mask"
    );

    let mut managed = request(Some(0));
    let profile =
        rpe_icc::Profile::from_bytes(&moxcms::ColorProfile::new_srgb().encode().unwrap()).unwrap();
    managed.screen =
        Some(rpe_icc::Transform::display(&profile, rpe_icc::Intent::RelativeColorimetric).unwrap());
    managed.settings.upgrade_process();
    managed.settings.masks[0].adjustments.noise = 45.;
    let (photo, _, _, overlay, display) = render_pass(&renderer, &mut caches, &managed, 16)
        .unwrap()
        .unwrap();
    assert!(overlay.is_some() && display.is_some());
    managed.mask_overlay = None;
    let (plain, _, _, _, screen) = render_pass(&renderer, &mut caches, &managed, 16)
        .unwrap()
        .unwrap();
    assert_eq!((photo, display), (plain, screen));

    let (_, _, _, overlay, _) = render_pass(&renderer, &mut caches, &request(Some(99)), 16)
        .unwrap()
        .unwrap();
    assert!(
        overlay.is_none(),
        "an invalid active mask drops only the overlay; the image still lands"
    );
}

#[test]
fn last_render_ms_is_last_write_wins_across_proxy_and_full() {
    let ctx = Context::default();
    let (mut lp, _req_rx, resp_tx) = headless();
    lp.generation = 1;

    let frame = || {
        let img = RenderedImage {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 0, 255],
        };
        let hist = img.histogram(HISTOGRAM_BINS);
        Ok(native::Frame::Whole((img, hist, 1, None, None), (1, 1)))
    };

    // Proxy pass lands first, then the full pass — both for the same
    // generation, as a real drag settling would deliver them.
    resp_tx
        .send(Response {
            generation: 1,
            result: frame(),
            render_ms: 5.0,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: DenoiseStatus::Off,
        })
        .unwrap();
    resp_tx
        .send(Response {
            generation: 1,
            result: frame(),
            render_ms: 40.0,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: DenoiseStatus::Off,
        })
        .unwrap();

    lp.poll(&ctx);

    assert_eq!(
        lp.last_render_ms(),
        Some(40.0),
        "when both passes drain in one poll, the later (full) pass's duration wins"
    );
}

#[test]
fn request_key_is_path_sensitive() {
    let settings = DevelopSettings::default();
    let old = RequestKey {
        window: None,
        catalog: None,
        id: 7,
        version: 1,
        path: PathBuf::from("/missing/old.arw"),
        settings: settings.clone(),
        downsample: Some(4),
        sharpen_mask: false,
        mask_overlay: None,
    };
    let new = RequestKey {
        window: None,
        catalog: None,
        id: 7,
        version: 1,
        path: PathBuf::from("/recovered/new.arw"),
        settings,
        downsample: Some(4),
        sharpen_mask: false,
        mask_overlay: None,
    };

    assert!(old != new);
}

#[test]
fn request_key_is_mask_overlay_sensitive() {
    let settings = DevelopSettings::default();
    let base = RequestKey {
        window: None,
        catalog: None,
        id: 7,
        version: 1,
        path: PathBuf::from("/photo.arw"),
        settings: settings.clone(),
        downsample: Some(4),
        sharpen_mask: false,
        mask_overlay: Some(0),
    };
    let changed = RequestKey {
        mask_overlay: Some(1),
        ..base.clone()
    };
    let hidden = RequestKey {
        mask_overlay: None,
        ..base
    };
    assert!(changed != hidden);
    assert!(changed.mask_overlay != Some(0));
}

/// Two Develop versions of the *same* asset+path must never alias one
/// cache entry (#276) — otherwise switching versions would flash the
/// previous version's stale preview/histogram until a fresh render lands.
#[test]
fn request_key_is_version_sensitive() {
    let settings = DevelopSettings::default();
    let path = PathBuf::from("/photos/shared.arw");
    let primary = RequestKey {
        window: None,
        catalog: None,
        id: 7,
        version: 1,
        path: path.clone(),
        settings: settings.clone(),
        downsample: Some(4),
        sharpen_mask: false,
        mask_overlay: None,
    };
    let alternative = RequestKey {
        window: None,
        catalog: None,
        id: 7,
        version: 2,
        path,
        settings,
        downsample: Some(4),
        sharpen_mask: false,
        mask_overlay: None,
    };

    assert!(
        primary != alternative,
        "distinct versions of one asset must not share a request key"
    );
}

/// `LivePreview::update`'s accessors (`texture_for`/`histogram`/`rgba_for`/
/// `full_size_for`) key on `(AssetId, DevelopVersionId, PathBuf)`, so a
/// finished render for one version must not be visible to a query for a
/// different version of the same asset+path, while decoded-RAW reuse
/// across versions is untouched (that cache stays `AssetId`-only; see
/// `Caches::decoded`).
#[test]
fn shown_render_does_not_leak_across_versions_of_the_same_asset() {
    let ctx = Context::default();
    let (mut lp, _req_rx, resp_tx) = headless();
    let path = Path::new("/photos/shared.arw");

    // Simulate a finished render for version 1.
    lp.generation = 1;
    lp.requested = Some(RequestKey {
        window: None,
        catalog: None,
        id: ID,
        version: 1,
        path: path.to_path_buf(),
        settings: DevelopSettings::default(),
        downsample: Some(4),
        sharpen_mask: false,
        mask_overlay: None,
    });
    let img = RenderedImage {
        width: 2,
        height: 2,
        rgba: vec![1, 2, 3, 255, 1, 2, 3, 255, 1, 2, 3, 255, 1, 2, 3, 255],
    };
    let hist = img.histogram(HISTOGRAM_BINS);
    resp_tx
        .send(Response {
            generation: 1,
            result: Ok(native::Frame::Whole((img, hist, 4, None, None), (8, 8))),
            render_ms: 1.0,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: DenoiseStatus::Off,
        })
        .unwrap();
    lp.poll(&ctx);

    assert!(
        lp.texture_for(ID, 1, path).is_some(),
        "version 1's own render is visible to a version-1 query"
    );
    assert!(
        lp.texture_for(ID, 2, path).is_none(),
        "version 1's render must not leak to a version-2 query for the same asset+path"
    );
    assert!(
        lp.histogram(ID, 2, path).is_none(),
        "histogram must not leak across versions either"
    );
    assert!(
        lp.rgba_for(ID, 2, path).is_none(),
        "rgba buffer must not leak across versions either"
    );
    assert!(
        lp.full_size_for(ID, 2, path).is_none(),
        "full-resolution size must not leak across versions either"
    );
}

#[test]
fn pending_uncrop_cannot_mislabel_an_already_cropped_refinement() {
    let ctx = Context::default();
    let (mut preview, _requests, responses) = headless();
    let path = Path::new("unused.raw");
    let crop = rpe_core::Crop {
        x: 0.25,
        y: 0.1,
        width: 0.4,
        height: 0.6,
        angle: 4.,
    };
    let settings = DevelopSettings {
        crop: Some(crop),
        ..Default::default()
    };
    preview.update(&ctx, ID, 1, path, &settings, PreviewOptions::default());
    let image = RenderedImage {
        width: 1,
        height: 1,
        rgba: vec![6, 7, 8, 255],
    };
    let hist = image.histogram(HISTOGRAM_BINS);
    responses
        .send(Response {
            generation: preview.generation,
            result: Ok(native::Frame::Whole((image, hist, 1, None, None), (1, 1))),
            render_ms: 1.,
            finished: true,
            status_only: false,
            short_white: None,
            denoise: DenoiseStatus::Off,
        })
        .unwrap();
    // Poll accepts the previous result, then the new full-frame request is issued.
    preview.update(
        &ctx,
        ID,
        1,
        path,
        &DevelopSettings::default(),
        PreviewOptions::default(),
    );
    let texture = preview.texture_for(ID, 1, path).unwrap();
    assert_eq!(preview.shown_crop_for(texture.id()), Some(crop));
    assert!(native::comparison_texture(&preview).is_none());
    assert_eq!(preview.shown_crop_for(egui::TextureId::User(92)), None);
    assert!(preview.is_rendering());
}

#[test]
fn neutral_picker_skips_gray_and_undoes_one_cast_correction() {
    use crate::smoke_helpers::{app_in_develop, primary_clicks};
    use crate::v2_develop::picker;
    use egui_kittest::{kittest::Queryable, Harness};
    use rpe_core::WhiteBalance;

    let (mut app, id) = app_in_develop();
    let original = WhiteBalance::Custom {
        temperature: 5500.,
        tint: 5.,
    };
    app.develop.working_mut().white_balance = original;
    app.commit_edit();
    let steps = app.develop.history.undo.len();
    let version = app.develop.working_version.unwrap();
    let path = app.asset(id).unwrap().path.clone();
    let mut h = Harness::new_ui_state(
        move |ui, app: &mut crate::RpeApp| {
            picker::button(ui, id);
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(120., 120.), egui::Sense::click());
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new("gallery current photo"), rect));
            picker::pick(app, ui.ctx(), &response);
        },
        app,
    );
    h.run();
    for (rgb, expected) in [
        ([128, 128, 128, 255], steps),
        ([155, 128, 100, 255], steps + 1),
    ] {
        let pixels = rgb.repeat(25);
        let texture = rgba_to_texture(&h.ctx, "picker", [5, 5], &pixels);
        let preview = h.state_mut().preview_state.preview_mut();
        preview.shown = Some((id, version, path.clone()));
        preview.texture = Some(texture);
        preview.shown_rgba = Some((5, 5, pixels));

        let status = h.state().status.clone();
        let button = h
            .get_by_label("Pick a neutral area in the photo")
            .rect()
            .center();
        primary_clicks(&mut h, button, 1);
        let photo = crate::ui_preview::photo_rect(&h.ctx).unwrap();
        primary_clicks(&mut h, photo.center(), 1);
        assert!(!picker::cancel(&h.ctx));
        if expected == steps {
            assert_eq!(h.state().status, status, "gray was rejected");
        }
        assert_eq!(h.state().develop.history.undo.len(), expected);
        assert_eq!(
            h.state().develop.working().white_balance == original,
            expected == steps
        );
    }
    h.state_mut().undo();
    assert_eq!(h.state().develop.working().white_balance, original);
}
