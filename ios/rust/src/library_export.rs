//! Sequential export of saved Gallery edits, with one private staging directory.
use super::{CatalogPhoto, EmptyApp};
use crate::render::export;
use eframe::egui;
use spiteroom_ios_bridge::{native::NativeProvider, Request};
use std::{
    collections::HashSet,
    ffi::c_char,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
};
use tempfile::TempDir;

#[path = "export_handoff.rs"]
mod handoff;
use handoff::{Destination, Handoff, Outcome};

#[derive(Default)]
pub(super) struct BatchExport {
    options: Option<Items>,
    pending: Option<Items>,
    flight: Option<Flight>,
    result: Option<Result<Report, String>>,
    quality: u8,
    save_error: Option<String>,
    choosing_destination: bool,
}

struct Flight {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    result: mpsc::Receiver<Result<Report, String>>,
}
impl Drop for Flight {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Progress {
    total: usize,
    finished: usize,
    fraction: f32,
    bytes: u64,
}

struct Report {
    folder: TempDir,
    handoff: Handoff,
    paths: Vec<PathBuf>,
    errors: Vec<(String, String)>,
    cancelled: bool,
    total: usize,
}

type Items = Vec<Result<CatalogPhoto, (String, String)>>;

fn render_item(
    source: &CatalogPhoto,
    request: &Request,
    cancel: &AtomicBool,
    quality: u8,
    progress: impl Fn(f32) + Sync,
) -> Result<(export::Output, String), String> {
    let catalog =
        rpe_catalog::v2_choice::connect(source.catalog_path()).map_err(|e| e.to_string())?;
    let edit = catalog
        .get(source.asset.id)
        .map_err(|e| e.to_string())?
        .ok_or("Photo is unavailable.")?;
    let settings = edit.develop;
    drop(catalog);
    let lease = source.resolve_until(NativeProvider, request.clone(), || {
        cancel.load(Ordering::Relaxed)
    })?;
    if cancel.load(Ordering::Relaxed) {
        return Err("Export cancelled".into());
    }
    let denoise_source = crate::render_denoise::Source::new(
        lease.path(),
        Some(source.catalog_path()),
        source.asset.frame_index,
    );
    let raw = Arc::new(
        rpe_core::raw::decode_editable(lease.path(), source.asset.frame_index as usize)
            .map_err(|e| e.to_string())?,
    );
    if cancel.load(Ordering::Relaxed) {
        return Err("Export cancelled".into());
    }
    let renderer =
        rpe_catalog::dcp::renderer_for(Some(source.catalog_path()), &raw, lease.path(), &settings)
            .map_err(|e| e.to_string())?;
    let filename = lease
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Photo")
        .to_owned();
    let output = export::render(
        &renderer,
        &raw,
        &settings,
        Some(&denoise_source),
        "photo.jpg",
        quality,
        cancel,
        progress,
    )?;
    Ok((output, filename))
}

fn run(
    items: Items,
    request: Request,
    cancel: &AtomicBool,
    quality: u8,
    progress: &Mutex<Progress>,
) -> Result<Report, String> {
    let root = export::export_root();
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let folder = tempfile::Builder::new()
        .prefix("job-")
        .tempdir_in(&root)
        .map_err(|e| e.to_string())?;
    let mut report = Report {
        folder,
        handoff: Handoff::default(),
        paths: Vec::new(),
        errors: Vec::new(),
        cancelled: false,
        total: items.len(),
    };
    let mut names = HashSet::new();
    for item in items {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        match item {
            Ok(source) => {
                let rendered = render_item(&source, &request, cancel, quality, |fraction| {
                    progress.lock().unwrap().fraction = fraction
                })
                .and_then(|(output, filename)| {
                    let bytes = output.path().metadata().map_err(|e| e.to_string())?.len();
                    let destination = export::stage::publish(
                        output.path(),
                        report.folder.path(),
                        &filename,
                        source.asset.frame_index,
                        &mut names,
                    )?;
                    Ok((bytes, destination))
                });
                match rendered {
                    Ok((bytes, destination)) => {
                        report.paths.push(destination);
                        progress.lock().unwrap().bytes += bytes;
                    }
                    Err(_) if cancel.load(Ordering::Relaxed) => {
                        report.cancelled = true;
                        break;
                    }
                    Err(error) => report.errors.push((source.display_name(), error)),
                }
            }
            Err(error) => report.errors.push(error),
        }
        let mut progress = progress.lock().unwrap();
        progress.finished += 1;
        progress.fraction = 0.0;
    }
    Ok(report)
}

impl EmptyApp {
    pub(super) fn export_button(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                self.selection.len() > 0,
                egui::Button::new("Export").min_size(egui::vec2(72.0, 44.0)),
            )
            .clicked()
        {
            let Some(catalog) = &self.catalog else {
                return;
            };
            self.batch_export.options = Some(
                self.assets
                    .iter()
                    .filter(|asset| self.selection.contains(&asset.id))
                    .map(|asset| {
                        CatalogPhoto::new(catalog, asset.clone(), &self.registry)
                            .map_err(|error| (asset.filename.clone(), error))
                    })
                    .collect(),
            );
            self.batch_export.quality = 90;
        }
    }
}

