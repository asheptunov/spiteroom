//! Bounds on the Develop render lane under sustained work (#529). The worker is
//! either a channel the test reads itself or the real loop run on this thread.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, TryRecvError};

use super::recovery::newest;
use super::worker::worker_loop_cached;
use super::*;

fn request(generation: u64, id: AssetId, path: &Path, settings: DevelopSettings) -> Request {
    Request {
        ticket: None,
        window: None,
        reuse_base: None,
        screen: None,
        catalog: None,
        generation,
        id,
        version: 1,
        frame: 0,
        path: path.to_path_buf(),
        settings,
        downsample: None,
        sharpen_mask: false,
        mask_overlay: None,
        cancel: Arc::new(AtomicBool::new(false)),
        action: None,
    }
}

fn update(preview: &mut LivePreview, ctx: &Context, id: AssetId) {
    let path = PathBuf::from(format!("{id}.arw"));
    let settings = DevelopSettings::default();
    preview.update(ctx, id, 1, &path, &settings, PreviewOptions::default());
}

#[test]
fn a_stalled_worker_cannot_grow_the_request_queue() {
    let ctx = Context::default();
    let (tx, requests) = mpsc::sync_channel(REQUEST_DEPTH);
    let (_responses, rx) = mpsc::channel();
    let mut preview = LivePreview::default();
    preview.worker = Some(Worker { tx, rx });
    for id in 0..5_000 {
        update(&mut preview, &ctx, id);
    }
    assert_eq!(requests.try_iter().count(), REQUEST_DEPTH);
    // Once the worker catches up, the photo now on screen is still sent.
    update(&mut preview, &ctx, 4_999);
    let sent: Vec<Request> = requests.try_iter().collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].id, 4_999);
    assert!(!sent[0].cancel.load(Ordering::Relaxed));
}

#[test]
fn a_dead_worker_releases_the_render_instead_of_repainting_forever() {
    let ctx = Context::default();
    let (tx, requests) = mpsc::sync_channel(REQUEST_DEPTH);
    let (responses, rx) = mpsc::channel::<Response>();
    let mut preview = LivePreview::default();
    preview.worker = Some(Worker { tx, rx });
    update(&mut preview, &ctx, 1);
    assert!(preview.is_rendering());
    drop((requests, responses));
    preview.poll(&ctx);
    assert!(!preview.is_rendering());
    assert!(preview.error().is_some());
    assert!(preview.worker.is_none(), "the next edit starts a new one");
}

#[test]
fn queued_requests_decode_only_the_newest() {
    let (tx, rx) = mpsc::channel();
    let (results, responses) = mpsc::channel();
    for generation in 1..=1_000 {
        let path = PathBuf::from(format!("missing-{generation}.arw"));
        let id = generation as AssetId;
        let settings = DevelopSettings::default();
        tx.send(request(generation, id, &path, settings)).unwrap();
    }
    drop(tx);
    worker_loop_cached(rx, results, Context::default(), Default::default());
    // One decode attempt, so one failure, for the newest request.
    assert_eq!(responses.recv().unwrap().generation, 1_000);
    assert!(matches!(
        responses.try_recv(),
        Err(TryRecvError::Disconnected)
    ));
}

#[test]
fn coalescing_keeps_a_denoise_cancel_or_retry() {
    let (tx, rx) = mpsc::channel();
    let path = Path::new("a.arw");
    let send = |generation| request(generation, 1, path, Default::default());
    let mut cancel = send(1);
    cancel.action = Some(DenoiseAction::Cancel);
    tx.send(send(2)).unwrap();
    let merged = newest(cancel, &rx);
    assert!(merged.generation == 2 && merged.action == Some(DenoiseAction::Cancel));

    // A later Retry wins over the earlier Cancel.
    let mut retry = send(3);
    retry.action = Some(DenoiseAction::Retry(None));
    tx.send(retry).unwrap();
    let merged = newest(merged, &rx);
    assert_eq!(merged.action, Some(DenoiseAction::Retry(None)));
}

