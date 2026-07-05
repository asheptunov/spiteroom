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

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use egui::Context;
use rpe_core::{
    decode, export, CpuRenderer, DevelopSettings, ExportFormat, RenderParams, Renderer,
};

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

/// The result of a finished export, surfaced once via [`Exporter::poll`].
pub enum ExportOutcome {
    /// Written successfully to this path.
    Done(PathBuf),
    /// Failed; the string is a user-facing reason.
    Failed(String),
}

/// A message from the export worker: a phase transition, then one final outcome.
enum ExportMsg {
    Phase(ExportPhase),
    Finished(ExportOutcome),
}

/// Drives a single in-flight full-resolution export off the UI thread.
#[derive(Default)]
pub struct Exporter {
    in_flight: Option<Receiver<ExportMsg>>,
    /// The phase the worker last reported, for the determinate task strip.
    phase: Option<ExportPhase>,
}

impl Exporter {
    /// Whether an export is currently running.
    pub fn is_busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// `(done, total)` for a determinate bar, or `None` when idle. `total` is
    /// 100, so `done` reads as a percent driven by the current [`ExportPhase`].
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.phase.map(|p| (p.percent_at_start(), 100))
    }

    /// The current phase's label (e.g. `"Rendering"`), or `None` when idle.
    pub fn phase_label(&self) -> Option<&'static str> {
        self.phase.map(ExportPhase::label)
    }

    /// Spawn a full-res render + encode of `src` (with `settings`) to `dest`.
    /// A no-op if one is already running — the caller gates on [`is_busy`].
    pub fn start(
        &mut self,
        ctx: &Context,
        src: PathBuf,
        settings: DevelopSettings,
        dest: PathBuf,
        format: ExportFormat,
    ) {
        if self.in_flight.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            // Report each phase as it starts; `request_repaint` wakes the UI so
            // `poll` picks the transition up promptly.
            let report = |p: ExportPhase| {
                let _ = tx.send(ExportMsg::Phase(p));
                ctx.request_repaint();
            };
            let outcome = match run_export(&src, &settings, &dest, format, report) {
                Ok(()) => ExportOutcome::Done(dest),
                Err(e) => ExportOutcome::Failed(e),
            };
            let _ = tx.send(ExportMsg::Finished(outcome));
            ctx.request_repaint();
        });
        self.in_flight = Some(rx);
        self.phase = None;
    }

    /// Drain worker messages: absorb any phase transitions and return the
    /// outcome exactly once, the frame the job finishes; `None` while it's still
    /// running or when idle.
    pub fn poll(&mut self) -> Option<ExportOutcome> {
        loop {
            let recv = self.in_flight.as_ref()?.try_recv();
            match recv {
                Ok(ExportMsg::Phase(p)) => self.phase = Some(p),
                Ok(ExportMsg::Finished(outcome)) => {
                    self.in_flight = None;
                    self.phase = None;
                    return Some(outcome);
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.in_flight = None;
                    self.phase = None;
                    return Some(ExportOutcome::Failed("export worker stopped".into()));
                }
            }
        }
    }
}

/// Decode → full-res render → encode → write. Runs on the worker thread,
/// calling `report` as each phase begins.
fn run_export(
    src: &Path,
    settings: &DevelopSettings,
    dest: &Path,
    format: ExportFormat,
    mut report: impl FnMut(ExportPhase),
) -> Result<(), String> {
    report(ExportPhase::Decoding);
    let decoded = decode(src).map_err(|e| e.to_string())?;
    report(ExportPhase::Rendering);
    let out = CpuRenderer::default()
        .render(&decoded, settings, &RenderParams::full())
        .map_err(|e| e.to_string())?;
    report(ExportPhase::Encoding);
    let bytes = export::encode(&out.image, format).map_err(|e| e.to_string())?;
    report(ExportPhase::Writing);
    std::fs::write(dest, bytes).map_err(|e| format!("writing {}: {e}", dest.display()))
}

/// An Exporter with a hand-driven worker end, so tests control exactly when
/// each phase/outcome arrives without spawning a thread or rendering a RAW.
#[cfg(test)]
fn hand_driven() -> (Exporter, mpsc::Sender<ExportMsg>) {
    let (tx, rx) = mpsc::channel();
    let exporter = Exporter {
        in_flight: Some(rx),
        phase: None,
    };
    (exporter, tx)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn poll_absorbs_phase_transitions_then_the_outcome() {
        let (mut exporter, tx) = hand_driven();
        assert!(exporter.is_busy());
        assert_eq!(exporter.progress(), None, "no phase reported yet");

        tx.send(ExportMsg::Phase(ExportPhase::Decoding)).unwrap();
        assert!(exporter.poll().is_none(), "still running");
        assert_eq!(exporter.progress(), Some((0, 100)));
        assert_eq!(exporter.phase_label(), Some("Decoding"));

        // Two transitions queued in one frame: poll drains to the latest.
        tx.send(ExportMsg::Phase(ExportPhase::Rendering)).unwrap();
        tx.send(ExportMsg::Phase(ExportPhase::Encoding)).unwrap();
        assert!(exporter.poll().is_none());
        assert_eq!(exporter.progress(), Some((85, 100)));
        assert_eq!(exporter.phase_label(), Some("Encoding"));

        tx.send(ExportMsg::Finished(ExportOutcome::Done(
            "/tmp/out.jpg".into(),
        )))
        .unwrap();
        match exporter.poll() {
            Some(ExportOutcome::Done(p)) => assert_eq!(p, PathBuf::from("/tmp/out.jpg")),
            other => panic!("expected Done, got {:?}", other.is_some()),
        }
        assert!(!exporter.is_busy(), "finished");
        assert_eq!(exporter.progress(), None, "idle after finish");
    }

    #[test]
    fn a_dropped_worker_surfaces_as_a_failure() {
        let (mut exporter, tx) = hand_driven();
        drop(tx); // worker vanished without sending an outcome
        match exporter.poll() {
            Some(ExportOutcome::Failed(_)) => {}
            _ => panic!("a disconnected worker should fail the export"),
        }
        assert!(!exporter.is_busy());
    }
}
