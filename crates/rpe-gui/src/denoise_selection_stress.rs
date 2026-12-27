//! Opt-in measurement for a local set. No catalog changes or persistent exports.
//! rpe-gui --measure-denoise-selection A.ARW B.ARW C.ARW D.ARW
use crate::{
    denoise_job::DenoiseGate,
    denoise_queue::{Owner, Queue},
    export::{ExportJob, Exporter},
};
use std::{
    path::PathBuf,
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};

pub(crate) fn run() {
    let photos: Vec<_> = std::env::args_os().skip(2).map(PathBuf::from).collect();
    assert!(photos.len() >= 4 && photos.iter().all(|p| p.is_file()));
    let catalog = std::env::var_os("RPE_MEASURE_CATALOG").map(PathBuf::from);
    let expected = if std::env::var_os("RPE_MEASURE_REOPEN").is_some() {
        0
    } else {
        photos.len()
    };
    let gate = Arc::new(DenoiseGate::default());
    let queue = Queue::default();
    let tmp = tempfile::tempdir().unwrap();
    let mut settings = rpe_core::DevelopSettings::default();
    settings.upgrade_process();
    rpe_core::develop::set_ai_denoise(&mut settings, true);
    let start = Instant::now();
    let mut jobs = vec![];
    for (i, path) in photos.iter().enumerate() {
        let owner = Owner {
            id: i as i64 + 1,
            version: i as i64 + 1,
            path: path.clone(),
            frame: 0,
            catalog: catalog.clone(),
        };
        gate.plates.select(queue.session(), path, 0);
        queue
            .submit(owner.clone(), &settings, gate.clone(), None)
            .expect("install AI Denoise first");
        if i == 0 {
            queue.submit(owner, &settings, gate.clone(), None).unwrap();
        }
        settings.ai_denoise.set_amount(25. + i as f32);
        jobs.push(ExportJob {
            src: path.clone(),
            catalog: catalog.clone(),
            dest: tmp.path().join(format!("{i}.jpg")),
            settings: settings.clone(),
            ..Default::default()
        });
    }
    let mut last = None;
    while let Some((job, _)) = queue.current() {
        if last != Some(job.owner().id) {
            last = Some(job.owner().id);
            println!(
                "photo={} elapsed={:.3}",
                job.owner().id,
                start.elapsed().as_secs_f64()
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let count = || gate.runs.load(Ordering::Relaxed);
    println!(
        "queue_seconds={:.3} runs={} warning={:?}",
        start.elapsed().as_secs_f64(),
        count(),
        queue.session().take_warning()
    );
    assert_eq!(count(), expected);
    let export = Instant::now();
    let mut worker = Exporter::default();
    worker.start(
        &egui::Context::default(),
        jobs,
        rpe_core::ExportFormat::Jpeg { quality: 94 },
        None,
        gate.clone(),
    );
    let outcome = loop {
        if let Some(outcome) = worker.poll() {
            break outcome;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    println!(
        "export_seconds={:.3} runs={} {}",
        export.elapsed().as_secs_f64(),
        count(),
        outcome.summary()
    );
    assert_eq!(outcome.exported.len(), photos.len());
    use sha2::{Digest, Sha256};
    for i in 0..photos.len() {
        println!(
            "jpeg {i} {:x}",
            Sha256::digest(std::fs::read(tmp.path().join(format!("{i}.jpg"))).unwrap())
        );
    }
    assert_eq!(count(), expected);
}
