//! Off-thread import: the expensive stage (per-file hash + probe) runs on a
//! worker thread via [`rpe_catalog::probe_files`], streaming each finished
//! file to one serial writer. On disk it owns a second connection opened
//! before probing, so drawing the next frame does not wait for each commit.
//! In-memory catalogs keep the time-sliced fallback.
//!
//! Like [`crate::export::Exporter`] this holds at most one in-flight job, but
//! an import is a long batch rather than a one-shot: it reports `done / total`
//! progress and takes a cooperative [`cancel`](Importer::cancel) that stops
//! between files, keeping everything already imported.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use egui::Context;
use rpe_catalog::{AssetId, Catalog, ImportId, ImportReport, LeftBehind, ProbePlan, ProbedFile};

/// Most probed files folded into the catalog per frame. Each is a catalog write
/// on the UI thread, so an unbounded drain stalls browsing while probes keep
/// arriving.
const MAX_PER_PUMP: usize = 64;
/// Leave the rest of the frame for the preview and gallery. An individual
/// catalog insert may still run longer, so always finish the file in hand.
const PUMP_BUDGET: Duration = Duration::from_millis(4);

/// The result of a finished import, surfaced once via [`Importer::pump`].
pub enum ImportOutcome {
    /// Ran to the end (`cancelled: false`) or was stopped early by the user
    /// (`true`); either way `report` covers everything that actually landed.
    Done {
        report: ImportReport,
        cancelled: bool,
    },
    /// A catalog write failed and the import was abandoned; `report` covers
    /// what had already landed. Files copied but not catalogued are removed.
    Failed { error: String, report: ImportReport },
}

/// What one [`Importer::pump`] call did this frame.
#[derive(Default)]
pub struct ImportPump {
    pub sources: Vec<(PathBuf, Vec<AssetId>)>,
    /// Frames were inserted — the caller should refresh its asset snapshot.
    pub catalog_changed: bool,
    /// Ids of the assets inserted this frame, in insertion order. Lets the
    /// caller merge just the new rows into its snapshot instead of reloading
    /// the whole catalog every frame (#159).
    pub newly_imported: Vec<AssetId>,
    /// The import finished this frame (surfaced exactly once).
    pub finished: Option<ImportOutcome>,
}

#[path = "import_writer.rs"]
mod writer;

/// Drives a single in-flight background import.
#[derive(Default)]
pub struct Importer {
    in_flight: Option<Job>,
    writer: Option<writer::Writer>,
}

struct Job {
    rx: Receiver<ProbedFile>,
    cancel: Arc<AtomicBool>,
    /// Files handed to the worker.
    total: usize,
    /// Files folded into the catalog so far.
    done: usize,
    /// Running report, grown file by file as probes land.
    report: ImportReport,
    /// The import event this run recorded, if any (see
    /// [`rpe_catalog::Catalog::begin_import`]).
    import_id: Option<ImportId>,
    /// Files the run wrote and could not take back.
    left_behind: LeftBehind,
    /// A catalog write failed. The worker is winding down, and its results are
    /// dropped so that their files are removed before the outcome is reported.
    failed: Option<String>,
}

impl Importer {
    /// Whether an import is currently running.
    pub fn is_busy(&self) -> bool {
        self.in_flight.is_some() || self.writer.is_some()
    }

