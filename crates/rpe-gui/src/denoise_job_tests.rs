use super::*;
fn cache() -> (DenoiseCache, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let cache = DenoiseCache {
        dir: dir.path().into(),
        ..Default::default()
    };
    (cache, dir)
}
fn pending(cache: &mut DenoiseCache) -> mpsc::Sender<Message> {
    let (tx, rx) = mpsc::channel();
    cache.job = Some(Job {
        rx,
        cancel: Arc::new(AtomicBool::new(false)),
        obsolete: false,
    });
    cache.status = DenoiseStatus::Processing {
        completed: 1,
        total: 9,
        provider: "test".into(),
    };
    tx
}
#[test]
fn missing_model_requires_explicit_download_and_cancel_stays_canceled() {
    let (mut cache, _dir) = cache();
    cache.state_for(true);
    assert_eq!(cache.status, DenoiseStatus::NeedsDownload);
    assert!(!cache.needs_head());
    cache.cancel();
    cache.state_for(true);
    assert_eq!(cache.status, DenoiseStatus::Canceled);
    cache.retry(None);
    assert_eq!(cache.status, DenoiseStatus::NeedsDownload);
    cache.retry(Some(crate::denoise_job::Download::Model));
    assert!(cache.needs_head());
    cache.cancel();
    cache.state_for(false);
    assert_eq!(cache.status, DenoiseStatus::Off);
    cache.state_for(true);
    assert_eq!(cache.status, DenoiseStatus::NeedsDownload);
    assert!(!cache.needs_head());
}
#[test]
fn edits_reuse_inference_but_disable_rejects_its_late_result() {
    let (mut cache, _dir) = cache();
    let tx = pending(&mut cache);
    for _ in 0..10 {
        cache.state_for(true);
    }
    assert!(!cache.job.as_ref().unwrap().cancel.load(Ordering::Relaxed));
    cache.state_for(false);
    assert!(cache.job.as_ref().unwrap().cancel.load(Ordering::Relaxed));
    tx.send(Message::Done(Ok(AiPlate::new(1, 1, vec![[1; 3]]).unwrap())))
        .unwrap();
    cache.poll();
    assert!(cache.plate.is_none());
    assert_eq!(cache.status, DenoiseStatus::Off);
}
#[test]
fn progress_is_applied_and_canceled_work_never_overwrites_new_photo() {
    let (mut cache, _dir) = cache();
    let tx = pending(&mut cache);
    tx.send(Message::Phase(DenoiseStatus::Processing {
        completed: 4,
        total: 9,
        provider: "test".into(),
    }))
    .unwrap();
    assert!(cache.poll());
    assert!(matches!(
        cache.status,
        DenoiseStatus::Processing { completed: 4, .. }
    ));
    cache.reset();
    cache.state_for(true);
    tx.send(Message::Done(Ok(AiPlate::new(1, 1, vec![[1; 3]]).unwrap())))
        .unwrap();
    cache.poll();
    assert!(cache.plate.is_none());
    assert_eq!(cache.status, DenoiseStatus::NeedsDownload);
}
#[test]
fn success_is_cached_and_worker_failure_is_visible_without_auto_retry() {
    let (mut cache, _dir) = cache();
    let tx = pending(&mut cache);
    tx.send(Message::Done(Ok(AiPlate::new(1, 1, vec![[1; 3]]).unwrap())))
        .unwrap();
    assert!(cache.poll());
    assert_eq!(cache.status, DenoiseStatus::Applied);
    cache.state_for(true);
    assert_eq!(cache.status, DenoiseStatus::Applied);
    assert!(!cache.needs_head());
    let cached = cache.plate.clone().unwrap();
    cache.state_for(false);
    cache.retry(None);
    assert_eq!(cache.status, DenoiseStatus::Applied);
    assert!(Arc::ptr_eq(&cached.rgb, &cache.plate.as_ref().unwrap().rgb));
    cache.reset();
    drop(pending(&mut cache));
    assert!(cache.poll());
    assert!(matches!(cache.status, DenoiseStatus::Unavailable(_)));
    cache.state_for(true);
    assert!(!cache.needs_head());
}

