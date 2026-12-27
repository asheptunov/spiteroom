use super::*;
use std::{fs, path::Path, sync::atomic::Ordering, time::Duration};

use rpe_core::decode;

const JPEG: ExportFormat = ExportFormat::Jpeg { quality: 94 };

fn job(dir: &Path, name: &str, amount: f32) -> ExportJob {
    let src = dir.join(format!("{name}.dng"));
    fs::write(&src, rpe_core::test_support::dcp_pair().0).unwrap();
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.luma_nr = 100.;
    settings.color_nr = 100.;
    settings.ai_denoise.enabled = true;
    settings.ai_denoise.amount = amount;
    ExportJob {
        src,
        dest: dir.join(format!("{name}.jpg")),
        catalog: None,
        settings,
        ..Default::default()
    }
}

/// Reference the CLI's one-shot path separately from the GUI's split render.
fn expected(job: &ExportJob, plate: Option<AiPlate>) -> Vec<u8> {
    let raw = decode(&job.src).unwrap();
    let mut settings = job.settings.clone();
    settings.ai_denoise.enabled = plate.is_some();
    let renderer =
        rpe_catalog::dcp::renderer_for(job.catalog.as_deref(), &raw, &job.src, &settings).unwrap();
    let out = renderer
        .render_with_ai_plate(&raw, &settings, &RenderParams::full(), plate)
        .unwrap();
    export::encode(&out.image, JPEG).unwrap()
}

/// Only a hang should reach this. A worker that dies ends the wait at once, and
/// one real inference can take minutes while other builds use the machine.
const HANG: Duration = Duration::from_secs(1800);

fn wait(exporter: &mut Exporter) -> ExportOutcome {
    let rx = exporter.in_flight.as_ref().unwrap();
    loop {
        if let ExportMsg::Finished(result) = rx.recv_timeout(HANG).unwrap() {
            return result;
        }
    }
}

#[test]
fn worker_uses_each_amount_with_dcp_and_preserves_manual_nr_at_zero_or_off() {
    let dir = tempfile::tempdir().unwrap();
    let mut full = job(dir.path(), "full", 100.);
    let profile = dir.path().join("source.dcp");
    fs::write(&profile, rpe_core::test_support::dcp_pair().1).unwrap();
    let db = dir.path().join("catalog.rpedb");
    let raw = decode(&full.src).unwrap();
    let input = rpe_core::raw::dcp_input(&full.src, &raw.metadata).unwrap();
    rpe_catalog::dcp::ProfileStore::for_catalog(&db)
        .bind(&mut full.settings, &input, &profile)
        .unwrap();
    full.catalog = Some(db);
    let half = job(dir.path(), "half", 50.);
    let zero = job(dir.path(), "zero", 0.);
    let mut off = job(dir.path(), "off", 75.);
    off.settings.ai_denoise.enabled = false;
    let jobs = vec![full, half, zero, off];
    let (tx, rx) = mpsc::channel();
    let mut worker = Exporter::default();
    worker.start_with_plate(
        &Context::default(),
        jobs.clone(),
        JPEG,
        None,
        move |head, _, _| {
            assert_eq!((head.width, head.height), (32, 16));
            let plate = AiPlate::new(32, 16, vec![[2000; 3]; 32 * 16]).unwrap();
            tx.send(plate.clone()).unwrap();
            Ok(plate)
        },
    );
    let result = wait(&mut worker);
    assert!(result.failed.is_empty(), "{:?}", result.failed);
    assert_eq!(result.exported.len(), 4);
    let plates: Vec<_> = rx.into_iter().collect();
    assert_eq!(plates.len(), 2, "skip inference at zero or off");
    for (i, job) in jobs.iter().enumerate() {
        let output = fs::read(&job.dest).unwrap();
        assert_eq!(output, expected(job, plates.get(i).cloned()));
        if i < 2 {
            assert_ne!(output, expected(job, None));
            let mut without_manual = job.clone();
            without_manual.settings.color_nr = 0.;
            without_manual.settings.luma_nr = 0.;
            assert_eq!(output, expected(&without_manual, plates.get(i).cloned()));
        }
    }
}