impl BatchExport {
    pub(super) fn active(&self) -> bool {
        self.options.is_some()
            || self.pending.is_some()
            || self.flight.is_some()
            || self.result.is_some()
            || super::super::export::sharing_export()
    }

    pub(super) fn poll(&mut self, _ctx: &egui::Context, idle: bool) {
        if self.choosing_destination {
            extern "C" {
                fn spiteroom_take_export_destination_result() -> std::ffi::c_int;
            }
            let status = unsafe { spiteroom_take_export_destination_result() };
            let Some(Ok(report)) = &mut self.result else {
                self.choosing_destination = false;
                return;
            };
            let Some(outcome) = report.handoff.finish(&mut report.folder, status) else {
                return;
            };
            match outcome {
                Outcome::Completed => {
                    self.result = None;
                    self.save_error = None;
                }
                Outcome::Retry(message) => self.save_error = message.map(str::to_owned),
            }
            self.choosing_destination = false;
        }
        if idle && self.pending.is_some() {
            let Some(request) = crate::lifecycle::request() else {
                return;
            };
            let items = self.pending.take().unwrap();
            let quality = self.quality;
            let cancel = Arc::new(AtomicBool::new(false));
            request.bind_cancellation(&cancel);
            let progress = Arc::new(Mutex::new(Progress {
                total: items.len(),
                ..Default::default()
            }));
            let (sender, result) = mpsc::channel();
            let worker_cancel = cancel.clone();
            let worker_progress = progress.clone();
            let thread = std::thread::Builder::new()
                .name("batch-export".into())
                .spawn(move || {
                    let _ = sender.send(run(
                        items,
                        request,
                        &worker_cancel,
                        quality,
                        &worker_progress,
                    ));
                });
            if let Err(error) = thread {
                self.result = Some(Err(error.to_string()));
            } else {
                self.flight = Some(Flight {
                    cancel,
                    progress,
                    result,
                });
            }
        }
        if let Some(flight) = &self.flight {
            let result = match flight.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => Err("Export interrupted.".into()),
            };
            self.flight = None;
            self.result = Some(result);
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) {
        use crate::app::tablet;
        if self.choosing_destination {
            return;
        }
        if let Some(items) = &self.options {
            let count = items.len();
            let response = tablet::dialog("batch-export-options", ctx).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading(format!("Export {}", photo_count(count)));
                ui.label("Full-size JPEGs · embedded sRGB profile");
                ui.label("Original metadata will be omitted.");
                ui.horizontal(|ui| {
                    let label = ui.label("Quality");
                    ui.add(egui::Slider::new(&mut self.quality, 1..=100))
                        .labelled_by(label.id);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let start = ui
                        .add_sized([120.0, 44.0], egui::Button::new("Continue"))
                        .clicked();
                    let cancel = cancel_button(ui);
                    (start, cancel)
                })
                .inner
            });
            if response.inner.0 {
                self.pending = self.options.take();
            } else if response.inner.1 || response.should_close() {
                self.options = None;
            }
        }
        if self.pending.is_some() {
            tablet::dialog("batch-export-wait", ctx).show(ctx, |ui| {
                ui.heading("Preparing export");
                if cancel_button(ui) || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                    self.pending = None;
                }
            });
        }
        if let Some(flight) = &self.flight {
            tablet::dialog("batch-export-progress", ctx).show(ctx, |ui| {
                ui.set_width(320.0);
                ui.heading(if flight.cancel.load(Ordering::Relaxed) {
                    "Cancelling export"
                } else {
                    "Exporting photos"
                });
                let progress = flight.progress.lock().unwrap();
                ui.label(format!(
                    "{} of {} photos",
                    progress.finished, progress.total
                ));
                ui.add(
                    egui::ProgressBar::new(
                        (progress.finished as f32 + progress.fraction)
                            / progress.total.max(1) as f32,
                    )
                    .show_percentage(),
                );
                ui.label(format!(
                    "{:.1} MB prepared in temporary storage",
                    progress.bytes as f64 / 1_000_000.0
                ));
                drop(progress);
                if ui
                    .add_enabled_ui(!flight.cancel.load(Ordering::Relaxed), cancel_button)
                    .inner
                    || ctx.input(|input| input.key_pressed(egui::Key::Escape))
                {
                    flight.cancel.store(true, Ordering::Relaxed);
                }
            });
        }
        if let Some(result) = &self.result {
            let mut destination = None;
            let response = tablet::dialog("batch-export-result", ctx).show(ctx, |ui| {
                ui.set_width(320.0);
                match result {
                    Ok(report) => {
                        ui.heading(if report.cancelled {
                            "Export cancelled"
                        } else {
                            "Export prepared"
                        });
                        ui.label(format!("{} ready", jpeg_count(report.paths.len())));
                        if report.cancelled {
                            ui.label(format!(
                                "{} skipped",
                                photo_count(
                                    report
                                        .total
                                        .saturating_sub(report.paths.len() + report.errors.len())
                                )
                            ));
                        }
                        if !report.errors.is_empty() {
                            ui.label(format!(
                                "{} could not be exported",
                                photo_count(report.errors.len())
                            ));
                            egui::ScrollArea::vertical()
                                .max_height(220.0)
                                .show(ui, |ui| {
                                    for (name, error) in &report.errors {
                                        ui.label(format!("{name}: {error}"));
                                    }
                                });
                        }
                        if let Some(error) = &self.save_error {
                            ui.label(error);
                        }
                        if !report.paths.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_sized([140.0, 44.0], egui::Button::new("Save to Files"))
                                    .clicked()
                                {
                                    destination = Some(Destination::Files);
                                }
                                if ui
                                    .add_sized([140.0, 44.0], egui::Button::new("Share JPEGs"))
                                    .clicked()
                                {
                                    destination = Some(Destination::Share);
                                }
                            });
                        }
                    }
                    Err(error) => {
                        ui.heading("Export unavailable");
                        ui.label(error);
                    }
                }
                let discard = result.as_ref().is_ok_and(|report| !report.paths.is_empty());
                let label = if discard { "Discard" } else { "Close" };
                let mut button = egui::Button::new(label);
                if discard {
                    button =
                        button.stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(180, 76, 76)));
                }
                ui.add_sized([88.0, 44.0], button).clicked()
            });
            if let Some(destination) = destination {
                let Ok(report) = self.result.as_mut().unwrap() else {
                    return;
                };
                match present_destination(report, destination) {
                    Ok(()) => {
                        self.choosing_destination = true;
                        self.save_error = None;
                    }
                    Err(error) => self.save_error = Some(error),
                }
            } else if response.inner
                || (response.should_close()
                    && !result.as_ref().is_ok_and(|report| !report.paths.is_empty()))
            {
                self.result = None;
                self.save_error = None;
            }
        }
    }
}

fn photo_count(count: usize) -> String {
    format!("{count} {}", if count == 1 { "photo" } else { "photos" })
}

fn jpeg_count(count: usize) -> String {
    format!("{count} {}", if count == 1 { "JPEG" } else { "JPEGs" })
}

fn cancel_button(ui: &mut egui::Ui) -> bool {
    ui.add_sized(
        [88.0, 44.0],
        egui::Button::new("Cancel")
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(180, 76, 76))),
    )
    .clicked()
}

fn present_destination(report: &mut Report, destination: Destination) -> Result<(), String> {
    extern "C" {
        fn spiteroom_publish_exports(
            paths: *const *const c_char,
            count: usize,
            share: bool,
        ) -> bool;
    }
    report.handoff.present(
        &mut report.folder,
        &report.paths,
        destination,
        |paths, share| unsafe { spiteroom_publish_exports(paths.as_ptr(), paths.len(), share) },
    )
}
