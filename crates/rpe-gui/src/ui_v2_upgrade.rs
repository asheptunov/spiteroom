//! Upgrading to V2 on a background thread, with progress. The first upgrade
//! backs up the catalog, which takes seconds for a large one.
use egui::{Context, ProgressBar};
use rpe_catalog::{
    v2_choice::{self, Progress, Switched},
    AssetId, Catalog, Result,
};
use std::sync::{
    mpsc::{self, Receiver, TryRecvError},
    Arc, Mutex,
};

#[derive(Clone, Copy)]
pub(super) enum Task {
    Photo(AssetId),
    /// With `and_photo`, the open photo upgrades too, even if it has edits.
    Catalog {
        and_photo: bool,
    },
}

pub(super) enum Done {
    Photo(AssetId, Switched),
    Catalog { switched: usize, and_photo: bool },
}

impl Task {
    fn run(self, catalog: &Catalog, report: &mut dyn FnMut(Progress)) -> Result<Done> {
        Ok(match self {
            Self::Photo(id) => Done::Photo(id, v2_choice::switch_with(catalog, id, report)?),
            Self::Catalog { and_photo } => Done::Catalog {
                switched: v2_choice::turn_on_with(catalog, report)?,
                and_photo,
            },
        })
    }
}

pub(super) enum Started {
    Running(Job),
    Done(Done),
}

pub(super) struct Job {
    result: Receiver<Result<Done>>,
    progress: Arc<Mutex<Progress>>,
}

/// A catalog in memory has no second connection, so it upgrades at once.
pub(super) fn start(catalog: &Catalog, task: Task) -> std::result::Result<Started, String> {
    let Some(path) = catalog.path().map(ToOwned::to_owned) else {
        let done = task.run(catalog, &mut |_| {});
        return done.map(Started::Done).map_err(|e| e.to_string());
    };
    let (send, result) = mpsc::channel();
    let progress = Arc::new(Mutex::new(Progress::Reading));
    let shared = progress.clone();
    std::thread::Builder::new()
        .name("upgrade to V2".into())
        .spawn(move || {
            let mut report = |now| {
                if let Ok(mut shown) = shared.lock() {
                    *shown = now;
                }
            };
            let done = v2_choice::connect(&path).and_then(|c| task.run(&c, &mut report));
            let _ = send.send(done);
        })
        .map_err(|e| e.to_string())?;
    Ok(Started::Running(Job { result, progress }))
}

impl Job {
    pub(super) fn poll(&self) -> Option<std::result::Result<Done, String>> {
        match self.result.try_recv() {
            Ok(done) => Some(done.map_err(|e| e.to_string())),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("The upgrade stopped early.".into())),
        }
    }

    /// Without buttons: stopping halfway would leave the choice unclear.
    pub(super) fn show(&self, ctx: &Context) {
        let now = self.progress.lock().map_or(Progress::Reading, |p| *p);
        let (text, part) = describe(now);
        super::modal(ctx, |ui| {
            ui.heading("Upgrading to V2");
            ui.add_space(8.);
            ui.label(text);
            ui.add_space(4.);
            ui.add(match part {
                Some(part) => ProgressBar::new(part).desired_height(6.),
                None => ProgressBar::new(0.).animate(true).desired_height(6.),
            });
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
}

fn describe(progress: Progress) -> (String, Option<f32>) {
    let part = |done: usize, total: usize| done as f32 / total.max(1) as f32;
    match progress {
        Progress::Backup(done, total) => {
            let part = part(done, total);
            let percent = (part * 100.) as u32;
            (format!("Backing up catalog {percent}%"), Some(part))
        }
        Progress::Reading => ("Finding photos without edits…".into(), None),
        Progress::Photos(done, total) => {
            let part = part(done, total);
            let percent = (part * 100.) as u32;
            let text = format!("Upgrading photos {percent}% ({done} of {total})");
            (text, Some(part))
        }
    }
}

#[cfg(test)]
#[path = "ui_v2_upgrade_tests.rs"]
mod tests;