#[test]
fn missing_model_reports_the_source_preserves_existing_file_and_continues_batch() {
    let dir = tempfile::tempdir().unwrap();
    let ai = job(dir.path(), "failed", 60.);
    let manual = job(dir.path(), "manual", 0.);
    fs::write(&ai.dest, b"prior jpeg").unwrap();
    let models = dir.path().join("missing");
    let gate = Arc::new(denoise_job::DenoiseGate::default());
    let worker_gate = gate.clone();
    let mut worker = Exporter::default();
    worker.start_with_plate(
        &Context::default(),
        vec![ai.clone(), manual.clone()],
        JPEG,
        None,
        move |head, metadata, request| {
            denoise_job::export_plate(&worker_gate, &models, head, metadata, request)
        },
    );
    let result = wait(&mut worker);
    assert_eq!(result.exported, vec![manual.dest.clone()]);
    assert_eq!(result.failed.len(), 1);
    assert_eq!(result.failed[0].0, ai.src);
    assert!(result.summary().contains("failed.dng"));
    assert!(result.summary().contains("denoise model"));
    assert_eq!(fs::read(ai.dest).unwrap(), b"prior jpeg");
    assert_eq!(fs::read(&manual.dest).unwrap(), expected(&manual, None));
    assert!(!gate.load(Ordering::Acquire));
}

#[test]
fn mismatched_plate_stops_before_encoding() {
    let dir = tempfile::tempdir().unwrap();
    let ai = job(dir.path(), "wrong_size", 100.);
    let phases = std::cell::RefCell::new(Vec::new());
    let result = run_export(
        &ai,
        JPEG,
        None,
        |p| phases.borrow_mut().push(p),
        |_, _, _| Ok(AiPlate::new(1, 1, vec![[0; 3]]).unwrap()),
    );
    assert!(result.unwrap_err().contains("size"));
    assert_eq!(
        phases.into_inner(),
        [ExportPhase::Decoding, ExportPhase::Rendering]
    );
    assert!(!ai.dest.exists());
}

#[test]
fn verified_model_export_matches_render_with_the_generated_plate() {
    let Some(models) = std::env::var_os("RPE_DENOISE_MODELS_DIR") else {
        assert!(std::env::var_os("RPE_DENOISE_REQUIRE_MODEL").is_none());
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let ai = job(dir.path(), "real", 100.);
    let gate = Arc::new(denoise_job::DenoiseGate::default());
    let (idle, second) = (
        gate.clone(),
        rpe_ai::denoise_store::verified(Path::new(&models)),
    );
    let (tx, rx) = mpsc::channel();
    let mut worker = Exporter::default();
    worker.start_with_plate(
        &Context::default(),
        vec![ai.clone()],
        JPEG,
        None,
        move |head, metadata, request| {
            let plate =
                denoise_job::export_plate(&gate, Path::new(&models), head, metadata, request)?;
            tx.send(plate.clone()).unwrap();
            Ok(plate)
        },
    );
    let result = wait(&mut worker);
    assert!(result.failed.is_empty(), "{:?}", result.failed);
    let output = fs::read(&ai.dest).unwrap();
    assert_eq!(output, expected(&ai, Some(rx.recv().unwrap())));
    assert_ne!(output, expected(&ai, None));

    // Race export against an in-flight preview. Even before the UI polls,
    // the completed pixels should be available to the waiting exporter.
    let model_dir = second.as_ref().unwrap().parent().unwrap();
    let mut preview = denoise_job::DenoiseCache::in_dir(model_dir.into());
    preview.gate = idle.clone();
    let mut again = ai.clone();
    again.dest = dir.path().join("again.jpg");
    let reused = run_export(
        &again,
        JPEG,
        None,
        |_| {},
        |head, metadata, request| {
            preview.begin(head, metadata, request.photo.clone());
            let plate = denoise_job::export_plate(&idle, model_dir, head, metadata, request)?;
            preview.poll();
            assert!(Arc::ptr_eq(
                &plate.rgb,
                &preview.plate.as_ref().unwrap().rgb
            ));
            Ok(plate)
        },
    )
    .unwrap();
    assert_eq!(fs::read(reused).unwrap(), output);
    drop(preview);

    // The exporter's model is now idle but still loaded. It must make way for another.
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(120));
        stop.store(true, Ordering::Relaxed);
    });
    rpe_ai::denoise::Model::load_cancellable(&second.unwrap(), false, true, cancel)
        .expect("an idle model gives up the graphics card");
    drop(idle);
}

