//! Upgrading to V2 on a background thread, with progress. The first upgrade
//! backs up the catalog, which takes seconds for a large one.
use egui::{vec2, Context, ProgressBar, Rect, Sense, Ui};
use rpe_catalog::{
    v2_choice::{self, Progress, Switched},
    Asset, AssetId, Catalog, Result,
};
use std::sync::{
    mpsc::{self, Receiver, TryRecvError},
    Arc, Mutex,
};

#[derive(Clone, Copy)]
pub(super) struct Task {
    /// Upgrade every photo without edits.
    pub catalog: bool,
    /// Upgrade this photo, even if it has edits.
    pub photo: Option<AssetId>,
}

pub(super) struct Done {
    /// How many photos the catalog's upgrade changed, if it was asked for.
    pub catalog: Option<usize>,
    pub photo: Option<(AssetId, Result<Switched>)>,
    pub assets: Vec<Asset>,
}

impl Task {
    fn run(self, catalog: &Catalog, report: &mut dyn FnMut(Progress)) -> Result<Done> {
        let switched = match self.catalog {
            true => Some(v2_choice::turn_on_with(catalog, report)?),
            false => None,
        };
        let photo = match self.photo {
            Some(id) => match v2_choice::switch_with(catalog, id, report) {
                // The catalog has changed, so its result still has to be shown.
                Err(error) if switched.is_none() => return Err(error),
                result => Some((id, result)),
            },
            None => None,
        };
        report(Progress::Finishing);
        Ok(Done {
            catalog: switched,
            photo,
            assets: catalog.all_assets()?,
        })
    }
}

pub(super) enum Started {
    Running(Job),
    Done(Box<Done>),
}

pub(super) struct Job {
    result: Receiver<Result<Done>>,
    progress: Arc<Mutex<Progress>>,
}

/// A catalog in memory has no second connection, so it upgrades at once.
pub(super) fn start(catalog: &Catalog, task: Task) -> std::result::Result<Started, String> {
    let Some(path) = catalog.path().map(ToOwned::to_owned) else {
        let done = task.run(catalog, &mut |_| {});
        return done
            .map(|d| Started::Done(Box::new(d)))
            .map_err(|e| e.to_string());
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
        let time = ctx.input(|i| i.time);
        super::modal(ctx, |ui| {
            ui.heading("Upgrading to V2");
            ui.add_space(8.);
            ui.label(text);
            ui.add_space(4.);
            match part {
                Some(part) => drop(ui.add(ProgressBar::new(part).desired_height(6.))),
                None => moving(ui, time),
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
}

/// A bar for a step whose length isn't known. egui's own animation only
/// brightens a bar that is already part full.
fn moving(ui: &mut Ui, time: f64) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.), Sense::hover());
    ui.painter()
        .rect_filled(rect, 3, ui.visuals().extreme_bg_color);
    let at = if crate::v2::motion(ui.ctx()) {
        (0.5 - 0.5 * (time * 2.4).cos()) as f32
    } else {
        0.5
    };
    let size = vec2(rect.width() * 0.25, rect.height());
    let left = rect.min + vec2((rect.width() - size.x) * at, 0.);
    let part = Rect::from_min_size(left, size);
    ui.painter()
        .rect_filled(part, 3, ui.visuals().selection.bg_fill);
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
        Progress::Finishing => ("Finishing…".into(), None),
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