#[test]
fn shared_native_permit_waits_without_allocating_another_photo_and_releases_on_drop() {
    let (mut first, _first_dir) = cache();
    let (mut second, _second_dir) = cache();
    second.gate = first.gate.clone();
    first.retry(Some(crate::denoise_job::Download::Model));
    second.retry(Some(crate::denoise_job::Download::Model));
    assert!(first.needs_head() && second.needs_head());
    first.gate.store(true, Ordering::Release);
    let permit = Permit(first.gate.clone());
    assert!(!first.needs_head() && !second.needs_head());
    first.cancel();
    assert!(
        !second.needs_head(),
        "cancel must wait for the native call to return"
    );
    drop(permit);
    assert!(second.needs_head());
    assert_eq!(first.status, DenoiseStatus::Canceled);
}
#[test]
fn lens_correction_changes_discard_misaligned_plates() {
    let plate = || Message::Done(Ok(AiPlate::new(1, 1, vec![[1; 3]]).unwrap()));
    let (mut cache, _dir) = cache();
    cache.match_input(true, false);
    let tx = pending(&mut cache);
    cache.match_input(true, false);
    tx.send(plate()).unwrap();
    assert!(cache.poll());
    cache.match_input(true, false);
    assert!(cache.plate.is_some());
    cache.match_input(true, true);
    assert!(cache.plate.is_none());
    cache.match_input(true, false);
    let tx = pending(&mut cache);
    tx.send(plate()).unwrap();
    assert!(cache.poll());
    // Undoing an upgrade to V2 turns the correction off again.
    cache.match_input(false, false);
    assert!(cache.plate.is_none());

    // A job started before the change must not deliver its old pixels.
    let tx = pending(&mut cache);
    cache.match_input(true, false);
    assert!(cache.job.as_ref().unwrap().cancel.load(Ordering::Relaxed));
    tx.send(plate()).unwrap();
    cache.poll();
    assert!(cache.plate.is_none());

    // Changing the edit is not a request to resume canceled work.
    cache.cancel();
    cache.match_input(false, false);
    assert_eq!(cache.status, DenoiseStatus::Canceled);
}
#[test]
fn returning_to_a_denoised_photo_reuses_its_result_and_unfinished_work_is_dropped() {
    let source = |id| Source {
        id,
        path: format!("{id}.arw").into(),
        frame: 0,
        stamp: (1, None),
    };
    let (mut cache, _dir) = cache();
    let tx = pending(&mut cache);
    tx.send(Message::Done(Ok(AiPlate::new(1, 1, vec![[7; 3]]).unwrap())))
        .unwrap();
    assert!(cache.poll());

    cache.leave(Some(&source(1)));
    cache.enter(Some(&source(2)));
    assert!(cache.plate.is_none(), "one photo's result on another");
    let tx = pending(&mut cache);

    cache.leave(Some(&source(2)));
    cache.enter(Some(&source(1)));
    cache.match_input(false, false);
    cache.state_for(true);
    assert_eq!(cache.status, DenoiseStatus::Applied);
    assert_eq!(cache.plate.as_ref().unwrap().rgb[0], [7; 3]);
    tx.send(Message::Done(Ok(AiPlate::new(1, 1, vec![[9; 3]]).unwrap())))
        .unwrap();
    cache.poll();
    assert_eq!(cache.plate.as_ref().unwrap().rgb[0], [7; 3]);

    // Lens correction moves pixels, so the kept result no longer fits.
    cache.leave(Some(&source(1)));
    cache.enter(Some(&source(1)));
    cache.match_input(true, false);
    assert!(cache.plate.is_none());

    // So does a different model.
    cache.plate = AiPlate::new(1, 1, vec![[7; 3]]);
    cache.model_stamp = vec![(1, None)];
    cache.leave(Some(&source(1)));
    cache.enter(Some(&source(1)));
    cache.state_for(true);
    assert!(cache.plate.is_none());
}