#[test]
fn closing_during_a_run_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let job = job(dir.path(), "abandoned", 100.);
    let dest = job.dest.clone();
    let (entered_tx, entered) = mpsc::channel();
    let (release, held) = mpsc::channel::<()>();
    let mut worker = Exporter::default();
    worker.start_with_plate(
        &Context::default(),
        vec![job],
        JPEG,
        None,
        move |_, _, _| {
            entered_tx.send(()).unwrap();
            held.recv().unwrap();
            Ok(AiPlate::new(32, 16, vec![[2000; 3]; 32 * 16]).unwrap())
        },
    );
    entered.recv().unwrap();
    drop(worker);
    release.send(()).unwrap();
    // Disconnects when the worker thread has finished.
    assert!(entered.recv().is_err());
    assert!(!dest.exists());
}

#[test]
fn denoise_batch_exports_evicted_results_at_different_amounts_without_a_model() {
    let tmp = tempfile::tempdir().unwrap();
    let models = tmp.path().join("empty");
    let gate = Arc::new(denoise_job::DenoiseGate::default());
    let queue = crate::denoise_queue::Queue::default();
    let mut jobs = Vec::new();
    let mut expected_bytes = Vec::new();
    for i in 1..=4 {
        let ai = job(tmp.path(), &format!("batch{i}"), i as f32 * 20.);
        let m = fs::metadata(&ai.src).unwrap();
        let input = crate::denoise_reuse::Input {
            catalog: None,
            path: ai.src.clone(),
            frame: 0,
            stamp: (m.len(), m.modified().ok()),
            lens: false,
            detail: ai.settings.ai_denoise.detailed_input(),
        };
        gate.plates.select(queue.session(), &ai.src, 0);
        let plate = AiPlate::new(32, 16, vec![[i * 6000; 3]; 512]).unwrap();
        gate.plates.publish(
            input,
            models.clone(),
            rpe_ai::denoise_store::stamp(&models),
            &plate,
        );
        expected_bytes.push(expected(&ai, Some(plate)));
        jobs.push(ai);
    }
    let mut worker = Exporter::default();
    worker.start_with_plate(
        &Context::default(),
        jobs,
        JPEG,
        None,
        move |head, meta, request| denoise_job::export_plate(&gate, &models, head, meta, request),
    );
    let outcome = wait(&mut worker);
    assert_eq!(outcome.exported.len(), 4, "{:?}", outcome.failed);
    for (file, bytes) in outcome.exported.iter().zip(expected_bytes) {
        assert_eq!(fs::read(file).unwrap(), bytes);
    }
}

/// One small RAW in a batch is skipped with a reason; the rest still export.
#[test]
fn a_small_raw_is_not_exported_and_the_batch_continues() {
    let dir = tempfile::tempdir().unwrap();
    let small = job(dir.path(), "small", 0.);
    let good = job(dir.path(), "good", 0.);
    fs::write(&small.src, rpe_core::test_support::linear_dng()).unwrap();
    fs::write(&small.dest, b"prior jpeg").unwrap();
    let mut worker = Exporter::default();
    worker.start_with_plate(
        &Context::default(),
        vec![small.clone(), good.clone()],
        JPEG,
        None,
        |_, _, _| unreachable!("no AI denoise in this batch"),
    );
    let result = wait(&mut worker);
    assert_eq!(result.exported, vec![good.dest]);
    assert_eq!(result.failed[0].0, small.src);
    let summary = result.summary();
    assert!(summary.contains("small.dng"), "{summary}");
    assert!(summary.contains("preview only"), "{summary}");
    assert_eq!(fs::read(small.dest).unwrap(), b"prior jpeg");
}

