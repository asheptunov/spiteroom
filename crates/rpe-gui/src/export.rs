//! Off-thread image export: renders the active RAW at **full resolution**
//! through the real pipeline, encodes it (JPEG today), and writes it to disk —
//! all on a worker thread so a multi-second export of a 50MP file never freezes
//! the UI.
//!
//! Unlike [`crate::develop_preview`], which coalesces a stream of edits, an
//! export is a discrete one-shot: [`Exporter`] holds at most one in-flight job
//! and the export overlay (File → Export) gates its button on
//! [`Exporter::is_busy`].

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use egui::Context;
use rpe_core::{
    decode, export, CpuRenderer, DevelopSettings, ExportFormat, RenderParams, Renderer,
};

/// The result of a finished export, surfaced once via [`Exporter::poll`].
pub enum ExportOutcome {
    /// Written successfully to this path.
    Done(PathBuf),
    /// Failed; the string is a user-facing reason.
    Failed(String),
}

/// Drives a single in-flight full-resolution export off the UI thread.
#[derive(Default)]
pub struct Exporter {
    in_flight: Option<Receiver<ExportOutcome>>,
}

impl Exporter {
    /// Whether an export is currently running.
    pub fn is_busy(&self) -> bool {
        self.in_flight.is_some()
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
            let outcome = match run_export(&src, &settings, &dest, format) {
                Ok(()) => ExportOutcome::Done(dest),
                Err(e) => ExportOutcome::Failed(e),
            };
            let _ = tx.send(outcome);
            ctx.request_repaint(); // wake the UI so poll() sees the result
        });
        self.in_flight = Some(rx);
    }

    /// Return the outcome exactly once, the frame the job finishes; `None` while
    /// it's still running or when idle.
    pub fn poll(&mut self) -> Option<ExportOutcome> {
        match self.in_flight.as_ref()?.try_recv() {
            Ok(outcome) => {
                self.in_flight = None;
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.in_flight = None;
                Some(ExportOutcome::Failed("export worker stopped".into()))
            }
        }
    }
}

/// Decode → full-res render → encode → write. Runs on the worker thread.
fn run_export(
    src: &Path,
    settings: &DevelopSettings,
    dest: &Path,
    format: ExportFormat,
) -> Result<(), String> {
    let decoded = decode(src).map_err(|e| e.to_string())?;
    let out = CpuRenderer::default()
        .render(&decoded, settings, &RenderParams::full())
        .map_err(|e| e.to_string())?;
    let bytes = export::encode(&out.image, format).map_err(|e| e.to_string())?;
    std::fs::write(dest, bytes).map_err(|e| format!("writing {}: {e}", dest.display()))
}
