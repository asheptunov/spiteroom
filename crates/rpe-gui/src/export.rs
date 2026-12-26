//! Off-thread image export: renders the active RAW at **full resolution**
//! through the real pipeline, encodes it (JPEG today), and writes it to disk —
//! all on a worker thread so a multi-second export of a 50MP file never freezes
//! the UI.
//!
//! Unlike [`crate::develop_preview`], which coalesces a stream of edits, an
//! export is a discrete one-shot: [`Exporter`] holds at most one in-flight job
//! and the export overlay (File → Export) gates its button on
//! [`Exporter::is_busy`].
//!
//! The worker reports which [`ExportPhase`] it's in as it goes, so the shared
//! task strip (#60) shows *determinate* progress — "Exporting — Rendering",
//! a bar advancing decode → render → encode → write — instead of a bare
//! spinner. Progress is phase-granular (there's no sub-render % without an
//! engine progress hook, deliberately left out to avoid churning the
//! actively-calibrated render path).

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;

use crate::ui_export_profile::Output;
use egui::Context;
use rpe_core::{
    export, raw::decode_editable, AiPlate, DevelopSettings, ExportFormat, ImageMetadata,
    RenderParams, WorkingImage,
};

use crate::{denoise_job, denoise_preview, export_publish};

/// A stage of the export pipeline, reported by the worker as it starts each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExportPhase {
    Decoding,
    Rendering,
    Encoding,
    Writing,
}

impl ExportPhase {
    /// Short verb shown after "Exporting — " in the task strip.
    pub fn label(self) -> &'static str {
        match self {
            ExportPhase::Decoding => "Decoding",
            ExportPhase::Rendering => "Rendering",
            ExportPhase::Encoding => "Encoding",
            ExportPhase::Writing => "Writing",
        }
    }

    /// Cumulative percent (0..=100) at which this phase *begins*, weighted by
    /// the rough share of wall-clock each takes on a large RAW — the full-res
    /// render dominates, so the bar dwells there. `progress()` reports this, so
    /// a determinate bar advances at each phase boundary.
    pub fn percent_at_start(self) -> usize {
        match self {
            ExportPhase::Decoding => 0,
            ExportPhase::Rendering => 15,
            ExportPhase::Encoding => 85,
            ExportPhase::Writing => 97,
        }
    }
}

/// One image to export: its source RAW and frame, the develop settings to apply,
/// and the full destination path to write.
#[derive(Clone, Default)]
pub struct ExportJob {
    pub catalog: Option<PathBuf>,
    pub src: PathBuf,
    /// Which frame of a roll file; 0 for every other RAW.
    pub frame: u32,
    pub settings: DevelopSettings,
    pub dest: PathBuf,
    /// The user agreed to replace `dest`. Otherwise an existing file is kept
    /// and the export takes the next free name.
    pub replace: bool,
    /// Catalogued originals that no export may write over.
    pub(crate) originals: Arc<export_publish::Originals>,
    /// Set when the run is abandoned; nothing more is written.
    pub cancel: Arc<AtomicBool>,
}

/// The result of a finished export run (one or many images), surfaced once via
/// [`Exporter::poll`].
#[derive(Default)]
pub struct ExportOutcome {
    /// Files written successfully, in the order they were exported.
    pub exported: Vec<PathBuf>,
    /// `(source, reason)` for each image that failed — the rest still export.
    pub failed: Vec<(PathBuf, String)>,
}

impl ExportOutcome {
    /// A user-facing one-line summary for the status bar.
    pub fn summary(&self) -> String {
        match (self.exported.as_slice(), self.failed.as_slice()) {
            ([one], []) => format!("exported {}", one.display()),
            (ok, []) => format!("exported {} image(s)", ok.len()),
            (ok, [(src, reason), rest @ ..]) => {
                let name = src.file_name().unwrap_or_default().to_string_lossy();
                let failure = if name.is_empty() {
                    format!("Export failed. {reason}")
                } else {
                    format!("Could not export {name}. {reason}")
                };
                if ok.is_empty() && rest.is_empty() {
                    failure
                } else {
                    format!(
                        "Exported {}, {} failed. {failure}",
                        ok.len(),
                        rest.len() + 1
                    )
                }
            }
        }
    }
}

/// Where the run is: `done` images finished of `total`, plus the phase of the
/// one in flight.
#[derive(Clone, Copy)]
pub(crate) struct Progress {
    done: usize,
    total: usize,
    phase: ExportPhase,
}

/// A message from the export worker: progress ticks, then one final outcome.
pub(crate) enum ExportMsg {
    Progress(Progress),
    Finished(ExportOutcome),
}

