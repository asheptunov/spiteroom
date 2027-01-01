//! Verify the managed library before the first thumbnail or import request.
use super::*;
use rpe_catalog::organization::reconnect::{Plan, Verified};
#[cfg(test)]
#[path = "catalog_reconnect_tests.rs"]
mod tests;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc,
};

pub(crate) struct Reconnect {
    plan: Plan,
    job: Option<Job>,
    problem: String,
    pub(crate) startup_source: Option<String>,
}

struct Job {
    result: Receiver<std::io::Result<Verified>>,
    checked: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn prepare(app: &mut RpeApp) {
    match Plan::pending(&app.session.catalog) {
        Ok(Some(plan)) => {
            let mut flow = Reconnect {
                plan,
                job: None,
                problem: String::new(),
                startup_source: None,
            };
            flow.start(None);
            app.catalog_flow.reconnect = Some(flow);
        }
        Ok(None) => {}
        Err(e) => app.status = format!("Couldn’t check the library location. {e}"),
    }
}

impl Reconnect {
    fn start(&mut self, chosen: Option<PathBuf>) {
        let plan = self.plan.clone();
        let (send, result) = mpsc::channel();
        let job = Job {
            result,
            checked: Default::default(),
            stop: Default::default(),
        };
        let checked = job.checked.clone();
        let stop = job.stop.clone();
        let worker = std::thread::Builder::new()
            .name("verify managed photos".into())
            .spawn(move || {
                let outcome = plan.verify(chosen.as_deref(), |n| {
                    checked.store(n, Ordering::Relaxed);
                    !stop.load(Ordering::Relaxed)
                });
                let _ = send.send(outcome);
            });
        if worker.is_ok() {
            self.job = Some(job);
        } else {
            self.problem = "Couldn’t start checking photos. Try again.".into();
        }
    }

    fn poll(&mut self, app: &mut RpeApp) -> bool {
        let Some(job) = &self.job else { return false };
        let result = match job.result.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                Err(std::io::Error::other("The check stopped early."))
            }
            Ok(result) => result,
        };
        self.job = None;
        let verified = match result {
            Ok(v) => v,
            Err(e) => {
                self.problem = match e.kind() {
                    std::io::ErrorKind::NotFound => {
                        "A folder or original is missing. Check the drive and try again.".into()
                    }
                    std::io::ErrorKind::PermissionDenied => {
                        "Allow access to the library folder and try again.".into()
                    }
                    _ => e.to_string(),
                };
                return false;
            }
        };
        let old = &app.catalog_flow.saved_library;
        let view = catalog_flow::remounted_view(old, self.plan.previous(), verified.root());
        let change = view
            .as_deref()
            .filter(|next| *next != old)
            .map(|next| (old.as_str(), next));
        if let Err(e) = verified.apply(&app.session.catalog, change) {
            self.problem = format!("Couldn’t save the new location. {e}");
            return false;
        }
        app.reload_assets();
        catalog_flow::restore_library(app);
        app.status = "Library reconnected.".into();
        true
    }

    fn dialog(&mut self, ctx: &egui::Context) -> bool {
        let mut dismiss = false;
        let mut folder = None;
        let mut retry = false;
        let closed = crate::ui_import_overlay::dialog::choice(ctx, "Reconnect library", |ui| {
            if let Some(job) = &self.job {
                let n = job.checked.load(Ordering::Relaxed);
                let total = self.plan.count();
                if n < total {
                    ui.label(format!("Checking originals ({n} of {total})"));
                    ui.add(egui::ProgressBar::new(n as f32 / total as f32).show_percentage());
                } else {
                    crate::tasks::pending(ui, "Checking the library folder…");
                }
                ui.add_space(12.);
                dismiss = ui.button("Cancel").clicked();
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            } else {
                ui.label(&self.problem);
                ui.add(
                    egui::Label::new(format!("Last location: {}", self.plan.previous().display()))
                        .wrap(),
                );
                ui.add_space(12.);
                ui.horizontal_wrapped(|ui| {
                    if crate::mouse_click::button(ui, "Choose folder…") {
                        folder = platform::pick_folder();
                    }
                    retry = crate::mouse_click::button(ui, "Try again");
                    dismiss = ui.button("Skip").clicked();
                });
            }
        });
        if !closed && (folder.is_some() || retry) {
            self.start(folder);
        }
        closed || dismiss
    }
}

/// Keep the underlying views idle until the first location decision. A cancel
/// drops the receiver, so even a worker finishing in this frame cannot commit.
pub(crate) fn show(app: &mut RpeApp, ctx: &egui::Context) -> bool {
    let Some(mut flow) = app.catalog_flow.reconnect.take() else {
        return false;
    };
    if !app.overlays.rename.pending.is_empty() {
        return false;
    }
    let dismissed = flow.dialog(ctx);
    if !dismissed && !flow.poll(app) {
        app.catalog_flow.reconnect = Some(flow);
    } else {
        if let Some(dir) = flow.startup_source {
            crate::app_import::preview_folder(app, ctx, dir);
        }
        ctx.request_repaint();
    }
    true
}
