//! Renaming photos on disk from either interface: the background worker, undo,
//! and what the user sees when a rename fails or is interrupted.
use crate::{ui_rename::Dialog, v2_library, RpeApp};
use rpe_catalog::{
    rename::{self, Options, Outcome, Pending, Problem, Progress, Recovery, Renamed, Request},
    AssetId, Catalog,
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
        Arc,
    },
};

#[derive(Default)]
pub struct RenameFlow {
    running: Option<Running>,
    pub(crate) dialog: Option<Dialog>,
    /// Interrupted renames to tell the user about.
    pub(crate) pending: Vec<Pending>,
}

struct Running {
    events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    progress: Option<Progress>,
    /// When the first frame saw this job, to avoid flashing its progress.
    since: Option<f64>,
    kind: Kind,
}

#[derive(Clone)]
enum Kind {
    Rename { text: String },
    Undo(Vec<Renamed>),
    Redo(Vec<Renamed>),
    Retry,
    Move(String),
}

enum Event {
    Progress(Progress),
    Batch(Result<Outcome, Problem>),
    Retried(Recovery),
}

type Work = Box<dyn FnOnce(&Catalog, &AtomicBool, &Sender<Event>) + Send>;

impl RenameFlow {
    pub(crate) fn moving(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|r| matches!(r.kind, Kind::Move(_)))
    }
    pub(crate) fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    /// Whether a dialog is waiting for the user.
    pub(crate) fn is_open(&self) -> bool {
        self.dialog.is_some() || !self.pending.is_empty()
    }

    /// Continue in the dialog with what the user typed.
    pub(crate) fn explain(&mut self, path: &Path, text: String, problem: Option<Problem>) {
        let mut dialog = Dialog::new(path);
        dialog.text = text;
        dialog.problem = problem;
        self.dialog = Some(dialog);
    }

    pub(crate) fn cancel(&self) {
        if let Some(running) = &self.running {
            running.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Finished and total photos of a job that takes noticeable time.
    pub(crate) fn progress(&mut self, now: f64) -> Option<(usize, usize)> {
        let running = self.running.as_mut()?;
        let since = *running.since.get_or_insert(now);
        let progress = running.progress?;
        (now - since > 0.4).then_some((progress.done, progress.total))
    }
}

/// What to call a running job, and its count if there is more than one photo.
pub(crate) fn task(progress: (usize, usize)) -> (&'static str, Option<(usize, usize)>) {
    match progress {
        (_, 1) => ("Renaming photo", None),
        many => ("Renaming photos", Some(many)),
    }
}

pub(crate) const BUSY: &str = "Wait for the current rename to finish.";

/// Why no rename can start now. These jobs keep the photo paths they started
/// with, so a rename must not change those meanwhile. They refuse to start
/// during a rename for the same reason.
pub(crate) fn blocked(app: &RpeApp) -> Option<String> {
    let files = &app.overlays;
    Some(if files.rename.is_busy() {
        BUSY.into()
    } else if files.copy.is_busy() {
        "Photos are still copying to a folder. Wait for the copy to finish or cancel it, then try again.".into()
    } else if files.moving_originals() {
        let trash = crate::originals_flow::TRASH;
        format!("Files are still moving to the {trash}. Try again when that is done.")
    } else if app.export_flow.exporter.is_busy() {
        "Photos are still exporting. Try again when that is done.".into()
    } else if app.import_flow.importer.is_busy() {
        "Photos are still importing. Wait for the import to finish or cancel it, then try again."
            .into()
    } else if app.subject.is_busy() {
        "AI Select is still working on a photo. Try again when that is done.".into()
    } else {
        return None;
    })
}

/// Run on a second connection to the catalog so that the interface keeps
/// drawing. An in-memory catalog has only one, so its work runs right away.
fn start(app: &mut RpeApp, kind: Kind, work: Work) -> Result<(), Problem> {
    if let Some(reason) = blocked(app) {
        return Err(Problem::Failed(reason));
    }
    let (events, receiver) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    match app.session.catalog.path().map(Path::to_path_buf) {
        Some(path) => {
            std::thread::spawn(move || match rpe_catalog::management::connect(&path) {
                Ok(catalog) => work(&catalog, &stop, &events),
                Err(e) => {
                    let _ = events.send(Event::Batch(Err(Problem::Failed(e.to_string()))));
                }
            });
        }
        None => work(&app.session.catalog, &stop, &events),
    }
    app.status.clear();
    app.overlays.rename.running = Some(Running {
        events: receiver,
        cancel,
        progress: None,
        since: None,
        kind,
    });
    Ok(())
}

/// Rename the file of one photo. An invalid name is returned at once, and other
/// problems open the dialog later.
pub(crate) fn submit(
    app: &mut RpeApp,
    path: &Path,
    text: &str,
    options: Options,
) -> Result<(), Problem> {
    let request = Request::with_stem(path, text)?;
    let kind = Kind::Rename { text: text.into() };
    start(
        app,
        kind,
        Box::new(move |catalog, stop, events| {
            let result = rename::rename(catalog, &[request], options, &mut |progress| {
                report(progress, stop, events)
            });
            let _ = events.send(Event::Batch(result));
        }),
    )
}

fn report(progress: Progress, stop: &AtomicBool, events: &Sender<Event>) -> bool {
    let _ = events.send(Event::Progress(progress));
    !stop.load(Ordering::Relaxed)
}

/// Undo or redo a rename from the Library history, unless it is [`blocked`].
pub(crate) fn travel(app: &mut RpeApp, renamed: Vec<Renamed>, undo: bool) -> Result<(), Problem> {
    let kind = if undo {
        Kind::Undo(renamed.clone())
    } else {
        Kind::Redo(renamed.clone())
    };
    start(
        app,
        kind,
        Box::new(move |catalog, stop, events| {
            let result = rename::undo(catalog, &renamed, &mut |progress| {
                report(progress, stop, events)
            });
            let _ = events.send(Event::Batch(result));
        }),
    )
}

#[path = "rename_move.rs"]
mod moves;
pub(crate) use moves::organize;
/// Try interrupted renames again.
pub(crate) fn retry(app: &mut RpeApp) {
    let started = start(
        app,
        Kind::Retry,
        Box::new(|catalog, _, events| {
            let _ = events.send(Event::Retried(rename::recover(catalog)));
        }),
    );
    match started {
        Ok(()) => app.overlays.rename.pending.clear(),
        Err(problem) => app.status = problem.to_string(),
    }
}

/// Stop tracking the listed renames. The files keep their current names.
pub(crate) fn dismiss(app: &mut RpeApp) {
    for pending in std::mem::take(&mut app.overlays.rename.pending) {
        if let Err(e) = rename::dismiss(&app.session.catalog, &pending.id) {
            app.status = format!("Could not remove the record of an unfinished rename: {e}");
        }
    }
}

/// Fold finished work into the app. Runs every frame.
pub(crate) fn pump(app: &mut RpeApp) {
    let Some(running) = &mut app.overlays.rename.running else {
        return;
    };
    let event = loop {
        match running.events.try_recv() {
            Ok(Event::Progress(progress)) => running.progress = Some(progress),
            Ok(event) => break event,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                break Event::Batch(Err(Problem::Failed(
                    concat!(
                        "The rename stopped unexpectedly. Restart ",
                        env!("RPE_BRAND_DISPLAY_NAME"),
                        " to finish it."
                    )
                    .into(),
                )))
            }
        }
    };
    let Some(running) = app.overlays.rename.running.take() else {
        return;
    };
    match event {
        Event::Progress(_) => {}
        Event::Retried(recovery) => {
            app.reload_assets();
            recovered(app, recovery);
        }
        Event::Batch(Err(problem)) => {
            app.reload_assets();
            app.status = problem.to_string();
            match running.kind {
                Kind::Undo(renamed) => v2_library::record_rename(app, renamed, true),
                Kind::Redo(renamed) => v2_library::record_rename(app, renamed, false),
                Kind::Rename { .. } | Kind::Retry | Kind::Move(_) => {}
            }
        }
        Event::Batch(Ok(outcome)) => {
            app.reload_assets();
            finish(app, running.kind, outcome);
        }
    }
}

