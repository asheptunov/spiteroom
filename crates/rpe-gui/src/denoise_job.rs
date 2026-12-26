//! A photo-scoped inference job; ordinary rendering never waits for native inference.
pub(crate) use crate::denoise_gate::DenoiseGate;
use crate::denoise_preview::{DenoiseFailure, DenoiseStatus};
use crate::denoise_recent::{Finished, Recent, Source};
use crate::denoise_reuse::Input;
use rpe_ai::denoise_store;
use rpe_core::{denoise_color::DenoiseColor, AiPlate, ImageMetadata, WorkingImage};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc,
    },
    thread,
};

#[cfg(test)]
#[path = "denoise_legacy_tests.rs"]
mod legacy;

enum Message {
    Phase(DenoiseStatus),
    Done(Result<AiPlate, DenoiseFailure>),
}
struct Job {
    rx: Receiver<Message>,
    cancel: Arc<AtomicBool>,
    obsolete: bool,
}
pub(crate) struct Permit(Arc<DenoiseGate>);
impl Permit {
    pub(crate) fn try_acquire(gate: &Arc<DenoiseGate>) -> Option<Self> {
        gate.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(gate.clone()))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
        crate::denoise_gate::watch(&self.0);
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) const MAX_PIXELS: usize = 128_000_000;

pub(crate) struct ExportInput {
    pub photo: Option<Input>,
    pub cancel: Arc<AtomicBool>,
}

/// A preview may finish while export waits for the model. Check again under the permit.
pub(super) fn export_plate(
    gate: &Arc<DenoiseGate>,
    dir: &Path,
    head: &WorkingImage,
    metadata: &ImageMetadata,
    request: ExportInput,
) -> Result<AiPlate, String> {
    let dims = (head.width, head.height);
    if dims.0.saturating_mul(dims.1) > MAX_PIXELS {
        return Err("This photo is too large for AI denoise.".into());
    }
    let reuse = || gate.plates.find(request.photo.as_ref()?, dir, dims);
    if let Some(plate) = reuse() {
        return Ok(plate);
    }
    let _permit = loop {
        if request.cancel.load(Ordering::Relaxed) {
            return Err("Export cancelled.".into());
        }
        if let Some(permit) = Permit::try_acquire(gate) {
            break permit;
        }
        thread::sleep(std::time::Duration::from_millis(50));
    };
    if let Some(plate) = reuse() {
        return Ok(plate);
    }
    run_job(
        dir,
        None,
        request.cancel,
        (head.camera_rgb(), dims, DenoiseColor::new(metadata)),
        gate,
        |_| {},
    )
    .map(|(plate, _)| plate)
    .map_err(|failure| format!("{} Check Denoise in Develop.", failure.reason))
}

/// An explicit foreground action authorizes only the requested files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Download {
    Model,
    Acceleration,
}

