//! The catalog owns work. Preview generations only subscribe to its results.
//! Waiting entries describe a source and an edit, never a decoded image.
use crate::{
    denoise_job::{DenoiseGate, Download},
    denoise_preview::{DenoiseFailure, DenoiseStatus},
    denoise_recent::Stamp,
};
use rpe_catalog::{AssetId, DevelopVersionId};
use rpe_core::{AiPlate, DevelopSettings, ProcessVersion};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Owner {
    pub id: AssetId,
    pub version: DevelopVersionId,
    pub path: PathBuf,
    pub frame: u32,
    pub catalog: Option<PathBuf>,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

struct Entry {
    owner: Owner,
    file: Option<Stamp>,
    lens: bool,
    detail: bool,
    download: Option<Download>,
    cancel: Arc<AtomicBool>,
    result: Mutex<ResultState>,
}

struct ResultState {
    status: DenoiseStatus,
    plate: Option<AiPlate>,
    model: Vec<Stamp>,
}

#[derive(Clone)]
pub(crate) struct Ticket(Arc<Entry>);

impl Ticket {
    pub fn owner(&self) -> &Owner {
        &self.0.owner
    }

    pub fn status(&self) -> DenoiseStatus {
        if self.canceled() {
            return DenoiseStatus::Canceled;
        }
        self.0.result.lock().unwrap().status.clone()
    }

    fn canceled(&self) -> bool {
        self.0.cancel.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.0.cancel.store(true, Ordering::Release);
    }

    pub fn snapshot(&self, file: Option<Stamp>) -> (DenoiseStatus, Option<AiPlate>, Vec<Stamp>) {
        if self.canceled() || self.0.file != file {
            return (DenoiseStatus::Canceled, None, vec![]);
        }
        let result = self.0.result.lock().unwrap();
        (
            result.status.clone(),
            result.plate.clone(),
            result.model.clone(),
        )
    }

    fn bytes(&self) -> usize {
        self.0
            .result
            .lock()
            .unwrap()
            .plate
            .as_ref()
            .map_or(0, |p| std::mem::size_of_val(p.rgb.as_slice()))
    }
}

#[derive(Default)]
struct State {
    active: Option<Ticket>,
    pending: VecDeque<Ticket>,
    recent: VecDeque<Ticket>,
    failure: Option<String>,
}

impl State {
    fn remember(&mut self, ticket: Ticket, limit: usize) {
        self.recent.retain(|item| item.owner() != ticket.owner());
        self.recent.push_back(ticket);
        let mut used = self.recent.iter().map(Ticket::bytes).sum::<usize>();
        while used > limit || self.recent.len() > 64 {
            let Some(old) = self.recent.pop_front() else {
                break;
            };
            used -= old.bytes();
        }
    }

    fn cancel_where(&mut self, matches: impl Fn(&Owner) -> bool) {
        for job in self.active.iter().chain(&self.pending) {
            if matches(job.owner()) {
                job.cancel();
            }
        }
        self.pending.retain(|job| !job.canceled());
    }

    fn take_next(&mut self) -> Option<Ticket> {
        self.active = std::iter::from_fn(|| self.pending.pop_front()).find(|job| !job.canceled());
        self.active.clone()
    }
}

#[derive(Default)]
pub(crate) struct Queue(Arc<Mutex<State>>, Arc<crate::denoise_reuse::Session>);

impl Drop for Queue {
    fn drop(&mut self) {
        let mut state = self.0.lock().unwrap();
        state.cancel_where(|_| true);
        state.recent.clear();
    }
}

impl Queue {
    pub fn session(&self) -> &Arc<crate::denoise_reuse::Session> {
        &self.1
    }
    pub fn take_warning(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .failure
            .take()
            .or_else(|| self.session().take_warning())
    }

    pub fn current(&self) -> Option<(Ticket, usize)> {
        let state = self.0.lock().unwrap();
        Some((state.active.clone()?, state.pending.len()))
    }

    pub fn cancel_current(&self, job: &Ticket) -> bool {
        let state = self.0.lock().unwrap();
        if !state
            .active
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(&t.0, &job.0))
            || job.canceled()
        {
            return false;
        }
        job.cancel();
        true
    }

    pub fn cancel(&self, owner: &Owner) {
        self.0.lock().unwrap().cancel_where(|job| job == owner);
    }

    pub fn retain(&self, keep: impl Fn(&Owner) -> bool) {
        let mut state = self.0.lock().unwrap();
        state.cancel_where(|job| !keep(job));
        state.recent.retain(|job| keep(job.owner()));
    }

    pub fn submit(
        &self,
        owner: Owner,
        settings: &DevelopSettings,
        gate: Arc<DenoiseGate>,
        retry: Option<Option<Download>>,
    ) -> Option<Ticket> {
        if !settings.ai_denoise.requested() {
            self.cancel(&owner);
            return None;
        }
        let dir = crate::app_paths::denoise_models_dir();
        self.enqueue(owner, settings, &dir, retry, move |ticket, dir| {
            runner::run(ticket, &gate, dir)
        })
    }

    fn enqueue(
        &self,
        owner: Owner,
        settings: &DevelopSettings,
        dir: &Path,
        retry: Option<Option<Download>>,
        mut run: impl FnMut(&Ticket, &Path) -> Output + Send + 'static,
    ) -> Option<Ticket> {
        let file = stamp(&owner.path);
        let lens = settings.process_version == ProcessVersion::V2 && settings.dng_lens_correction;
        let detail = settings.ai_denoise.detailed_input();
        let download = retry.flatten();
        let model = rpe_ai::denoise_store::stamp(dir);
        let mut state = self.0.lock().unwrap();
        let same = |t: &Ticket| {
            t.owner() == &owner
                && t.0.file == file
                && t.0.lens == lens
                && t.0.detail == detail
                && !t.canceled()
        };
        if let Some(job) = state
            .active
            .iter()
            .chain(&state.pending)
            .find(|t| same(t) && (download.is_none() || download == t.0.download))
        {
            return Some(job.clone());
        }
        state.cancel_where(|job| job == &owner);
        if download.is_none() {
            if let Some(job) = state.recent.iter().find(|t| same(t)) {
                let result = job.0.result.lock().unwrap();
                if result.model == model && (result.plate.is_some() || retry.is_none()) {
                    return Some(job.clone());
                }
            }
        }
        if download.is_none() && !rpe_ai::denoise_store::present(dir) {
            return None;
        }
        state.recent.retain(|t| t.owner() != &owner);
        let ticket = Ticket(Arc::new(Entry {
            owner,
            file,
            lens,
            detail,
            download,
            cancel: Arc::default(),
            result: Mutex::new(ResultState {
                status: DenoiseStatus::Pending,
                plate: None,
                model,
            }),
        }));
        state.pending.push_back(ticket.clone());
        if state.active.is_none() {
            let first = state.take_next().unwrap();
            let shared = self.0.clone();
            drop(state);
            let dir = dir.to_owned();
            std::thread::spawn(move || drain(shared, first, |ticket| run(ticket, &dir)));
        }
        Some(ticket)
    }
}