    /// `(done, total)` files of the running import, if any.
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.in_flight
            .as_ref()
            .map(|j| (j.done, j.total))
            .or_else(|| self.writer.as_ref().map(|w| (w.done, w.total)))
    }

    /// Ask the running import to stop. Cooperative: the worker finishes the
    /// files it already started, then the import completes as cancelled —
    /// everything inserted so far stays in the catalog.
    pub fn cancel(&self) {
        if let Some(writer) = &self.writer {
            writer.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(job) = &self.in_flight {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Spawn a background import of `paths` (a scan's checked subset, already
    /// path-deduped by [`rpe_catalog::split_new_paths`] — `already_catalogued`
    /// is that pre-flight's skip count, carried into the final report). The
    /// [`ProbePlan`] carries the run's options (and, for Copy mode, the hash
    /// snapshot), so the probe workers need no catalog. `import_id` (from
    /// [`rpe_catalog::Catalog::begin_import`], called by the caller before
    /// `start`) stamps every asset this run inserts. A no-op if one is
    /// already running — callers gate on [`is_busy`].
    ///
    /// [`is_busy`]: Importer::is_busy
    pub fn start(
        &mut self,
        ctx: &Context,
        paths: Vec<PathBuf>,
        plan: ProbePlan,
        already_catalogued: usize,
        import_id: Option<ImportId>,
        writer: Option<Catalog>,
    ) {
        if self.is_busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.in_flight = Some(Job {
            rx,
            cancel: cancel.clone(),
            total: paths.len(),
            done: 0,
            report: ImportReport {
                skipped_duplicates: already_catalogued,
                import_id,
                ..ImportReport::default()
            },
            import_id,
            left_behind: plan.left_behind(),
            failed: None,
        });
        if let Some(catalog) = writer {
            self.offload(catalog);
        }
        let ctx = ctx.clone();
        thread::spawn(move || {
            rpe_catalog::probe_files(&paths, &plan, &cancel, &|file| {
                let _ = tx.send(file);
                ctx.request_repaint(); // wake the UI to fold this file in
            });
            // tx drops last; pump() sees Disconnected and finishes the import. By
            // then the plan has let go of files that nothing uses.
            drop(plan);
            drop(tx);
            ctx.request_repaint();
        });
    }

    fn offload(&mut self, catalog: Catalog) {
        let job = self.in_flight.take().expect("a pending import");
        self.writer = Some(writer::Writer::spawn(job, catalog));
    }

    /// Fold a time-limited batch of completed probes into the catalog. The
    /// remaining files stay queued for a later frame. The outcome is returned
    /// once after the worker closes and the queue is drained.
    pub fn pump(&mut self, catalog: &Catalog) -> ImportPump {
        if let Some(writer) = &mut self.writer {
            let update = writer.collect();
            if update.finished.is_some() {
                self.writer = None;
            }
            return update;
        }
        let started = Instant::now();
        self.pump_until(catalog, || started.elapsed() >= PUMP_BUDGET)
    }

    fn pump_until(
        &mut self,
        catalog: &Catalog,
        mut budget_spent: impl FnMut() -> bool,
    ) -> ImportPump {
        let mut pump = ImportPump::default();
        let Some(job) = self.in_flight.as_mut() else {
            return pump;
        };
        // A backlog carries over: the app repaints while an import is busy.
        for processed in 0..MAX_PER_PUMP {
            if processed > 0 && budget_spent() {
                break;
            }
            match job.rx.try_recv() {
                Ok(file) => job.apply(catalog, file, &mut pump),
                Err(TryRecvError::Empty) => return pump, // worker still probing
                Err(TryRecvError::Disconnected) => {
                    pump.finished = Some(self.in_flight.take().expect("an active import").finish());
                    return pump;
                }
            }
        }
        pump
    }
}

impl Job {
    fn apply(&mut self, catalog: &Catalog, file: ProbedFile, pump: &mut ImportPump) {
        if self.failed.is_some() {
            return;
        }
        self.done += 1;
        let before = self.report.imported.len();
        let source = file.path.clone();
        if let Err(e) = rpe_catalog::insert_probed(catalog, file, self.import_id, &mut self.report)
        {
            self.cancel.store(true, Ordering::Relaxed);
            self.failed = Some(e.to_string());
            return;
        }
        let new = &self.report.imported[before..];
        if !new.is_empty() {
            pump.sources.push((source, new.to_vec()));
        }
        pump.catalog_changed |= !new.is_empty();
        pump.newly_imported.extend_from_slice(new);
    }
    fn finish(mut self) -> ImportOutcome {
        self.report.not_started = self.total - self.done;
        self.report.left_behind = self.left_behind.take();
        let report = self.report;
        match self.failed {
            Some(error) => ImportOutcome::Failed { error, report },
            None => ImportOutcome::Done {
                report,
                cancelled: self.cancel.load(Ordering::Relaxed),
            },
        }
    }
}

/// An Importer with a hand-driven worker end, so tests control exactly when
/// files arrive and when the stream ends — no timing races. The sender is the
/// "worker": send probed files through it, drop it to end the stream.
#[cfg(test)]
pub fn hand_driven(total: usize) -> (Importer, mpsc::Sender<ProbedFile>, Arc<AtomicBool>) {
    hand_driven_with_import(total, None)
}

/// Like [`hand_driven`], but with an explicit `import_id` so tests can assert
/// it gets stamped onto inserted assets.
#[cfg(test)]
pub fn hand_driven_with_import(
    total: usize,
    import_id: Option<ImportId>,
) -> (Importer, mpsc::Sender<ProbedFile>, Arc<AtomicBool>) {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let importer = Importer {
        writer: None,
        in_flight: Some(Job {
            rx,
            cancel: cancel.clone(),
            total,
            done: 0,
            report: ImportReport {
                import_id,
                ..ImportReport::default()
            },
            import_id,
            left_behind: LeftBehind::default(),
            failed: None,
        }),
    };
    (importer, tx, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backlog_of_probes_is_folded_in_over_several_frames() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open_in_memory().unwrap();
        let total = 2 * MAX_PER_PUMP + 1;
        let (mut importer, tx, _) = hand_driven(total);
        for n in 0..total {
            tx.send(probed_garbage(dir.path(), &format!("{n}.arw")))
                .unwrap();
        }
        drop(tx);
        for folded in [MAX_PER_PUMP, 2 * MAX_PER_PUMP] {
            assert!(importer.pump_until(&catalog, || false).finished.is_none());
            assert_eq!(importer.progress(), Some((folded, total)));
        }
        assert!(importer.pump_until(&catalog, || false).finished.is_some());
    }

    #[test]
    fn a_spent_frame_budget_defers_remaining_catalog_writes() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Catalog::open_in_memory().unwrap();
        let (mut importer, tx, _) = hand_driven(2);
        let paths: Vec<_> = (0..2)
            .map(|n| {
                let path = dir.path().join(format!("{n}.dng"));
                let bytes = rpe_core::test_support::mosaic_dng(64, 64, &[2048 + n; 4096]);
                std::fs::write(&path, bytes).unwrap();
                path
            })
            .collect();
        let plan = ProbePlan::add(rpe_catalog::RollPolicy::Unpack);
        rpe_catalog::probe_files(&paths, &plan, &AtomicBool::new(false), &|file| {
            tx.send(file).unwrap();
        });
        drop(tx);

        assert!(importer.pump_until(&catalog, || true).finished.is_none());
        assert_eq!(importer.progress(), Some((1, 2)));
        assert_eq!(catalog.count().unwrap(), 1);
        assert!(importer.pump_until(&catalog, || false).finished.is_some());
        assert_eq!(importer.progress(), None);
        assert_eq!(catalog.count().unwrap(), 2);
    }

    /// Probe one real (garbage) file synchronously into a `ProbedFile`.
    fn probed_garbage(dir: &std::path::Path, name: &str) -> ProbedFile {
        let path = dir.join(name);
        std::fs::write(&path, b"garbage").unwrap();
        let out = std::sync::Mutex::new(Vec::new());
        let plan = ProbePlan::add(rpe_catalog::RollPolicy::Unpack);
        rpe_catalog::probe_files(&[path], &plan, &AtomicBool::new(false), &|f| {
            out.lock().unwrap().push(f)
        });
        out.into_inner().unwrap().remove(0)
    }

    /// Probe one real RAW (so it actually inserts, unlike `probed_garbage`)
    /// into a `ProbedFile`, or `None` if the sample fixtures aren't present.
    fn probed_real_sample() -> Option<ProbedFile> {
        let path = rpe_core::test_support::fixtures_or_skip(&["canon.CR2"])?.remove(0);
        let out = std::sync::Mutex::new(Vec::new());
        let plan = ProbePlan::add(rpe_catalog::RollPolicy::Unpack);
        rpe_catalog::probe_files(&[path], &plan, &AtomicBool::new(false), &|f| {
            out.lock().unwrap().push(f)
        });
        Some(out.into_inner().unwrap().remove(0))
    }

    #[test]
    fn pump_stamps_the_jobs_import_id_onto_inserted_assets() {
        let Some(file) = probed_real_sample() else {
            return;
        };
        let cat = Catalog::open_in_memory().unwrap();
        let import_id = cat.begin_import(None).unwrap();
        let (mut importer, tx, _cancel) = hand_driven_with_import(1, Some(import_id));

        tx.send(file).unwrap();
        importer.pump(&cat);
        drop(tx);
        let pump = importer.pump(&cat);
        let Some(ImportOutcome::Done { report, .. }) = pump.finished else {
            panic!("expected a Done outcome");
        };
        assert_eq!(report.import_id, Some(import_id));
        assert_eq!(
            report.imported_count(),
            1,
            "the real sample decodes and inserts"
        );
        let asset = cat.get(report.imported[0]).unwrap().unwrap();
        assert_eq!(asset.import_id, Some(import_id));
    }

    #[test]
    fn pump_folds_files_in_and_finishes_once_the_stream_ends() {
        let tmp = tempfile::tempdir().unwrap();
        let cat = Catalog::open_in_memory().unwrap();
        let (mut importer, tx, _cancel) = hand_driven(2);

        // Nothing queued yet: pump is a quiet no-op and the job stays busy.
        let pump = importer.pump(&cat);
        assert!(pump.finished.is_none() && !pump.catalog_changed);
        assert_eq!(importer.progress(), Some((0, 2)));

        // One probed (garbage → failed) file lands.
        tx.send(probed_garbage(tmp.path(), "a.arw")).unwrap();
        let pump = importer.pump(&cat);
        assert!(pump.finished.is_none(), "stream still open");
        assert_eq!(importer.progress(), Some((1, 2)));

        // Second file + stream end: the outcome surfaces exactly once.
        tx.send(probed_garbage(tmp.path(), "b.arw")).unwrap();
        drop(tx);
        let pump = importer.pump(&cat);
        match pump.finished {
            Some(ImportOutcome::Done { report, cancelled }) => {
                assert!(!cancelled);
                assert_eq!(report.failed.len(), 2, "both garbage files reported");
            }
            _ => panic!("expected a Done outcome"),
        }
        assert!(!importer.is_busy());
    }

    #[test]
    fn cancel_finishes_as_cancelled_and_keeps_what_landed() {
        let tmp = tempfile::tempdir().unwrap();
        let cat = Catalog::open_in_memory().unwrap();
        let (mut importer, tx, cancel) = hand_driven(10);

        tx.send(probed_garbage(tmp.path(), "a.arw")).unwrap();
        importer.pump(&cat);

        importer.cancel();
        assert!(cancel.load(Ordering::Relaxed), "worker sees the flag");
        drop(tx); // the cancelled worker ends its stream early

        match importer.pump(&cat).finished {
            Some(ImportOutcome::Done { report, cancelled }) => {
                assert!(cancelled);
                assert_eq!(report.failed.len(), 1, "the file that landed stays");
            }
            _ => panic!("expected a cancelled Done outcome"),
        }
    }
}

#[cfg(test)]
#[path = "import_frame_tests.rs"]
mod frame_tests;
