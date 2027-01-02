//! Library import controls and worker state.
use crate::{
    card_import, catalog_session,
    file_registry::Registry,
    files::{self, Grant, Mode, Selection},
};
use eframe::egui;
use spiteroom_ios_bridge::{native::NativeProvider, Request};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver},
        Arc,
    },
};

#[path = "library_import_status.rs"]
mod status;
use status::Notice;

struct Worker {
    mode: Mode,
    result: Receiver<Result<Vec<String>, String>>,
    progress: Receiver<card_import::Progress>,
    latest: card_import::Progress,
    cancelling: bool,
}

pub struct Completion {
    pub error: Option<String>,
}

pub struct Imports {
    pending: Option<Selection>,
    needs_reconcile: bool,
    worker: Option<Worker>,
    notice: Notice,
}

impl Imports {
    pub fn new(needs_reconcile: bool) -> Self {
        Self {
            pending: None,
            needs_reconcile,
            worker: None,
            notice: Notice::default(),
        }
    }

    pub fn retry_reconciliation(&mut self) {
        self.needs_reconcile = true;
    }

    pub fn select(&mut self, selection: Selection) {
        self.notice.selection_finished();
        if !selection.grants.is_empty() || !selection.staged.is_empty() {
            self.pending = Some(selection);
        }
    }

    pub fn ready(&self) -> bool {
        self.worker.is_none() && self.pending.is_none() && !self.needs_reconcile
    }

    pub fn start(
        &mut self,
        path: PathBuf,
        registry: Arc<Registry>,
        request: Request,
        ctx: &egui::Context,
    ) {
        if self.worker.is_some() || (self.pending.is_none() && !self.needs_reconcile) {
            return;
        }
        let recovering = self.needs_reconcile;
        self.needs_reconcile = false;
        let selection = self.pending.take().unwrap_or_default();
        let mode = selection.mode;
        let (sender, result) = mpsc::channel();
        let (updates, progress) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = match mode {
                Mode::Open => run_open(&path, &registry, selection.grants, &request, recovering),
                Mode::Copy if !selection.staged.is_empty() => card_import::run(
                    &path,
                    (*registry).clone(),
                    selection.staged.grants(),
                    &selection.staged,
                    &request,
                    |progress| {
                        let _ = updates.send(progress);
                        repaint.request_repaint();
                    },
                ),
                Mode::Copy => card_import::run(
                    &path,
                    (*registry).clone(),
                    selection.grants,
                    &NativeProvider,
                    &request,
                    |progress| {
                        let _ = updates.send(progress);
                        repaint.request_repaint();
                    },
                ),
            };
            let result = result.map(|mut failures| {
                if let Some(error) = selection.error {
                    failures.push(error);
                }
                failures
            });
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.worker = Some(Worker {
            mode,
            result,
            progress,
            latest: Default::default(),
            cancelling: false,
        });
    }

