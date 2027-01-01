//! The worker owns discovery only; the catalog stays on the UI thread.
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
};

type Batch = Vec<(PathBuf, u64)>;

pub(super) enum Message {
    Batch(Batch),
    Finished(Result<(), String>),
}

#[derive(Default)]
pub(super) struct Scanner {
    generation: u64,
    job: Option<Job>,
}

struct Job {
    cancel: Arc<AtomicBool>,
    batches: Receiver<(u64, Message)>,
    seen: HashSet<PathBuf>,
}

impl Scanner {
    pub fn start(&mut self, ctx: &egui::Context, sources: Vec<PathBuf>, recursive: bool) {
        self.cancel();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (send, batches) = mpsc::sync_channel(2);
        let ctx = ctx.clone();
        self.job = Some(Job {
            cancel,
            batches,
            seen: HashSet::new(),
        });
        std::thread::spawn(move || {
            let mut outcome = Ok(());
            for source in sources {
                if worker_cancel.load(Ordering::Relaxed) {
                    break;
                }
                let result = rpe_catalog::import::discover_streaming(
                    &source,
                    recursive,
                    &worker_cancel,
                    &mut |batch| {
                        if send.send((generation, Message::Batch(batch))).is_err() {
                            worker_cancel.store(true, Ordering::Relaxed);
                        } else {
                            ctx.request_repaint();
                        }
                    },
                );
                if let Err(e) = result {
                    if outcome.is_ok() {
                        outcome = Err(e.to_string());
                    }
                }
            }
            let _ = send.send((generation, Message::Finished(outcome)));
            ctx.request_repaint();
        });
    }

    pub fn cancel(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn pump(&mut self) -> Option<Message> {
        let job = self.job.as_mut()?;
        match job.batches.try_recv() {
            Ok((generation, Message::Batch(mut batch))) if generation == self.generation => {
                batch.retain(|(path, _)| job.seen.insert(path.clone()));
                Some(Message::Batch(batch))
            }
            Ok((generation, Message::Finished(result))) if generation == self.generation => {
                self.cancel();
                Some(Message::Finished(result))
            }
            Ok(_) | Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.cancel();
                Some(Message::Finished(Err(
                    "Scan ended before discovery finished.".into(),
                )))
            }
        }
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
impl Scanner {
    pub(super) fn hand_driven(&mut self) -> mpsc::Sender<(u64, Message)> {
        self.cancel();
        self.generation += 1;
        let (send, batches) = mpsc::channel();
        self.job = Some(Job {
            cancel: Arc::new(AtomicBool::new(false)),
            batches,
            seen: HashSet::new(),
        });
        send
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }
}
