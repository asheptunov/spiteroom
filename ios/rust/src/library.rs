use crate::{file_registry::Registry, render::RenderWorker};
use std::{
    ffi::{c_char, CStr},
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver},
        Arc,
    },
};

use eframe::egui;
use spiteroom_ios_bridge::Request;

use super::{edit_history::EditSessions, tablet, PreviewApp};
use crate::files::{self, Grant};

struct Import {
    request: Request,
    result: Receiver<Result<Registry, String>>,
}

pub struct EmptyApp {
    registry: Arc<Registry>,
    registry_path: Option<PathBuf>,
    pending: Vec<Grant>,
    importing: Option<Import>,
    error: Option<String>,
    preview: Option<PreviewApp>,
    edits: EditSessions,
    retiring: Option<RenderWorker>,
}

impl EmptyApp {
    pub fn new(sample: Option<PathBuf>, context: &eframe::CreationContext<'_>) -> Self {
        tablet::style(&context.egui_ctx);
        extern "C" {
            fn spiteroom_library_path() -> *const c_char;
        }
        let pointer = unsafe { spiteroom_library_path() };
        let path = (!pointer.is_null()).then(|| {
            PathBuf::from(
                unsafe { CStr::from_ptr(pointer) }
                    .to_string_lossy()
                    .into_owned(),
            )
        });
        let result = path
            .as_ref()
            .ok_or_else(|| "Photo library storage is unavailable.".to_owned())
            .and_then(|path| Registry::load(path));
        let error = result.as_ref().err().cloned();
        let preview = sample.map(|path| {
            let mut preview = PreviewApp::new(path, context);
            preview.can_go_back = true;
            preview
        });
        Self {
            registry: Arc::new(result.unwrap_or_default()),
            registry_path: if error.is_none() { path } else { None },
            pending: Vec::new(),
            importing: None,
            error,
            preview,
            edits: EditSessions::default(),
            retiring: None,
        }
    }

    fn start_import(&mut self, ctx: &egui::Context) {
        let (Some(path), Some(request)) = (self.registry_path.clone(), crate::lifecycle::request())
        else {
            return;
        };
        if self.pending.is_empty() {
            return;
        }
        let grants = std::mem::take(&mut self.pending);
        let registry = Arc::clone(&self.registry);
        let worker_request = request.clone();
        let (sender, result) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let mut photos = Vec::new();
                for grant in grants {
                    photos.extend(files::enumerate(grant, &worker_request)?);
                }
                if worker_request.cancelled() {
                    return Err("Import interrupted".into());
                }
                registry.prepare(&path, photos)
            })();
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.importing = Some(Import { request, result });
    }

    fn finish_import(&mut self) {
        let Some(import) = &self.importing else {
            return;
        };
        let result = match import.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Import interrupted".into()),
        };
        let import = self.importing.take().unwrap();
        if let Some(path) = &self.registry_path {
            let committed = import.request.complete(result, |result| match result {
                Ok(registry) => match Registry::commit(path) {
                    Ok(()) => self.registry = Arc::new(registry),
                    Err(error) => self.error = Some(error),
                },
                Err(error) => self.error = Some(error),
            });
            if !committed {
                let _ = std::fs::remove_file(path.with_extension("tmp"));
                self.error = Some("Import interrupted. Open the photos again.".into());
            }
        }
    }
}

impl eframe::App for EmptyApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(selection) = files::take_selection() {
            self.pending.extend(selection.grants);
            self.error = selection.error;
        }
        self.finish_import();
        if self.importing.is_none() {
            self.start_import(ctx);
        }
        if self.retiring.as_ref().is_some_and(RenderWorker::finished) {
            self.retiring = None;
        }
        if self.retiring.is_none() {
            if let Some(preview) = &mut self.preview {
                preview.logic(ctx, frame);
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Some(preview) = &mut self.preview {
            preview.ui(ui, frame);
            if preview.go_back {
                if let Some(mut preview) = self.preview.take() {
                    if let Some(worker) = preview.worker.take() {
                        worker.shutdown();
                        self.retiring = Some(worker);
                    }
                    if let Some(source) = preview.source.take() {
                        self.edits
                            .close(source.hash, std::mem::take(&mut preview.edits));
                    }
                }
            }
            return;
        }
        egui::Frame::central_panel(ui.style())
            .inner_margin(24)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.heading("Photos");
                let ready = self.registry_path.is_some() && self.importing.is_none();
                ui.add_enabled_ui(ready, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .add_sized([140.0, 44.0], egui::Button::new("Open folder"))
                            .clicked()
                        {
                            files::pick(true);
                        }
                        if ui
                            .add_sized([140.0, 44.0], egui::Button::new("Open photos"))
                            .clicked()
                        {
                            files::pick(false);
                        }
                    });
                });
                ui.label("Open photos from Files without copying originals.");
                if self.importing.is_some() || !self.pending.is_empty() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Finding photos…");
                        let cancel = egui::Button::new("Cancel")
                            .stroke(egui::Stroke::new(1.0, egui::Color32::LIGHT_RED));
                        if ui.add_sized([82.0, 44.0], cancel).clicked() {
                            self.pending.clear();
                            crate::lifecycle::lifecycle().cancel();
                        }
                    });
                }
                if let Some(error) = &self.error {
                    ui.label(error);
                }
                egui::ScrollArea::vertical().show_rows(
                    ui,
                    44.0,
                    self.registry.len(),
                    |ui, rows| {
                        for index in rows {
                            let photo = self.registry.photo(index);
                            let label = if photo.grant.folder {
                                format!("{} · {}", photo.grant.name, photo.relative.display())
                            } else {
                                photo.name().to_owned()
                            };
                            if ui
                                .add_sized([ui.available_width(), 44.0], egui::Button::new(label))
                                .clicked()
                            {
                                let edits = self.edits.open(&photo.hash);
                                self.preview = Some(PreviewApp::from_source(photo, edits));
                            }
                        }
                    },
                );
            });
    }
}