#[test]
fn export_reuses_the_live_preview_at_each_amount_without_a_model() {
    let dir = tempfile::tempdir().unwrap();
    let mut ai = job(dir.path(), "reuse", 100.);
    let models = dir.path().join("empty");
    let gate = Arc::new(denoise_job::DenoiseGate::default());
    let plate = AiPlate::new(32, 16, vec![[2000; 3]; 512]).unwrap();
    let m = fs::metadata(&ai.src).unwrap();
    let input = crate::denoise_reuse::Input {
        catalog: None,
        path: ai.src.clone(),
        frame: 0,
        stamp: (m.len(), m.modified().ok()),
        lens: false,
        detail: ai.settings.ai_denoise.detailed_input(),
    };
    gate.plates.publish(
        input,
        models.clone(),
        rpe_ai::denoise_store::stamp(&models),
        &plate,
    );
    let write = |job: &ExportJob| {
        run_export(
            job,
            JPEG,
            None,
            |_| {},
            |head, meta, request| denoise_job::export_plate(&gate, &models, head, meta, request),
        )
    };
    for amount in [50., 100.] {
        ai.settings.ai_denoise.amount = amount;
        ai.dest = dir.path().join(format!("{amount}.jpg"));
        let actual = fs::read(write(&ai).unwrap()).unwrap();
        assert_eq!(actual, expected(&ai, Some(plate.clone())));
    }
    drop(plate);
    assert!(write(&ai).unwrap_err().contains("denoise model"));
}

#[test]
fn abandoned_export_stops_while_waiting_for_inference() {
    let dir = tempfile::tempdir().unwrap();
    let ai = job(dir.path(), "cancel", 50.);
    let gate = Arc::new(denoise_job::DenoiseGate::default());
    gate.store(true, Ordering::Release);
    let result = run_export(
        &ai,
        JPEG,
        None,
        |_| {},
        |head, meta, request| {
            request.cancel.store(true, Ordering::Release);
            denoise_job::export_plate(&gate, dir.path(), head, meta, request)
        },
    );
    assert!(result.unwrap_err().contains("cancelled"));
    assert!(!ai.dest.exists());
}

#[test]
fn export_progress_names_the_file_and_cancel_stops_only_the_remaining_batch() {
    use denoise_preview::DenoiseStatus;
    let dir = tempfile::tempdir().unwrap();
    let done = job(dir.path(), "first", 0.);
    let ai = job(dir.path(), "robin", 30.);
    let last = job(dir.path(), "last", 0.);
    let (tick, next) = mpsc::channel();
    let (resume, step) = mpsc::channel();
    let mut worker = Exporter::default();
    worker.start_with_plate(
        &Context::default(),
        vec![done.clone(), ai.clone(), last.clone()],
        JPEG,
        None,
        move |_, _, request| {
            for status in [
                DenoiseStatus::Pending,
                DenoiseStatus::Loading,
                DenoiseStatus::Processing {
                    completed: 1,
                    total: 4,
                    provider: "test".into(),
                },
                DenoiseStatus::Processing {
                    completed: 3,
                    total: 4,
                    provider: "test".into(),
                },
            ] {
                (request.progress)(status);
                tick.send(()).unwrap();
                step.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            assert!(request.cancel.load(Ordering::Acquire));
            // Even an inference finishing concurrently with Cancel cannot publish the file.
            Ok(AiPlate::new(32, 16, vec![[2000; 3]; 512]).unwrap())
        },
    );
    for (label, percent) in [
        ("Waiting to denoise", 38),
        ("Loading AI Denoise for", 38),
        ("Denoising", 43),
        ("Denoising", 53),
    ] {
        next.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(worker.poll().is_none());
        let text = worker.phase_label().unwrap();
        assert!(
            text.starts_with(&format!("2/3 — {label} robin.dng")),
            "{text}"
        );
        assert_eq!(worker.progress(), Some((percent, 100)));
        assert!(worker.can_cancel());
        if percent == 53 {
            assert!(text.contains("3/4 tiles"));
            worker.cancel();
            assert!(!worker.can_cancel());
            assert_eq!(worker.phase_label().unwrap(), "Canceling export");
        }
        resume.send(()).unwrap();
    }
    let result = wait(&mut worker);
    assert!(result.canceled && result.failed.is_empty());
    assert_eq!(result.exported, vec![done.dest]);
    assert_eq!(result.summary(), "Export canceled. 1 exported, 0 failed.");
    assert!(!ai.dest.exists() && !last.dest.exists());
}