/// Drives an in-flight full-resolution export of one or many images off the UI
/// thread, one image at a time (each is CPU-heavy, so serial keeps the UI and
/// other work responsive).
#[derive(Default)]
pub struct Exporter {
    in_flight: Option<Receiver<ExportMsg>>,
    /// The last progress the worker reported, for the determinate task strip.
    progress: Option<Progress>,
    cancel: Arc<AtomicBool>,
}

#[cfg(test)]
impl Exporter {
    /// Block until the running export finishes.
    pub(crate) fn wait_for_test(&mut self) -> ExportOutcome {
        let rx = self.in_flight.as_ref().expect("an export is running");
        loop {
            if let ExportMsg::Finished(outcome) = rx.recv().expect("the worker answers") {
                self.in_flight = None;
                return outcome;
            }
        }
    }
}

/// Closing the app or catalog abandons the run before its next write.
impl Drop for Exporter {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Exporter {
    /// Whether an export is currently running.
    pub fn is_busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// `(done, total)` for a determinate bar, or `None` when idle. `total` is
    /// 100, so `done` reads as an overall percent across all images: each
    /// completed image is a full slice, and the in-flight one advances by its
    /// current [`ExportPhase`]'s weight within its own slice.
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.progress.map(|p| {
            let per = 100.0 / p.total as f32;
            let pct = per * (p.done as f32 + p.phase.percent_at_start() as f32 / 100.0);
            (pct.round() as usize, 100)
        })
    }

    /// The task-strip label, e.g. `"Rendering"` for one image or `"2/5 —
    /// Rendering"` for a batch; `None` when idle.
    pub fn phase_label(&self) -> Option<String> {
        self.progress.map(|p| {
            let phase = p.phase.label();
            if p.total > 1 {
                format!("{}/{} — {phase}", p.done + 1, p.total)
            } else {
                phase.to_string()
            }
        })
    }

    /// Spawn a worker that exports every job in `jobs` (with `format`) in order.
    /// A no-op if one is already running — the caller gates on [`is_busy`].
    pub fn start(
        &mut self,
        ctx: &Context,
        jobs: Vec<ExportJob>,
        format: ExportFormat,
        profile: Option<Output>,
        gate: Arc<denoise_job::DenoiseGate>,
    ) {
        let models = crate::app_paths::denoise_models_dir();
        self.start_with_plate(ctx, jobs, format, profile, move |head, meta, input| {
            denoise_job::export_plate(&gate, &models, head, meta, input)
        });
    }

    fn start_with_plate(
        &mut self,
        ctx: &Context,
        jobs: Vec<ExportJob>,
        format: ExportFormat,
        profile: Option<Output>,
        infer: impl Fn(&WorkingImage, &ImageMetadata, denoise_job::ExportInput) -> Result<AiPlate, String>
            + Send
            + 'static,
    ) {
        if self.in_flight.is_some() || jobs.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.cancel = Arc::default();
        let cancel = self.cancel.clone();
        thread::spawn(move || {
            let total = jobs.len();
            let mut outcome = ExportOutcome::default();
            for (done, mut job) in jobs.into_iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                job.cancel = cancel.clone();
                // Report each phase as it starts; `request_repaint` wakes the UI
                // so `poll` picks the transition up promptly.
                let report = |phase: ExportPhase| {
                    let _ = tx.send(ExportMsg::Progress(Progress { done, total, phase }));
                    ctx.request_repaint();
                };
                match run_export(&job, format, profile.as_ref(), report, &infer) {
                    Ok(written) => outcome.exported.push(written),
                    Err(e) => outcome.failed.push((job.src, e)),
                }
            }
            let _ = tx.send(ExportMsg::Finished(outcome));
            ctx.request_repaint();
        });
        self.in_flight = Some(rx);
        self.progress = None;
    }

    /// Drain worker messages: absorb progress ticks and return the outcome
    /// exactly once, the frame the run finishes; `None` while it's still running
    /// or when idle.
    pub fn poll(&mut self) -> Option<ExportOutcome> {
        loop {
            let recv = self.in_flight.as_ref()?.try_recv();
            match recv {
                Ok(ExportMsg::Progress(p)) => self.progress = Some(p),
                Ok(ExportMsg::Finished(outcome)) => {
                    self.in_flight = None;
                    self.progress = None;
                    return Some(outcome);
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.in_flight = None;
                    self.progress = None;
                    let mut outcome = ExportOutcome::default();
                    outcome
                        .failed
                        .push((PathBuf::new(), "export worker stopped".into()));
                    return Some(outcome);
                }
            }
        }
    }
}

