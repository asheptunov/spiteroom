use crate::{
    catalog_session::{self, CatalogPhoto},
    file_registry::{PhotoSource, Registry},
    render::RenderWorker,
};
use std::{
    collections::HashSet,
    ffi::{c_char, CStr},
    path::PathBuf,
    rc::Rc,
    sync::{
        mpsc::{self, Receiver},
        Arc,
    },
};

use eframe::egui;
use rpe_catalog::{AssetId, Catalog, PhotoSummary};

#[path = "library_cull.rs"]
mod cull;
use spiteroom_ios_bridge::Request;

use super::{edit_history::EditHistory, tablet, PreviewApp};
use crate::files::{self, Grant};

struct Import {
    result: Receiver<Result<Vec<String>, String>>,
}

pub struct EmptyApp {
    catalog: Option<Rc<Catalog>>,
    assets: Vec<PhotoSummary>,
    unresolved_legacy: Vec<PhotoSource>,
    registry: Arc<Registry>,
    registry_path: Option<PathBuf>,
    pending: Vec<Grant>,
    needs_reconcile: bool,
    importing: Option<Import>,
    error: Option<String>,
    preview: Option<PreviewApp>,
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
        let result = (|| {
            let path = path
                .as_ref()
                .ok_or("Photo library storage is unavailable.")?;
            let registry = Registry::load(path)?;
            let catalog = catalog_session::open_local(path)?;
            let assets = catalog_session::assets(&catalog)?;
            let unresolved_legacy = missing_registry_entries(&registry, &catalog)?;
            Ok::<_, String>((registry, Rc::new(catalog), assets, unresolved_legacy))
        })();
        let (registry, catalog, assets, unresolved_legacy, error) = match result {
            Ok((registry, catalog, assets, unresolved_legacy)) => {
                (registry, Some(catalog), assets, unresolved_legacy, None)
            }
            Err(error) => (
                Registry::default(),
                None,
                Vec::new(),
                Vec::new(),
                Some(error),
            ),
        };
        let needs_reconcile = !unresolved_legacy.is_empty();
        let preview = sample.map(|path| {
            let mut preview = PreviewApp::new(path, context);
            preview.can_go_back = true;
            preview
        });
        Self {
            catalog,
            assets,
            unresolved_legacy,
            registry: Arc::new(registry),
            registry_path: if error.is_none() { path } else { None },
            pending: Vec::new(),
            needs_reconcile,
            importing: None,
            error,
            preview,
            retiring: None,
        }
    }

    fn start_import(&mut self, ctx: &egui::Context) {
        let (Some(path), Some(request)) = (self.registry_path.clone(), crate::lifecycle::request())
        else {
            return;
        };
        if self.pending.is_empty() && !self.needs_reconcile {
            return;
        }
        self.needs_reconcile = false;
        let grants = std::mem::take(&mut self.pending);
        let registry = Arc::clone(&self.registry);
        let (sender, result) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = run_import(&path, &registry, grants, &request);
            let _ = sender.send(result);
            repaint.request_repaint();
        });
        self.importing = Some(Import { result });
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
        self.importing = None;
        self.error = match result {
            Ok(failures) if failures.is_empty() => None,
            Ok(failures) => Some(format!(
                "{} photo sources need attention. {}",
                failures.len(),
                failures[0]
            )),
            Err(error) => Some(error),
        };
        // Even a cancelled import may have committed earlier complete files.
        // Reload both stores, without rolling back their durable state.
        if let Some(path) = &self.registry_path {
            match Registry::load(path) {
                Ok(registry) => self.registry = Arc::new(registry),
                Err(error) => self.error = Some(error),
            }
        }
        self.refresh_assets();
    }

    fn refresh_assets(&mut self) {
        if let Some(catalog) = &self.catalog {
            match catalog_session::assets(catalog) {
                Ok(assets) => {
                    match missing_registry_entries(&self.registry, catalog) {
                        Ok(unresolved) => self.unresolved_legacy = unresolved,
                        Err(error) => self.error = Some(error),
                    }
                    self.assets = assets;
                }
                Err(error) => self.error = Some(error),
            }
        }
    }

    fn open_photo(&mut self, id: AssetId) {
        let Some(catalog) = self.catalog.as_ref().map(Rc::clone) else {
            return;
        };
        let asset = match catalog.get(id) {
            Ok(Some(asset)) => asset,
            Ok(None) => {
                self.error = Some("Photo is unavailable.".into());
                return;
            }
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        let photo = CatalogPhoto::new(&catalog, PhotoSummary::from(&asset), &self.registry);
        let result = photo.and_then(|photo| {
            let edits =
                EditHistory::from_catalog(catalog, &asset).map_err(|error| error.to_string())?;
            Ok(PreviewApp::from_source(photo, edits))
        });
        match result {
            Ok(preview) => self.preview = Some(preview),
            Err(error) => self.error = Some(error),
        }
    }
}

