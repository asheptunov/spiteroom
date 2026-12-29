use super::*;
use std::sync::mpsc;
use std::time::Duration;

fn owner(id: i64, dir: &Path) -> Owner {
    let path = dir.join(format!("{id}.dng"));
    if !path.exists() {
        std::fs::write(&path, b"raw").unwrap();
    }
    Owner {
        id,
        version: id + 10,
        path,
        frame: 0,
        catalog: None,
    }
}

fn result(dir: &Path) -> Output {
    Ok((
        AiPlate::new(1, 1, vec![[42; 3]]).unwrap(),
        rpe_ai::denoise_store::stamp(dir),
    ))
}

fn edit() -> DevelopSettings {
    let mut edit = DevelopSettings::default();
    rpe_core::develop::set_ai_denoise(&mut edit, true);
    edit
}

const START: Option<Option<Download>> = Some(Some(Download::Model));

#[test]
fn denoise_queue_keeps_a_while_b_and_c_wait_then_reuses_a_on_return() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let queue = Queue::default();
    let (events, rx) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let mut edit = edit();
    let a = queue
        .enqueue(owner(1, path), &edit, path, START, move |t, dir| {
            events.send(t.owner().id).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            result(dir)
        })
        .unwrap();
    let next = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(next(), 1);
    let submit = |id, edit: &DevelopSettings, retry| {
        queue
            .enqueue(owner(id, path), edit, path, retry, |_, _| {
                panic!("second runner")
            })
            .unwrap()
    };
    let b = submit(2, &edit, START);
    let _c = submit(3, &edit, START);
    edit.ai_denoise.set_amount(75.);
    assert!(Arc::ptr_eq(&a.0, &submit(1, &edit, None).0));
    assert_eq!(queue.current().unwrap().1, 2);
    release.send(()).unwrap();
    assert_eq!(next(), 2);
    let again = submit(1, &edit, None);
    assert!(Arc::ptr_eq(&a.0, &again.0));
    assert_eq!(again.status(), DenoiseStatus::Applied);
    let mut legacy = edit.clone();
    legacy.ai_denoise.input_version = rpe_core::V2Minor::V2_0;
    assert!(queue
        .enqueue(owner(1, path), &legacy, path, None, |_, _| unreachable!())
        .is_none());
    assert_eq!(
        again.snapshot(stamp(&a.owner().path)).1.unwrap().rgb[0],
        [42; 3]
    );
    assert!(!queue.cancel_current(&a), "an old button cannot cancel B");
    assert!(!b.canceled());
    release.send(()).unwrap();
    assert_eq!(next(), 3);
    release.send(()).unwrap();
    assert!(rx.recv_timeout(Duration::from_secs(10)).is_err());
    assert!(queue.current().is_none());
}

#[test]
fn denoise_queue_disable_remove_catalog_switch_and_exit_cancel_without_publishing() {
    for reason in ["off", "removed", "switch", "exit", "button"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let queue = Queue::default();
        let (release, wait) = mpsc::channel();
        let (done, rx) = mpsc::channel::<()>();
        let a = queue
            .enqueue(owner(1, path), &edit(), path, START, move |_, dir| {
                let _ = &done;
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                result(dir)
            })
            .unwrap();
        let b = queue
            .enqueue(owner(2, path), &edit(), path, START, |_, _| unreachable!())
            .unwrap();
        match reason {
            "off" => {
                assert!(queue
                    .submit(
                        a.owner().clone(),
                        &DevelopSettings::default(),
                        Default::default(),
                        None
                    )
                    .is_none());
            }
            "removed" => queue.retain(|o| o.id != 1),
            "button" => assert!(queue.cancel_current(&a)),
            "switch" | "exit" => drop(queue),
            _ => unreachable!(),
        }
        assert!(a.canceled(), "{reason}");
        assert_eq!(b.canceled(), matches!(reason, "switch" | "exit"));
        b.cancel();
        release.send(()).unwrap();
        drop(release);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
        assert_eq!(a.status(), DenoiseStatus::Canceled);
        assert!(a.0.result.lock().unwrap().plate.is_none());
    }
}

#[test]
fn denoise_queue_reports_a_background_failure_and_continues() {
    let tmp = tempfile::tempdir().unwrap();
    let queue = Queue::default();
    let (done, rx) = mpsc::channel::<()>();
    let (resume, wait) = mpsc::channel();
    let first = queue
        .enqueue(
            owner(1, tmp.path()),
            &edit(),
            tmp.path(),
            START,
            move |t, dir| {
                let _ = &done;
                if t.owner().id == 1 {
                    wait.recv_timeout(Duration::from_secs(15)).unwrap();
                    Err(DenoiseFailure::new("Missing original.", "Retry", true))
                } else {
                    result(dir)
                }
            },
        )
        .unwrap();
    let second = queue
        .enqueue(
            owner(2, tmp.path()),
            &edit(),
            tmp.path(),
            START,
            |_, _| unreachable!(),
        )
        .unwrap();
    resume.send(()).unwrap();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(15)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    assert!(matches!(first.status(), DenoiseStatus::Unavailable(_)));
    assert_eq!(second.status(), DenoiseStatus::Applied);
    assert_eq!(
        queue.take_warning().unwrap(),
        "AI Denoise failed for 1.dng. Missing original."
    );
    assert!(queue.take_warning().is_none());
}

