//! A disk catalog's serial insert stage. Every transaction (including any
//! SQLite checkpoint on commit) finishes before we publish its ids to the UI.
//! The connection is bound by the caller before the probes start.
use super::*;

const BATCH: usize = 8;

pub(super) struct Writer {
    rx: Receiver<(usize, ImportPump)>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) done: usize,
    pub(super) total: usize,
}

impl Writer {
    pub(super) fn spawn(mut job: Job, catalog: Catalog) -> Self {
        let (tx, rx) = mpsc::sync_channel(BATCH);
        let writer = Self {
            rx,
            cancel: job.cancel.clone(),
            done: 0,
            total: job.total,
        };
        thread::spawn(move || {
            while let Ok(file) = job.rx.recv() {
                let mut update = ImportPump::default();
                job.apply(&catalog, file, &mut update);
                if tx.send((job.done, update)).is_err() {
                    job.cancel.store(true, Ordering::Relaxed);
                    return;
                }
            }
            let done = job.done;
            let outcome = job.finish();
            drop(catalog);
            let _ = tx.send((
                done,
                ImportPump {
                    finished: Some(outcome),
                    ..Default::default()
                },
            ));
        });
        writer
    }

    pub(super) fn collect(&mut self) -> ImportPump {
        let mut result = ImportPump::default();
        // Only the snapshot reads happen on this thread. Bound them even when
        // another batch becomes available while draining the first.
        for _ in 0..BATCH {
            match self.rx.try_recv() {
                Ok((done, update)) => {
                    self.done = done;
                    result.catalog_changed |= update.catalog_changed;
                    result.newly_imported.extend(update.newly_imported);
                    result.sources.extend(update.sources);
                    if update.finished.is_some() {
                        result.finished = update.finished;
                        // Cancel is still available until the UI receives this
                        // message. A late click must suppress Move and naming.
                        if let Some(ImportOutcome::Done { cancelled, .. }) = &mut result.finished {
                            *cancelled |= self.cancel.load(Ordering::Relaxed);
                        }
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.cancel.store(true, Ordering::Relaxed);
                    result.finished = Some(ImportOutcome::Failed {
                        error: "The import worker stopped unexpectedly. Check the library before retrying.".into(),
                        report: ImportReport::default(),
                    });
                    break;
                }
            }
        }
        result
    }
}

#[test]
fn cancel_after_worker_finish_still_suppresses_followup_actions() {
    let (tx, rx) = mpsc::sync_channel(1);
    let mut writer = Writer {
        rx,
        cancel: Arc::default(),
        done: 0,
        total: 1,
    };
    let outcome = ImportOutcome::Done {
        report: ImportReport::default(),
        cancelled: false,
    };
    tx.send((
        1,
        ImportPump {
            finished: Some(outcome),
            ..Default::default()
        },
    ))
    .unwrap();
    writer.cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        writer.collect().finished,
        Some(ImportOutcome::Done {
            cancelled: true,
            ..
        })
    ));
}