    pub fn finish(&mut self) -> Option<Completion> {
        let worker = self.worker.as_mut()?;
        for progress in worker.progress.try_iter() {
            worker.latest = progress;
        }
        let result = match worker.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Import interrupted".into()),
        };
        let worker = self.worker.take().unwrap();
        self.notice.import_finished(
            worker.mode == Mode::Copy && matches!(&result, Ok(failures) if failures.is_empty()),
        );
        let error = match result {
            Ok(failures) if failures.is_empty() => None,
            Ok(failures) => Some(if failures.len() == 1 {
                failures[0].clone()
            } else {
                format!(
                    "{} photos or sources need attention. {}",
                    failures.len(),
                    failures[0]
                )
            }),
            Err(error) => Some(error),
        };
        Some(Completion { error })
    }

    pub fn show(&mut self, ui: &mut egui::Ui, ready: bool) {
        ui.add_enabled_ui(ready, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size = egui::vec2(140.0, 44.0);
                if ui
                    .add_sized([140.0, 44.0], egui::Button::new("Open folder"))
                    .clicked()
                {
                    files::pick(true, Mode::Open);
                }
                if ui
                    .add_sized([140.0, 44.0], egui::Button::new("Open photos"))
                    .clicked()
                {
                    files::pick(false, Mode::Open);
                }
                ui.menu_button("Copy to library", |ui| {
                    if ui.button("Copy folder").clicked() {
                        ui.close();
                        files::pick(true, Mode::Copy);
                    }
                    if ui.button("Copy photos").clicked() {
                        ui.close();
                        files::pick(false, Mode::Copy);
                    }
                });
            });
        });
        ui.label("Open photos from Files without copying originals.");
        ui.label("Drop RAW files or choose Copy to library to keep copies on this iPad.");
        if files::drop_loading() {
            self.notice.receiving(files::drop_cancelling());
        }
        if let Some(worker) = &mut self.worker {
            worker.show(ui);
        } else {
            match self.notice {
                Notice::Receiving | Notice::Cancelling => {
                    let cancelling = self.notice == Notice::Cancelling;
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label(if cancelling {
                            "Cancelling…"
                        } else {
                            "Receiving photos…"
                        });
                        let button = egui::Button::new("Cancel")
                            .stroke(egui::Stroke::new(1.0, egui::Color32::LIGHT_RED))
                            .min_size(egui::vec2(82.0, 44.0));
                        if ui.add_enabled(!cancelling, button).clicked() {
                            files::cancel_drop();
                            self.notice.receiving(true);
                        }
                    });
                }
                Notice::CopyComplete => {
                    ui.label("Copy complete");
                }
                Notice::Idle => {}
            }
        }
    }
}

impl Worker {
    fn show(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            if self.cancelling {
                ui.label("Cancelling…");
            } else {
                match (self.mode, &self.latest) {
                    (
                        Mode::Copy,
                        card_import::Progress::Copying {
                            completed, total, ..
                        },
                    ) => {
                        ui.label(format!("Copying {} of {total}", completed + 1));
                    }
                    (Mode::Copy, _) => {
                        ui.label("Finding photos…");
                    }
                    (Mode::Open, _) => {
                        ui.label("Importing photos…");
                    }
                }
            }
            let cancel = egui::Button::new("Cancel")
                .stroke(egui::Stroke::new(1.0, egui::Color32::LIGHT_RED))
                .min_size(egui::vec2(82.0, 44.0));
            if ui.add_enabled(!self.cancelling, cancel).clicked() {
                self.cancelling = true;
                crate::lifecycle::lifecycle().cancel();
            }
        });
        if let (
            Mode::Copy,
            card_import::Progress::Copying {
                completed,
                total,
                name,
            },
        ) = (self.mode, &self.latest)
        {
            ui.add(egui::ProgressBar::new(*completed as f32 / *total as f32).text(name));
        }
    }
}

fn run_open(
    path: &std::path::Path,
    registry: &Registry,
    grants: Vec<Grant>,
    request: &Request,
    recovering: bool,
) -> Result<Vec<String>, String> {
    let mut photos = Vec::new();
    for grant in grants {
        photos.extend(files::enumerate(grant, request)?);
    }
    let selected: HashSet<_> = photos.iter().map(|photo| photo.hash.clone()).collect();
    if recovering {
        photos.extend(card_import::recover_published(path, registry, request)?);
    }
    let updated;
    let registry = if photos.is_empty() {
        registry
    } else {
        updated = registry.prepare(path, photos)?;
        let mut result = Ok(());
        if !request.complete((), |_| result = Registry::commit(path)) {
            let _ = std::fs::remove_file(path.with_extension("tmp"));
            return Err("Import interrupted. Open the photos again.".into());
        }
        result?;
        Registry::sync_committed(path)?;
        &updated
    };
    let catalog = rpe_catalog::v2_choice::connect(&catalog_session::catalog_path(path))
        .map_err(|error| error.to_string())?;
    catalog_session::reconcile(
        &catalog,
        registry,
        &spiteroom_ios_bridge::native::NativeProvider,
        request,
        &selected,
    )
}