/// Decode → full-res render → encode → write one job. Runs on the worker
/// thread, calling `report` as each phase begins.
fn run_export(
    job: &ExportJob,
    format: ExportFormat,
    profile: Option<&Output>,
    mut report: impl FnMut(ExportPhase),
    infer: impl FnOnce(
        &WorkingImage,
        &ImageMetadata,
        denoise_job::ExportInput,
    ) -> Result<AiPlate, String>,
) -> Result<PathBuf, String> {
    let abandoned = || match job.cancel.load(Ordering::Relaxed) {
        true => Err("Export cancelled.".to_owned()),
        false => Ok(()),
    };
    let resolve = |path: &std::path::Path| path.canonicalize().ok();
    if job.originals.contains(&job.dest, job.replace, &resolve) {
        return Err("Choose a destination that is not an original photo.".into());
    }
    abandoned()?;
    report(ExportPhase::Decoding);
    let stamp = denoise_preview::requested(&job.settings)
        .then(|| std::fs::metadata(&job.src).ok())
        .flatten()
        .map(|m| (m.len(), m.modified().ok()));
    let decoded = decode_editable(&job.src, job.frame as usize).map_err(|e| e.to_string())?;
    report(ExportPhase::Rendering);
    let renderer =
        rpe_catalog::dcp::renderer_for(job.catalog.as_deref(), &decoded, &job.src, &job.settings)
            .map_err(|e| e.to_string())?;
    let mut head = renderer
        .working_image_for_settings(&decoded, &RenderParams::full(), &job.settings, None)
        .ok_or("Could not prepare the full-resolution photo.")?;
    // Only an applied plate may bypass manual NR. Keep the ordinary path
    // free of model access and avoid copying masks unless normalizing zero.
    let mut settings = std::borrow::Cow::Borrowed(&job.settings);
    if denoise_preview::requested(&settings) {
        let plate = infer(
            &head,
            &decoded.metadata,
            denoise_job::ExportInput {
                photo: stamp.map(|stamp| crate::denoise_reuse::Input {
                    catalog: job.catalog.clone(),
                    path: job.src.clone(),
                    frame: job.frame,
                    stamp,
                    lens: decoded.corrects_lens(&job.settings),
                }),
                cancel: job.cancel.clone(),
            },
        )?;
        abandoned()?;
        if !renderer.set_ai_plate(&mut head, Some(plate)) {
            return Err("AI denoise returned the wrong image size.".into());
        }
    } else if settings.ai_denoise.enabled {
        settings.to_mut().ai_denoise.enabled = false;
    }
    let image = match profile {
        Some(p) => renderer.render_working_with_output(
            &head,
            &decoded,
            &settings,
            Some(&|src, dst| p.convert(src, dst)),
            None,
        ),
        None => renderer.render_working_checked(&head, &decoded, &settings, None),
    }
    .map_err(|e| e.to_string())?
    .ok_or("Could not render the photo.")?;
    drop(head);
    report(ExportPhase::Encoding);
    let bytes = match (profile, format) {
        (Some(p), ExportFormat::Jpeg { quality }) => {
            export::encode_profiled_jpeg(&image, quality, p.bytes())
        }
        (None, _) => export::encode(&image, format),
    }
    .map_err(|e| e.to_string())?;
    report(ExportPhase::Writing);
    abandoned()?;
    export_publish::publish(&job.dest, job.replace, &|file| file.write_all(&bytes))
        .map_err(|e| format!("writing {}: {e}", job.dest.display()))
}

#[cfg(test)]
#[path = "export_profile_tests.rs"]
mod profile_tests;

/// An Exporter with a hand-driven worker end, so tests control exactly when
/// each phase/outcome arrives without spawning a thread or rendering a RAW.
#[cfg(test)]
pub(crate) fn hand_driven() -> (Exporter, mpsc::Sender<ExportMsg>) {
    let (tx, rx) = mpsc::channel();
    let exporter = Exporter {
        in_flight: Some(rx),
        progress: None,
        cancel: Default::default(),
    };
    (exporter, tx)
}

