//! A photo-scoped inference job; ordinary rendering never waits for native inference.
use crate::denoise_preview::{DenoiseFailure, DenoiseStatus};
use rpe_ai::{
    denoise::{self, Model},
    denoise_store, denoise_tiles, fetch,
};
use rpe_core::{denoise_color::DenoiseColor, AiPlate, ImageMetadata, WorkingImage};
use std::{
    path::PathBuf,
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
struct Permit(Arc<AtomicBool>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(super) struct DenoiseCache {
    pub status: DenoiseStatus,
    pub plate: Option<AiPlate>,
    job: Option<Job>,
    dir: PathBuf,
    download: bool,
    model_stamp: Vec<(u64, Option<std::time::SystemTime>)>,
    pub(crate) gate: Arc<AtomicBool>,
    #[cfg(test)]
    legacy: Option<legacy::LegacyCache>,
}
impl Default for DenoiseCache {
    fn default() -> Self {
        Self {
            status: DenoiseStatus::Off,
            plate: None,
            job: None,
            dir: denoise_store::models_dir(),
            download: false,
            model_stamp: Vec::new(),
            gate: Arc::new(AtomicBool::new(false)),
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
            self.status = if denoise_store::present(&self.dir) || self.download {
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
            && (denoise_store::present(&self.dir) || self.download)
            && matches!(self.status, DenoiseStatus::Pending | DenoiseStatus::Loading)
    }
    pub fn reset(&mut self) {
        if let Some(job) = &mut self.job {
            job.cancel.store(true, Ordering::Relaxed);
            job.obsolete = true;
        }
        self.plate = None;
        self.status = DenoiseStatus::Off;
        self.download = false;
        self.model_stamp.clear();
    }
    pub fn retry(&mut self, download: bool) {
        self.reset();
        self.download = download;
        self.status = if download || denoise_store::present(&self.dir) {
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
                    Err(failure) => self.status = DenoiseStatus::Unavailable(failure),
                }
            }
        }
        self.status != before
    }
    pub fn begin(&mut self, head: &WorkingImage, metadata: &ImageMetadata) {
        if self.job.is_some()
            || self.plate.is_some()
            || matches!(
                self.status,
                DenoiseStatus::Unavailable(_) | DenoiseStatus::Canceled
            )
        {
            return;
        }
        if !denoise_store::present(&self.dir) && !self.download {
            self.status = DenoiseStatus::NeedsDownload;
            return;
        }
        let dims = (head.width, head.height);
        if dims.0.saturating_mul(dims.1) > 128_000_000 {
            self.status = DenoiseStatus::Unavailable(DenoiseFailure::new(
                "This photo is too large for AI denoise.",
                "Denoise supports up to 128 megapixels.",
                false,
            ));
            return;
        }
        if self
            .gate
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let permit = Permit(self.gate.clone());
        let input = head.camera_rgb().to_vec();
        let color = DenoiseColor::new(metadata);
        let dir = self.dir.clone();
        let download = self.download;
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
            let result = run_job(&dir, download, &flag, &input, dims, color, send);
            let _ = tx.send(Message::Done(result));
        });
    }
    fn installed_stamp(&self) -> Vec<(u64, Option<std::time::SystemTime>)> {
        [denoise::GRAPH, denoise::WEIGHTS]
            .iter()
            .filter_map(|s| {
                std::fs::metadata(self.dir.join(s.name))
                    .ok()
                    .map(|m| (m.len(), m.modified().ok()))
            })
            .collect()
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

fn run_job(
    dir: &std::path::Path,
    download: bool,
    cancel: &AtomicBool,
    input: &[[f32; 3]],
    dims: (usize, usize),
    color: DenoiseColor,
    send: impl Fn(DenoiseStatus),
) -> Result<AiPlate, DenoiseFailure> {
    let canceled = || cancel.load(Ordering::Relaxed);
    if download {
        let total = denoise::GRAPH.bytes + denoise::WEIGHTS.bytes;
        let mut previous = 0;
        for spec in [denoise::WEIGHTS, denoise::GRAPH] {
            if canceled() {
                return Err(DenoiseFailure::new(
                    "Denoise canceled.",
                    "Choose Retry.",
                    true,
                ));
            }
            if fetch::verify_model(&spec, dir).is_err() {
                let agent: ureq::Agent = ureq::Agent::config_builder()
                    .timeout_global(Some(std::time::Duration::from_secs(120)))
                    .build()
                    .into();
                fetch::fetch_model_cancellable(
                    &agent,
                    &spec,
                    dir,
                    |p| {
                        send(DenoiseStatus::Downloading {
                            downloaded: previous + p.downloaded,
                            total,
                        })
                    },
                    canceled,
                )
                .map_err(|e| {
                    DenoiseFailure::new(
                        "The denoise model could not be downloaded or verified.",
                        e.to_string(),
                        true,
                    )
                })?;
            }
            previous += spec.bytes;
        }
    }
    let path = denoise_store::verified(dir).map_err(|e| {
        DenoiseFailure::new(
            "The denoise model is missing or damaged.",
            e.to_string(),
            true,
        )
    })?;
    if canceled() {
        return Err(DenoiseFailure::new(
            "Denoise canceled.",
            "Choose Retry.",
            true,
        ));
    }
    send(DenoiseStatus::Loading);
    let mut model = Model::load(&path, false).map_err(|e| {
        DenoiseFailure::new(
            "The denoise model or runtime could not be loaded.",
            e.to_string(),
            true,
        )
    })?;
    let provider = model.provider.clone();
    let pixels = denoise_tiles::run(
        &mut model,
        input,
        dims,
        |p| color.encode(p),
        |s, p| color.decode(s, p),
        canceled,
        |p| {
            send(DenoiseStatus::Processing {
                completed: p.completed,
                total: p.total,
                provider: provider.clone(),
            })
        },
    )
    .map_err(|e| DenoiseFailure::new("AI denoise processing failed.", e.to_string(), true))?;
    AiPlate::new(dims.0, dims.1, pixels).ok_or_else(|| {
        DenoiseFailure::new(
            "AI denoise produced an invalid image.",
            "Choose Retry.",
            true,
        )
    })
}
