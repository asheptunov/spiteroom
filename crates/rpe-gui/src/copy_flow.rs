//! "Copy to folder…" on a worker. The rules live in [`rpe_catalog::copy_files`].

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use rpe_catalog::{CopyReport, Source};

use crate::originals_flow::{count, name_and_more, refused};
use crate::RpeApp;

type OpenFn = dyn Fn(&Path) -> io::Result<Source> + Send + Sync;

/// At most one running copy. It holds paths and no catalog, so nothing in the
/// catalog waits for it.
pub struct FolderCopy {
    /// How originals are opened. Tests replace it to be slow.
    pub open: Arc<OpenFn>,
    running: Option<Job>,
}

impl Default for FolderCopy {
    fn default() -> Self {
        Self {
            open: Arc::new(Source::open),
            running: None,
        }
    }
}

struct Job {
    worker: Option<JoinHandle<CopyReport>>,
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
    total: usize,
    dir: PathBuf,
}

impl Drop for Job {
    /// Closing the app ends here. Ending the process under the worker could
    /// leave a partial file, so cancel and wait for it to clean up.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl FolderCopy {
    /// Callers check [`Self::is_busy`] first.
    pub fn start(&mut self, files: Vec<PathBuf>, dir: &Path) {
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let total = files.len();
        let (open, stop, count) = (self.open.clone(), cancel.clone(), done.clone());
        let out = dir.to_path_buf();
        let worker = std::thread::spawn(move || {
            let progress = |n| count.store(n, Ordering::Relaxed);
            rpe_catalog::copy_files(&files, &out, &*open, &stop, &progress)
        });
        self.running = Some(Job {
            worker: Some(worker),
            cancel,
            done,
            total,
            dir: dir.to_path_buf(),
        });
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    /// `(done, total)` files.
    pub fn progress(&self) -> Option<(usize, usize)> {
        let job = self.running.as_ref()?;
        Some((job.done.load(Ordering::Relaxed), job.total))
    }

    /// The worker stops at its next read and removes the unfinished file.
    pub fn cancel(&self) {
        if let Some(job) = &self.running {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn is_cancelling(&self) -> bool {
        let job = self.running.as_ref();
        job.is_some_and(|job| job.cancel.load(Ordering::Relaxed))
    }

    pub fn label(&self) -> &'static str {
        if self.is_cancelling() {
            "Cancelling copy"
        } else {
            "Copying photos"
        }
    }

    /// The status line for a copy that just ended.
    fn poll(&mut self) -> Option<String> {
        let finished = |job: &mut Job| job.worker.as_ref().is_some_and(JoinHandle::is_finished);
        let mut job = self.running.take_if(finished)?;
        Some(match job.worker.take()?.join() {
            Ok(report) => copy_status(&report, &job.dir),
            Err(_) => format!("Could not finish copying to {}", job.dir.display()),
        })
    }
}

/// Report a finished copy. A no-op otherwise.
pub(crate) fn pump(app: &mut RpeApp) {
    if let Some(status) = app.overlays.copy.poll() {
        app.status = status;
    }
}

fn copy_status(report: &CopyReport, dir: &Path) -> String {
    let copied = count(report.copied.len(), "file");
    let mut msg = format!("Copied {copied} to {}", dir.display());
    if let Some(left_out) = name_and_more(report.cancelled.iter()) {
        msg = format!("Copy cancelled. {msg}; did not copy {left_out}");
    }
    msg + &refused("copy", &report.failed)
}

#[cfg(test)]
#[path = "copy_flow_tests.rs"]
mod tests;
