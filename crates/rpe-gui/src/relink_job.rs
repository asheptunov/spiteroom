use super::*;
use rpe_catalog::relink::{
    RelinkExpectedTarget, RelinkOptions, RelinkPreview, RelinkReport, RelinkTarget,
};
use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

/// Owned by the open catalog's UI state. Dropping or replacing that state
/// drops the receiver and cancels a worker with its own bound catalog handle.
pub(crate) struct Job {
    results: Receiver<std::result::Result<Option<RelinkReport>, String>>,
    cancel: Arc<AtomicBool>,
    phase: Arc<AtomicU8>,
    catalog_path: PathBuf,
    targets: Vec<RelinkExpectedTarget>,
    preserve_choices: Vec<crate::overlays::RelinkChoice>,
}

impl Job {
    fn start(
        app: &RpeApp,
        options: RelinkOptions,
        expected: Option<Vec<RelinkExpectedTarget>>,
        preserve_choices: Vec<crate::overlays::RelinkChoice>,
    ) -> Result<Self, String> {
        let catalog = &app.session.catalog;
        let targets = if let Some(expected) = expected {
            for target in &expected {
                let asset = catalog
                    .get(target.id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "The photo is no longer in this catalog.".to_owned())?;
                if !target.matches(&asset) {
                    return Err("The photo changed while the choice was open. Search again.".into());
                }
            }
            expected
        } else {
            let ids = match &options.target {
                RelinkTarget::Asset(id) => vec![*id],
                RelinkTarget::Assets(ids) => ids.clone(),
                _ => Vec::new(),
            };
            ids.into_iter()
                .map(|id| {
                    catalog
                        .get(id)
                        .map_err(|e| e.to_string())?
                        .map(|asset| RelinkExpectedTarget::capture(&asset))
                        .ok_or_else(|| "The photo is no longer in this catalog.".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        let catalog_path = catalog
            .path()
            .map(Path::to_path_buf)
            .ok_or_else(|| "Relink requires a saved catalog.".to_owned())?;
        // Bind the writer handle to the catalog that is open now, before
        // discovery begins. The worker never reopens a path later.
        let writer = rpe_catalog::management::connect(&catalog_path).map_err(|e| e.to_string())?;
        let (send, results) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let phase = Arc::new(AtomicU8::new(0));
        let worker_phase = Arc::clone(&phase);
        let worker_targets = targets.clone();
        let worker_path = catalog_path.clone();
        std::thread::Builder::new()
            .name("relink-discovery".into())
            .spawn(move || {
                let result = if worker_cancel.load(Ordering::Relaxed) {
                    Ok(None)
                } else if let Some(preview) = RelinkPreview::discover(options, &worker_cancel) {
                    worker_phase.store(1, Ordering::Release);
                    preview
                        .apply_checked_targets(
                            &writer,
                            &worker_path,
                            &worker_targets,
                            &worker_cancel,
                        )
                        .map(Some)
                        .map_err(|e| e.to_string())
                } else {
                    Ok(None)
                };
                worker_phase.store(2, Ordering::Release);
                let _ = send.send(result);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            results,
            cancel,
            phase,
            catalog_path,
            targets,
            preserve_choices,
        })
    }

    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(crate) fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn still_current(&self, app: &RpeApp) -> rpe_catalog::Result<bool> {
        let catalog = &app.session.catalog;
        if !self.same_catalog(app) {
            return Ok(false);
        }
        // A single-photo result is bound to the captured row identity as well
        // as the catalog path. Broader scopes are recalculated from fresh rows
        // and owners inside apply's immediate transaction.
        for target in &self.targets {
            if !catalog
                .get(target.id)?
                .is_some_and(|asset| target.matches(&asset))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn same_catalog(&self, app: &RpeApp) -> bool {
        app.session.catalog.path() == Some(self.catalog_path.as_path())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) fn start(app: &mut RpeApp, options: RelinkOptions) {
    start_inner(app, options, None, Vec::new());
}

pub(crate) fn start_expected(
    app: &mut RpeApp,
    options: RelinkOptions,
    expected: Vec<RelinkExpectedTarget>,
    preserve_choices: Vec<crate::overlays::RelinkChoice>,
) {
    start_inner(app, options, Some(expected), preserve_choices);
}

fn start_inner(
    app: &mut RpeApp,
    options: RelinkOptions,
    expected: Option<Vec<RelinkExpectedTarget>>,
    preserve_choices: Vec<crate::overlays::RelinkChoice>,
) {
    if app.catalog_flow.relink.is_some() {
        app.status = "Finish or cancel the current search first.".into();
        return;
    }
    match Job::start(app, options, expected, preserve_choices) {
        Ok(job) => {
            app.catalog_flow.relink = Some(job);
            app.status = "Searching for missing originals…".into();
        }
        Err(e) => app.status = format!("Could not search for originals: {e}"),
    }
}

pub(crate) fn pump(app: &mut RpeApp, ctx: &egui::Context) {
    let Some(job) = &app.catalog_flow.relink else {
        return;
    };
    let result = match job.results.try_recv() {
        Err(TryRecvError::Empty) => {
            if job.phase.load(Ordering::Acquire) == 0 {
                match job.still_current(app) {
                    Ok(true) => {}
                    Ok(false) => {
                        job.cancel();
                        app.catalog_flow.relink.take();
                        app.status = "The catalog changed during the search. Try again.".into();
                        ctx.request_repaint();
                        return;
                    }
                    Err(e) => {
                        job.cancel();
                        app.catalog_flow.relink.take();
                        app.status = format!("Could not verify the catalog: {e}");
                        ctx.request_repaint();
                        return;
                    }
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        Ok(result) => result,
        Err(TryRecvError::Disconnected) => Err("worker ended before returning a result".into()),
    };
    let job = app.catalog_flow.relink.take().unwrap();
    match result {
        // A worker that committed before cancellation owns that outcome. The
        // catalog snapshot must refresh even if another UI operation started
        // while the result was queued.
        Ok(Some(report)) if job.same_catalog(app) => {
            app.apply_relink_report(report);
            app.overlays
                .relink_choices
                .extend(job.preserve_choices.iter().cloned());
            ctx.request_repaint();
            return;
        }
        Ok(Some(_)) => app.status = "The catalog changed during the search. Try again.".into(),
        Ok(None) if job.canceled() => app.status = "Search canceled.".into(),
        Ok(None) => app.status = "Search ended before it could finish.".into(),
        Err(_) if job.canceled() => app.status = "Search canceled.".into(),
        Err(e) => app.status = format!("Relink failed: {e}"),
    }
    ctx.request_repaint();
}

#[cfg(test)]
#[path = "relink_job_tests.rs"]
mod tests;