fn run_import(
    path: &std::path::Path,
    registry: &Registry,
    grants: Vec<Grant>,
    request: &Request,
) -> Result<Vec<String>, String> {
    let mut photos = Vec::new();
    for grant in grants {
        photos.extend(files::enumerate(grant, request)?);
    }
    let selected: HashSet<_> = photos.iter().map(|photo| photo.hash.clone()).collect();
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

impl eframe::App for EmptyApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(selection) = files::take_selection() {
            self.pending.extend(selection.grants);
            self.error = selection.error;
        }
        self.finish_import();
        if self.importing.is_none() && self.preview.is_none() {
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
                    preview.edits.commit();
                    if let Some(error) = preview.edits.error() {
                        self.error = Some(error.into());
                    }
                    if let Some(worker) = preview.worker.take() {
                        worker.shutdown();
                        self.retiring = Some(worker);
                    }
                    self.refresh_assets();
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
                        ui.label("Importing photos…");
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
                self.show_assets(ui, ready);
            });
    }
}

impl EmptyApp {
    fn show_assets(&mut self, ui: &mut egui::Ui, ready: bool) {
        let mut opened = None;
        let mut changed = false;
        let count = self.assets.len() + self.unresolved_legacy.len();
        let compact = ui.available_width() < 360.0;
        let row_height = if compact {
            88.0 + ui.spacing().item_spacing.y
        } else {
            44.0
        };
        egui::ScrollArea::vertical().show_rows(ui, row_height, count, |ui, rows| {
            for index in rows {
                let Some(asset) = self.assets.get(index) else {
                    let source = &self.unresolved_legacy[index - self.assets.len()];
                    if ui
                        .add_enabled(
                            ready,
                            egui::Button::new(format!("Reconnect {}", source.name()))
                                .min_size(egui::vec2(ui.available_width(), row_height)),
                        )
                        .clicked()
                    {
                        files::pick(source.grant.folder);
                    }
                    continue;
                };
                ui.add_enabled_ui(ready, |ui| {
                    let contents = |ui: &mut egui::Ui| {
                        let name_width = if compact {
                            ui.available_width()
                        } else {
                            ui.available_width() - 3.0 * (cull::WIDTH + ui.spacing().item_spacing.x)
                        };
                        let name = catalog_session::source_display_name(&self.registry, asset);
                        if ui
                            .add_sized([name_width.max(44.0), 44.0], egui::Button::new(name))
                            .clicked()
                        {
                            opened = Some(asset.id);
                        }
                        let mut controls = |ui: &mut egui::Ui| {
                            if let Some(catalog) = self.catalog.as_ref() {
                                match cull::show(ui, catalog, asset) {
                                    Ok(updated) => changed |= updated,
                                    Err(error) => self.error = Some(error.to_string()),
                                }
                            }
                        };
                        if compact {
                            ui.horizontal(controls);
                        } else {
                            controls(ui);
                        }
                    };
                    if compact {
                        ui.vertical(contents);
                    } else {
                        ui.horizontal(contents);
                    }
                });
            }
        });
        if changed {
            self.refresh_assets();
        }
        if let Some(asset) = opened {
            self.open_photo(asset);
        }
    }
}

fn missing_registry_entries(
    registry: &Registry,
    catalog: &Catalog,
) -> Result<Vec<PhotoSource>, String> {
    let known = catalog.hash_index().map_err(|error| error.to_string())?;
    Ok((0..registry.len())
        .map(|index| registry.photo(index))
        .filter(|source| !known.contains_key(&source.hash))
        .collect())
}