fn finish(app: &mut RpeApp, kind: Kind, outcome: Outcome) {
    app.status = summary(&kind, &outcome);
    let Outcome {
        renamed,
        failed,
        cancelled,
        pending,
    } = outcome;
    match kind {
        Kind::Rename { text } => {
            if let Some(failure) = failed.into_iter().next() {
                // The dialog has the reason, so the status does not repeat it.
                app.status.clear();
                app.overlays
                    .rename
                    .explain(&failure.path, text, Some(failure.problem));
            }
            if !renamed.is_empty() {
                v2_library::clear_redo(app);
                v2_library::record_rename(app, renamed, true);
            }
        }
        Kind::Undo(ref before) | Kind::Redo(ref before) => {
            let undo = matches!(kind, Kind::Undo(_));
            // Keep what may work later, such as a file on a disconnected drive.
            let again = |path: &Path| {
                cancelled.iter().any(|p| p == path)
                    || failed
                        .iter()
                        .any(|f| f.path == path && f.problem.is_temporary())
            };
            let (again, _): (Vec<_>, Vec<_>) = before.iter().cloned().partition(|r| again(&r.to));
            v2_library::record_rename(app, again, undo);
            v2_library::record_rename(app, renamed, !undo);
        }
        Kind::Retry => {}
        Kind::Move(previous) => {
            app.status = format!("{previous} {}", app.status);
            v2_library::clear_redo(app);
        }
    }
    app.overlays.rename.pending.extend(pending);
}