#[test]
fn denoise_queue_cancel_from_either_interface_edits_only_the_displayed_job() {
    use crate::smoke_helpers::app_with_photos;
    use egui_kittest::{kittest::Queryable, Harness};
    for gallery in [false, true] {
        let (mut app, ids) = app_with_photos(2);
        let id = ids[1];
        let version = app.session.catalog.active_develop_version(id).unwrap().id;
        let mut enabled = edit();
        enabled.exposure = 0.7;
        app.session
            .catalog
            .commit_develop(version, &enabled, crate::DevelopAction::Auto)
            .unwrap();
        app.reload_assets();
        let original = app.develop.working().clone();
        let owner = Owner {
            id,
            version,
            path: app.asset(id).unwrap().path.clone(),
            frame: 0,
            catalog: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let (resume, wait) = mpsc::channel();
        let ticket = crate::develop_preview::background(app.preview_state.preview())
            .unwrap()
            .enqueue(owner, &enabled, dir.path(), START, move |_, dir| {
                let _ = wait.recv_timeout(Duration::from_secs(15));
                result(dir)
            })
            .unwrap();
        ticket.0.result.lock().unwrap().status = DenoiseStatus::Processing {
            completed: 1,
            total: 4,
            provider: "test".into(),
        };
        let mut h = Harness::new_ui_state(
            |ui, app: &mut crate::RpeApp| {
                let Some((job, waiting)) = crate::ui_denoise_queue::current(app) else {
                    return;
                };
                crate::ui_denoise_queue::show(app, ui, &job, waiting);
            },
            app,
        );
        crate::v2::enable(&h.ctx, gallery);
        h.set_size(egui::vec2(430., 260.));
        h.run();
        h.get_by_label("Denoising 1.arw");
        let button = h.get_by_label("Cancel denoise");
        if gallery {
            button.focus();
            h.run();
            h.key_press(egui::Key::Enter);
        } else {
            button.click();
        }
        h.run();
        assert!(ticket.canceled());
        assert_eq!(h.state().develop.working(), &original);
        let saved = h
            .state()
            .session
            .catalog
            .active_develop_version(id)
            .unwrap()
            .develop;
        assert!(!saved.ai_denoise.enabled);
        assert_eq!(saved.exposure, 0.7);
        resume.send(()).unwrap();
    }
}

#[test]
fn denoise_queue_real_model_publishes_two_matching_results_for_export() {
    let Some(dir) = std::env::var_os("RPE_DENOISE_MODELS_DIR").map(PathBuf::from) else {
        assert!(std::env::var_os("RPE_DENOISE_REQUIRE_MODEL").is_none());
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let queue = Queue::default();
    let gate = Arc::new(DenoiseGate::default());
    let first = owner(1, tmp.path());
    let second = owner(2, tmp.path());
    let (raw, _) = rpe_core::test_support::dcp_pair();
    for photo in [&first, &second] {
        std::fs::write(&photo.path, &raw).unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let (go, hold) = mpsc::channel();
    let shared = gate.clone();
    queue
        .enqueue(first.clone(), &edit(), &dir, None, move |ticket, dir| {
            if ticket.owner().id == 1 {
                hold.recv_timeout(Duration::from_secs(15)).unwrap();
            }
            tx.send(ticket.owner().id).unwrap();
            runner::run(ticket, &shared, dir)
        })
        .unwrap();
    let subscribe = |photo: Owner| {
        queue
            .enqueue(photo, &edit(), &dir, None, |_, _| {
                panic!("unexpected inference")
            })
            .unwrap()
    };
    subscribe(second.clone());
    go.send(()).unwrap();
    for id in [1, 2] {
        assert_eq!(rx.recv_timeout(Duration::from_secs(300)).unwrap(), id);
    }
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(300)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    for photo in [first, second] {
        let job = subscribe(photo.clone());
        let (status, plate, _) = job.snapshot(stamp(&photo.path));
        assert_eq!(status, DenoiseStatus::Applied);
        let input = crate::denoise_reuse::Input {
            catalog: None,
            frame: 0,
            stamp: stamp(&photo.path).unwrap(),
            path: photo.path,
            lens: false,
            detail: edit().ai_denoise.detailed_input(),
        };
        let export = gate.plates.find(&input, &dir, (32, 16)).unwrap();
        assert!(Arc::ptr_eq(&plate.unwrap().rgb, &export.rgb));
    }
}