#[test]
fn alternating_two_edited_raws_with_mask_strokes_keeps_one_raw_and_two_heads() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("a.dng"), dir.path().join("b.dng")];
    for path in &paths {
        std::fs::write(path, rpe_core::test_support::dcp_pair().0).unwrap();
    }
    let mut caches = Caches::default();
    let mut settings = DevelopSettings {
        exposure: 0.5,
        ..Default::default()
    };
    for step in 0..60_u64 {
        let id = (step % 2) as AssetId;
        let path = &paths[id as usize];
        settings.masks.push(rpe_core::Mask::from_geometry(
            rpe_core::MaskGeometry::Linear {
                start: [0.0, 0.0],
                end: [1.0, step as f32 / 60.0],
            },
        ));
        caches.ensure_decoded(id, path, 0).unwrap();
        let raw = caches.decoded.as_ref().unwrap().2.clone();
        let renderer = rpe_catalog::dcp::renderer_for(None, &raw, path, &settings).unwrap();
        let req = request(step, id, path, settings.clone());
        for scale in [2, 1, 2] {
            render_pass(&renderer, &mut caches, &req, scale)
                .expect("not cancelled")
                .expect("renders");
            assert!(caches.heads.len() <= 2);
            assert!(caches.heads.iter().all(|(owner, _, _)| *owner == id));
        }
        // Two owners: this test's clone and the single cache slot.
        assert_eq!(Arc::strong_count(&raw), 2);
        if settings.masks.len() > 8 {
            settings.masks.remove(0);
        }
    }
}

#[test]
fn pending_and_queued_actions_only_follow_edits_of_the_same_source() {
    use crate::denoise_job::Download;
    let ctx = Context::default();
    let (mut app, id) = crate::smoke_helpers::app_in_develop();
    let asset = app.asset(id).unwrap();
    let mut first = request(1, id, &asset.path, Default::default());
    first.frame = asset.frame_index;
    first.catalog = app.session.catalog.path().map(Path::to_owned);
    first.version = app.develop.working_version.unwrap();
    for action in [
        DenoiseAction::Cancel,
        DenoiseAction::Retry(None),
        DenoiseAction::Retry(Some(Download::Model)),
        DenoiseAction::Retry(Some(Download::Acceleration)),
    ] {
        for change in 0..6 {
            let (preview, requests, _responses) = tests::headless();
            *app.preview_state.preview_mut() = preview;
            queue_denoise(&mut app, action);
            let preview = app.preview_state.preview_mut();
            // Keep the button click pending through a full queue.
            for _ in 0..REQUEST_DEPTH {
                assert!(preview
                    .worker
                    .as_ref()
                    .unwrap()
                    .tx
                    .try_send(first.clone())
                    .is_ok());
            }
            let update = |p: &mut LivePreview, r: &Request| {
                p.update(
                    &ctx,
                    r.id,
                    r.version,
                    &r.path,
                    &r.settings,
                    PreviewOptions {
                        frame: r.frame,
                        catalog: r.catalog.as_deref(),
                        ..Default::default()
                    },
                )
            };
            update(preview, &first);
            assert!(preview.status.pending.is_some());
            assert_eq!(requests.try_iter().count(), REQUEST_DEPTH);
            let mut next = first.clone();
            next.generation += 1;
            next.settings.color_nr = 65.;
            match change {
                0 => {}
                1 => next.id += 1, // another asset from the same roll
                2 => next.frame += 1,
                3 => next.version += 1,
                4 => next.catalog = Some(PathBuf::from("other.db")),
                _ => next.path = PathBuf::from("other.arw"),
            }
            let expected = (change == 0).then_some(action);
            update(preview, &next);
            assert_eq!(requests.try_recv().unwrap().action, expected);
            assert!(preview.status.pending.is_none());

            // Independently exercise the worker path with an already queued click.
            let mut old = first.clone();
            old.action = Some(action);
            let (tx, rx) = mpsc::channel();
            tx.send(next).unwrap();
            assert_eq!(newest(old, &rx).action, expected);
        }
    }
}

#[test]
fn switching_versions_catalogs_and_frames_invalidates_pending_ai_state() {
    let mut cache = denoise_tests::caches(64, true);
    let mut req = denoise_tests::request(Default::default());
    cache.select(&req).unwrap();
    cache.ai.cancel();
    req.settings.color_nr = 65.;
    cache.select(&req).unwrap();
    assert_eq!(cache.ai.status, DenoiseStatus::Canceled);
    req.version += 1;
    cache.select(&req).unwrap();
    assert_eq!(cache.ai.status, DenoiseStatus::Off);
    cache.ai.cancel();
    req.catalog = Some(PathBuf::from("other.db"));
    cache.select(&req).unwrap();
    assert_eq!(cache.ai.status, DenoiseStatus::Off);
    cache.ai.cancel();
    // This synthetic file only exists as the cached frame. Retrying a
    // missing frame must not return the previously decoded frame.
    req.frame = 1;
    for _ in 0..2 {
        assert!(cache.select(&req).is_err());
        assert_eq!(cache.frame, 0);
        assert_eq!(cache.ai.status, DenoiseStatus::Off);
    }
}