pub(super) struct DenoiseCache {
    pub status: DenoiseStatus,
    pub plate: Option<AiPlate>,
    /// Was the plate, or the one in progress, made from lens-corrected pixels?
    lens: bool,
    job: Option<Job>,
    dir: PathBuf,
    download: Option<Download>,
    pub(crate) model_stamp: Vec<(u64, Option<std::time::SystemTime>)>,
    recent: Recent,
    pub(crate) gate: Arc<DenoiseGate>,
    #[cfg(test)]
    legacy: Option<legacy::LegacyCache>,
}
impl Default for DenoiseCache {
    fn default() -> Self {
        Self {
            status: DenoiseStatus::Off,
            plate: None,
            lens: false,
            job: None,
            dir: crate::app_paths::denoise_models_dir(),
            download: None,
            model_stamp: Vec::new(),
            recent: Recent::default(),
            gate: Arc::new(DenoiseGate::default()),
            #[cfg(test)]
            legacy: None,
        }
    }
}
impl DenoiseCache {
    #[cfg(test)]
    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            dir,
            ..Default::default()
        }
    }
    /// Lens correction moves pixels, so a plate made without it can't be
    /// blended into a corrected edit, or the reverse. Start over on a change.
    pub fn match_lens(&mut self, corrected: bool) {
        if std::mem::replace(&mut self.lens, corrected) != corrected
            && (self.plate.is_some() || self.job.as_ref().is_some_and(|job| !job.obsolete))
        {
            self.reset();
        }
    }
    pub fn state_for(&mut self, enabled: bool) {
        if self.plate.is_some() && self.model_stamp != self.installed_stamp() {
            self.reset();
        }
        if !enabled {
            if let Some(job) = &mut self.job {
                job.cancel.store(true, Ordering::Relaxed);
                job.obsolete = true;
            }
            self.status = DenoiseStatus::Off;
        } else if self.plate.is_some() {
            self.status = DenoiseStatus::Applied;
        } else if self.status == DenoiseStatus::Off {
            self.status = if denoise_store::present(&self.dir) || self.download.is_some() {
                DenoiseStatus::Pending
            } else {
                DenoiseStatus::NeedsDownload
            };
        }
    }
    pub fn needs_head(&self) -> bool {
        self.job.is_none()
            && !self.gate.load(Ordering::Acquire)
            && self.plate.is_none()
            && (denoise_store::present(&self.dir) || self.download.is_some())
            && matches!(self.status, DenoiseStatus::Pending | DenoiseStatus::Loading)
    }
    pub fn reset(&mut self) {
        if let Some(job) = &mut self.job {
            job.cancel.store(true, Ordering::Relaxed);
            job.obsolete = true;
        }
        self.plate = None;
        self.status = DenoiseStatus::Off;
        self.download = None;
        self.model_stamp.clear();
    }
    /// Another photo opens: stop this one's work, but keep its finished result.
    pub fn leave(&mut self, source: Option<&Source>) {
        if let (Some(source), Some(plate)) = (source, self.plate.take()) {
            let finished = Finished {
                plate,
                lens: self.lens,
                model: std::mem::take(&mut self.model_stamp),
            };
            self.recent.keep(source.clone(), finished);
        }
        self.reset();
    }
    /// Use the finished result of a photo opened earlier. `state_for` and
    /// `match_lens` still drop it when the model or lens correction changed.
    pub fn enter(&mut self, source: Option<&Source>) {
        if let Some(finished) = source.and_then(|source| self.recent.take(source)) {
            self.plate = Some(finished.plate);
            self.lens = finished.lens;
            self.model_stamp = finished.model;
        }
    }
    pub fn forget_recent(&mut self) {
        self.recent.clear();
    }
    pub fn retry(&mut self, download: Option<Download>) {
        // Switching Denoise back on can reuse the same full-strength result.
        if download.is_none() && self.plate.is_some() {
            self.state_for(true);
            return;
        }
        self.reset();
        self.download = download;
        self.status = if download.is_some() || denoise_store::present(&self.dir) {
            DenoiseStatus::Pending
        } else {
            DenoiseStatus::NeedsDownload
        };
    }
    pub fn cancel(&mut self) {
        if let Some(job) = &mut self.job {
            job.cancel.store(true, Ordering::Relaxed);
            job.obsolete = true;
        }
        self.download = None;
        self.status = DenoiseStatus::Canceled;
    }
    pub fn poll(&mut self) -> bool {
        let Some(job) = &self.job else {
            return false;
        };
        let mut done = None;
        let before = self.status.clone();
        loop {
            let message = match job.rx.try_recv() {
                Ok(message) => message,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if done.is_none() {
                        done = Some(Err(DenoiseFailure::new(
                            "The denoise worker stopped unexpectedly.",
                            "Check the packaged runtime and choose Retry.",
                            true,
                        )));
                    }
                    break;
                }
            };
            match message {
                Message::Phase(status) if !job.obsolete => self.status = status,
                Message::Done(result) => done = Some(result),
                _ => {}
            }
        }
        if let Some(result) = done {
            let obsolete = self.job.take().expect("job exists").obsolete;
            if !obsolete {
                match result {
                    Ok(plate) => {
                        self.plate = Some(plate);
                        self.model_stamp = self.installed_stamp();
                        self.status = DenoiseStatus::Applied;
                    }
                    Err(failure) => {
                        // Runtime details may include local filenames. Keep the diagnostic
                        // to the app-defined reason and a coarse stage.
                        let stage = match self.status {
                            DenoiseStatus::Downloading { .. } => "download",
                            DenoiseStatus::Loading => "load",
                            DenoiseStatus::Processing { .. } => "inference",
                            _ => "prepare",
                        };
                        crate::logging::log(
                            crate::logging::Level::Warn,
                            format!(
                                "Denoise failed ({stage}, retryable={}): {}",
                                failure.retryable, failure.reason
                            ),
                        );
                        self.status = DenoiseStatus::Unavailable(failure);
                    }
                }
            }
        }
        self.status != before
    }
    pub fn begin(&mut self, head: &WorkingImage, metadata: &ImageMetadata, photo: Option<Input>) {
        if self.job.is_some()
            || self.plate.is_some()
            || matches!(
                self.status,
                DenoiseStatus::Unavailable(_) | DenoiseStatus::Canceled
            )
        {
            return;
        }
        if !denoise_store::present(&self.dir) && self.download.is_none() {
            self.status = DenoiseStatus::NeedsDownload;
            return;
        }
        let dims = (head.width, head.height);
        if dims.0.saturating_mul(dims.1) > MAX_PIXELS {
            self.status = DenoiseStatus::Unavailable(DenoiseFailure::new(
                "This photo is too large for AI denoise.",
                "Denoise supports up to 128 megapixels.",
                false,
            ));
            return;
        }
        let Some(permit) = Permit::try_acquire(&self.gate) else {
            return;
        };
        let gate = self.gate.clone();
        let input = head.camera_rgb().to_vec();
        let color = DenoiseColor::new(metadata);
        let dir = self.dir.clone();
        let download = self.download.take();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, rx) = mpsc::channel();
        self.status = DenoiseStatus::Loading;
        self.job = Some(Job {
            rx,
            cancel,
            obsolete: false,
        });
        thread::spawn(move || {
            let _permit = permit;
            let send = |status| {
                let _ = tx.send(Message::Phase(status));
            };
            let result = run_job(
                &dir,
                download,
                flag.clone(),
                (&input, dims, color),
                &gate,
                send,
            );
            match result {
                Ok((plate, stamp)) => {
                    let active = !flag.load(Ordering::Relaxed);
                    if tx.send(Message::Done(Ok(plate.clone()))).is_ok() {
                        if let Some(input) = photo.filter(|_| active) {
                            gate.plates.publish(input, dir, stamp, &plate);
                        }
                    }
                }
                Err(error) => {
                    let _ = tx.send(Message::Done(Err(error)));
                }
            }
        });
    }
    fn installed_stamp(&self) -> Vec<(u64, Option<std::time::SystemTime>)> {
        denoise_store::stamp(&self.dir)
    }
    #[cfg(test)]
    pub fn configured(path: Option<PathBuf>, supported: bool) -> Self {
        Self {
            legacy: Some(legacy::LegacyCache::configured(path, supported)),
            ..Self::default()
        }
    }
    #[cfg(test)]
    pub fn prepare(
        &mut self,
        settings: &rpe_core::DevelopSettings,
        ds: usize,
        head: &WorkingImage,
        cancel: impl FnMut() -> bool,
    ) -> Option<AiPlate> {
        let legacy = self.legacy.as_mut()?;
        let plate = legacy.prepare(settings, ds, head, cancel);
        self.status = legacy.status.clone();
        plate
    }
    #[cfg(test)]
    pub fn is_legacy(&self) -> bool {
        self.legacy.is_some()
    }
}

#[cfg(test)]
#[path = "denoise_job_tests.rs"]
mod tests;

#[path = "denoise_job_worker.rs"]
mod worker;
pub(crate) use worker::run_job;