type Output = Result<(AiPlate, Vec<Stamp>), DenoiseFailure>;

fn drain(shared: Arc<Mutex<State>>, mut ticket: Ticket, mut run: impl FnMut(&Ticket) -> Output) {
    loop {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&ticket)))
            .unwrap_or_else(|_| {
                Err(DenoiseFailure::new(
                    "The denoise worker stopped unexpectedly.",
                    "Choose Retry.",
                    true,
                ))
            });
        let mut state = shared.lock().unwrap();
        if !ticket.canceled() {
            {
                let mut current = ticket.0.result.lock().unwrap();
                match result {
                    Ok((plate, model)) => {
                        current.plate = Some(plate);
                        current.model = model;
                        current.status = DenoiseStatus::Applied;
                    }
                    Err(error) => {
                        let name = ticket
                            .owner()
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        state.failure =
                            Some(format!("AI Denoise failed for {name}. {}", error.reason));
                        current.status = DenoiseStatus::Unavailable(error);
                    }
                }
            }
            state.remember(ticket, crate::denoise_recent::MAX_BYTES);
        }
        let Some(next) = state.take_next() else {
            return;
        };
        ticket = next;
    }
}

#[path = "denoise_queue_runner.rs"]
mod runner;
#[cfg(test)]
#[path = "denoise_queue_tests.rs"]
mod tests;