#[cfg(test)]
#[path = "export_denoise_tests.rs"]
mod denoise_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_core::{decode, Renderer};

    #[test]
    fn dcp_export_matches_the_resolved_render_and_stops_before_writing_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("test.dng");
        let selected = dir.path().join("source.dcp");
        let db = dir.path().join("catalog.rpedb");
        let (raw, profile) = rpe_core::test_support::dcp_pair();
        std::fs::write(&src, raw).unwrap();
        std::fs::write(&selected, profile).unwrap();
        let decoded = decode(&src).unwrap();
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        let input = rpe_core::raw::dcp_input(&src, &decoded.metadata).unwrap();
        let id = rpe_catalog::dcp::ProfileStore::for_catalog(&db)
            .bind(&mut settings, &input, &selected)
            .unwrap();
        let cpu = rpe_catalog::dcp::renderer_for(Some(&db), &decoded, &src, &settings).unwrap();
        let image = cpu
            .render(&decoded, &settings, &RenderParams::full())
            .unwrap()
            .image;
        let job = ExportJob {
            src,
            dest: dir.path().join("export.jpg"),
            catalog: Some(db),
            settings,
            replace: true,
            ..Default::default()
        };
        let jpeg = ExportFormat::Jpeg { quality: 94 };
        run_export(&job, jpeg, None, |_| {}, |_, _, _| unreachable!()).unwrap();
        assert_eq!(
            std::fs::read(&job.dest).unwrap(),
            export::encode(&image, jpeg).unwrap()
        );
        std::fs::remove_file(dir.path().join("dcp-profiles").join(format!("{id}.dcp"))).unwrap();
        std::fs::write(&job.dest, b"prior file").unwrap();
        assert!(
            run_export(&job, jpeg, None, |_| {}, |_, _, _| unreachable!())
                .unwrap_err()
                .contains("missing")
        );
        assert_eq!(std::fs::read(&job.dest).unwrap(), b"prior file");
    }

    #[test]
    fn phase_percents_are_monotonic_and_bounded() {
        let phases = [
            ExportPhase::Decoding,
            ExportPhase::Rendering,
            ExportPhase::Encoding,
            ExportPhase::Writing,
        ];
        let mut last = None;
        for p in phases {
            let pct = p.percent_at_start();
            assert!(pct <= 100, "{p:?} percent {pct} out of range");
            if let Some(prev) = last {
                assert!(pct > prev, "{p:?} should advance past the previous phase");
            }
            last = Some(pct);
            assert!(!p.label().is_empty());
        }
    }

    fn tick(done: usize, total: usize, phase: ExportPhase) -> ExportMsg {
        ExportMsg::Progress(Progress { done, total, phase })
    }

    #[test]
    fn poll_absorbs_phase_transitions_then_the_outcome() {
        let (mut exporter, tx) = hand_driven();
        assert!(exporter.is_busy());
        assert_eq!(exporter.progress(), None, "no phase reported yet");

        // Single-image run: the label is the bare phase, the bar tracks it.
        tx.send(tick(0, 1, ExportPhase::Decoding)).unwrap();
        assert!(exporter.poll().is_none(), "still running");
        assert_eq!(exporter.progress(), Some((0, 100)));
        assert_eq!(exporter.phase_label().as_deref(), Some("Decoding"));

        // Two transitions queued in one frame: poll drains to the latest.
        tx.send(tick(0, 1, ExportPhase::Rendering)).unwrap();
        tx.send(tick(0, 1, ExportPhase::Encoding)).unwrap();
        assert!(exporter.poll().is_none());
        assert_eq!(exporter.progress(), Some((85, 100)));
        assert_eq!(exporter.phase_label().as_deref(), Some("Encoding"));

        let mut outcome = ExportOutcome::default();
        outcome.exported.push("/tmp/out.jpg".into());
        tx.send(ExportMsg::Finished(outcome)).unwrap();
        match exporter.poll() {
            Some(o) => {
                assert_eq!(o.exported, vec![PathBuf::from("/tmp/out.jpg")]);
                assert_eq!(o.summary(), "exported /tmp/out.jpg");
            }
            None => panic!("expected an outcome"),
        }
        assert!(!exporter.is_busy(), "finished");
        assert_eq!(exporter.progress(), None, "idle after finish");
    }

    #[test]
    fn batch_progress_advances_by_image_and_labels_the_counter() {
        let (mut exporter, tx) = hand_driven();
        // Second of four images, mid-render: one image (25%) fully done, plus
        // the Rendering weight (15%) of this image's 25% slice ≈ 29%.
        tx.send(tick(1, 4, ExportPhase::Rendering)).unwrap();
        assert!(exporter.poll().is_none());
        assert_eq!(exporter.progress(), Some((29, 100)));
        assert_eq!(exporter.phase_label().as_deref(), Some("2/4 — Rendering"));

        let outcome = ExportOutcome {
            exported: vec!["/a.jpg".into(), "/b.jpg".into()],
            failed: vec![("/c.arw".into(), "boom".into())],
        };
        tx.send(ExportMsg::Finished(outcome)).unwrap();
        let o = exporter.poll().expect("outcome");
        assert_eq!(
            o.summary(),
            "Exported 2, 1 failed. Could not export c.arw. boom"
        );
    }

    #[test]
    fn a_dropped_worker_surfaces_as_a_failure() {
        let (mut exporter, tx) = hand_driven();
        drop(tx); // worker vanished without sending an outcome
        match exporter.poll() {
            Some(o) => assert_eq!(o.failed.len(), 1, "a disconnected worker fails the run"),
            None => panic!("a disconnected worker should surface an outcome"),
        }
        assert!(!exporter.is_busy());
    }
}