fn summary(kind: &Kind, outcome: &Outcome) -> String {
    let photos = |n: usize| format!("{n} photo{}", if n == 1 { "" } else { "s" });
    let verb = match kind {
        Kind::Move(_) => "move",
        Kind::Undo(_) => "undo",
        Kind::Redo(_) => "redo",
        _ => "rename",
    };
    let mut parts = Vec::new();
    match (kind, &outcome.renamed[..]) {
        (_, []) => {}
        (Kind::Move(_), many) => parts.push(format!("Moved {}.", photos(many.len()))),
        (_, [one]) => {
            let name = one.to.file_name().unwrap_or_default().to_string_lossy();
            parts.push(format!("Renamed to {name}."));
        }
        (Kind::Undo(_), many) => parts.push(format!("Restored {} names.", many.len())),
        (_, many) => parts.push(format!("Renamed {}.", photos(many.len()))),
    }
    match &outcome.failed[..] {
        [] => {}
        [one] => parts.push(format!("Could not {verb}. {}", one.problem)),
        many => parts.push(format!(
            "Could not {verb} {}. {}",
            photos(many.len()),
            many[0].problem
        )),
    }
    if !outcome.cancelled.is_empty() {
        let count = photos(outcome.cancelled.len());
        parts.push(format!("Cancelled with {count} left."));
    }
    parts.join(" ")
}

/// Tell the user what opening the catalog did with interrupted renames.
pub(crate) fn recovered(app: &mut RpeApp, recovery: Recovery) {
    let files = |n: usize| format!("{n} file{}", if n == 1 { "" } else { "s" });
    let mut parts = Vec::new();
    if !recovery.finished.is_empty() {
        let count = files(recovery.finished.len());
        parts.push(format!("Finished an interrupted rename of {count}."));
    }
    if !recovery.undone.is_empty() {
        let count = files(recovery.undone.len());
        parts.push(format!("Undid an interrupted rename of {count}."));
    }
    if let Some(lost) = recovery.lost.first() {
        let name = lost.file_name().unwrap_or_default().to_string_lossy();
        parts.push(format!(
            "{name} was replaced or removed before the rename finished."
        ));
    }
    if !parts.is_empty() {
        if !app.status.is_empty() {
            parts.insert(0, std::mem::take(&mut app.status));
        }
        app.status = parts.join(" ");
    }
    app.overlays.rename.pending.extend(recovery.pending);
}

/// Report interrupted renames of a catalog that was opened without its report,
/// as after a restore.
pub(crate) fn check(app: &mut RpeApp) {
    let recovery = rename::recover(&app.session.catalog);
    recovered(app, recovery);
}

/// Start renaming a photo in the interface the user is in.
pub(crate) fn begin(app: &mut RpeApp, ctx: &egui::Context, id: AssetId) {
    if crate::v2::enabled(ctx) {
        crate::v2::rename::start(app, ctx, id);
    } else if let Some(asset) = app.asset(id) {
        app.overlays.rename.dialog = Some(Dialog::new(&asset.path));
    }
}

#[cfg(test)]
#[path = "rename_flow_tests.rs"]
mod tests;
