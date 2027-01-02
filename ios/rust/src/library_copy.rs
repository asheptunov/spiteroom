//! Gallery selection to one explicitly selected Files folder.
use super::EmptyApp;
use crate::{
    copy_originals::{self, Items, Report},
    files,
};
use eframe::egui;
use spiteroom_ios_bridge::{
    native::{NativeDestinationLease, NativeProvider},
    AccessError,
};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc, Arc,
};

#[derive(Default)]
pub(super) enum CopyOriginals {
    #[default]
    Idle,
    Choosing(Items),
    Pending(Items, files::CopyDestination),
    Running(Flight),
    Finished(Result<Report, String>),
}

pub(super) struct Flight {
    total: usize,
    finished: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Report>,
}
impl Drop for Flight {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl EmptyApp {
    pub(super) fn copy_originals_button(&mut self, ui: &mut egui::Ui) {
        if !ui
            .add_enabled(
                self.selection.len() > 0 && !self.paste_pending && !self.organization.modal_open(),
                egui::Button::new("Copy originals to folder").min_size(egui::vec2(100.0, 44.0)),
            )
            .clicked()
        {
            return;
        }
        let Some(catalog) = &self.catalog else {
            return;
        };
        let items = copy_originals::selection(
            self.assets
                .iter()
                .filter(|asset| self.selection.contains(&asset.id)),
            catalog,
            &self.registry,
        );
        if items.is_empty() {
            return;
        }
        self.copy_originals = if files::pick_copy_destination() {
            CopyOriginals::Choosing(items)
        } else {
            CopyOriginals::Finished(Err("Files is unavailable. Try again.".into()))
        };
    }
}

impl CopyOriginals {
    pub(super) fn active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub(super) fn poll(&mut self, idle: bool) {
        if let Some(selection) = files::take_copy_destination() {
            if let Self::Choosing(items) = self {
                let items = std::mem::take(items);
                *self = match selection {
                    Ok(Some(destination)) => Self::Pending(items, destination),
                    Ok(None) => Self::Idle,
                    Err(error) => Self::Finished(Err(error)),
                };
            }
        }
        if idle && matches!(self, Self::Pending(..)) {
            let Some(request) = crate::lifecycle::request() else {
                return;
            };
            let Self::Pending(items, destination) = std::mem::take(self) else {
                unreachable!()
            };
            let total = items.len();
            let cancel = Arc::new(AtomicBool::new(false));
            let request = request.with_cancellation_flag(cancel.clone());
            let finished = Arc::new(AtomicUsize::new(0));
            let progress = finished.clone();
            let (sender, result) = mpsc::channel();
            let worker = std::thread::Builder::new()
                .name("copy-originals".into())
                .spawn(move || {
                    let report = copy_originals::run(
                        items,
                        NativeProvider,
                        &request,
                        || {
                            NativeDestinationLease::acquire(&destination.bookmark, &request)
                                .map_err(destination_error)
                        },
                        NativeDestinationLease::directory,
                        |count| progress.store(count, Ordering::Relaxed),
                    );
                    let _ = sender.send(report);
                });
            *self = match worker {
                Ok(_) => Self::Running(Flight {
                    total,
                    finished,
                    cancel,
                    result,
                }),
                Err(error) => Self::Finished(Err(format!("Could not start copying. {error}"))),
            };
        }
        if let Self::Running(flight) = self {
            *self = match flight.result.try_recv() {
                Ok(report) => Self::Finished(Ok(report)),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Self::Finished(Err("Copy interrupted. Check the destination folder.".into()))
                }
            };
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) {
        use crate::app::tablet;
        match self {
            Self::Idle | Self::Choosing(_) => {}
            Self::Pending(..) => {
                let response = tablet::dialog("copy-originals-wait", ctx).show(ctx, |ui| {
                    ui.set_width(340.0_f32.min((ctx.content_rect().width() - 48.0).max(200.0)));
                    let close = copy_heading(ui, "Preparing to copy originals", true);
                    ui.spinner();
                    cancel_button(ui) || close
                });
                if response.inner || response.should_close() {
                    *self = Self::Idle;
                }
            }
            Self::Running(flight) => {
                let cancelling = flight.cancel.load(Ordering::Relaxed);
                let response = tablet::dialog("copy-originals-progress", ctx).show(ctx, |ui| {
                    ui.set_width(320.0_f32.min((ctx.content_rect().width() - 48.0).max(200.0)));
                    let close = copy_heading(
                        ui,
                        if cancelling {
                            "Cancelling copy"
                        } else {
                            "Copying originals"
                        },
                        !cancelling,
                    );
                    let finished = flight.finished.load(Ordering::Relaxed);
                    ui.label(format!("{finished} of {} originals", flight.total));
                    ui.add(egui::ProgressBar::new(
                        finished as f32 / flight.total.max(1) as f32,
                    ));
                    ui.add_enabled_ui(!cancelling, cancel_button).inner || close
                });
                if response.inner || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                    flight.cancel.store(true, Ordering::Relaxed);
                }
            }
            Self::Finished(result) => {
                let response = tablet::dialog("copy-originals-result", ctx).show(ctx, |ui| {
                    ui.set_width(340.0_f32.min((ctx.content_rect().width() - 48.0).max(200.0)));
                    let close = match result {
                        Ok(report) => {
                            let heading = if report.cancelled > 0 {
                                "Copy cancelled"
                            } else if report.failed.is_empty() {
                                "Copy complete"
                            } else if report.copied.is_empty() {
                                "Could not copy originals"
                            } else {
                                "Copy finished with errors"
                            };
                            let close = copy_heading(ui, heading, true);
                            ui.label(format!("{} copied", originals(report.copied.len())));
                            if report.cancelled > 0 {
                                ui.label(format!("{} skipped", originals(report.cancelled)));
                            }
                            if !report.failed.is_empty() {
                                ui.label(format!(
                                    "{} could not be copied",
                                    originals(report.failed.len())
                                ));
                                egui::ScrollArea::vertical()
                                    .max_height(180.0)
                                    .show(ui, |ui| {
                                        for error in &report.failed {
                                            ui.label(error);
                                        }
                                    });
                            }
                            close
                        }
                        Err(error) => {
                            let close = copy_heading(ui, "Could not copy originals", true);
                            ui.label(error.as_str());
                            close
                        }
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_sized([88.0, 44.0], egui::Button::new("Close"))
                            .clicked()
                    })
                    .inner
                        || close
                });
                if response.inner || response.should_close() {
                    *self = Self::Idle;
                }
            }
        }
    }
}

fn destination_error(error: AccessError) -> String {
    match error {
        AccessError::Cancelled => "Copy cancelled".into(),
        AccessError::Permission => {
            "Could not write to the destination folder. Choose a writable folder in Files.".into()
        }
        _ => "The destination folder is unavailable. Reconnect it in Files.".into(),
    }
}

fn originals(count: usize) -> String {
    format!(
        "{count} {}",
        if count == 1 { "original" } else { "originals" }
    )
}

fn cancel_button(ui: &mut egui::Ui) -> bool {
    ui.add_sized(
        [88.0, 44.0],
        egui::Button::new("Cancel")
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(180, 76, 76))),
    )
    .clicked()
}

fn copy_heading(ui: &mut egui::Ui, title: &str, enabled: bool) -> bool {
    ui.horizontal(|ui| {
        ui.heading(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            crate::app::tablet::controls::dialog_close(ui, enabled)
        })
        .inner
    })
    .inner
}
