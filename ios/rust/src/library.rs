use crate::{
    catalog_session::{self, CatalogPhoto},
    file_registry::{PhotoSource, Registry},
    gallery_thumbs::{self, Thumbnails},
    render::RenderWorker,
};
use std::{
    ffi::{c_char, CStr},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use eframe::egui;
use rpe_catalog::{AssetId, Catalog, PhotoSummary};

#[path = "library_cull.rs"]
mod cull;
#[path = "gallery_grid.rs"]
mod grid;
#[path = "library_import.rs"]
mod library_import;
#[path = "gallery_selection.rs"]
mod selection;
use library_import::Imports;

use super::{edit_history::EditHistory, tablet, PreviewApp};
use crate::files::{self, Mode};

pub struct EmptyApp {
    catalog: Option<Rc<Catalog>>,
    assets: Vec<PhotoSummary>,
    unresolved_legacy: Vec<PhotoSource>,
    registry: Arc<Registry>,
    registry_path: Option<PathBuf>,
    imports: Imports,
    error: Option<String>,
    preview: Option<PreviewApp>,
    retiring: Option<RenderWorker>,
    thumbs: Thumbnails<CatalogPhoto>,
    selection: selection::Selection<AssetId>,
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
        let needs_reconcile = !unresolved_legacy.is_empty()
            || path
                .as_ref()
                .and_then(|path| path.parent())
                .is_some_and(|root| root.join(crate::card_copy::ORIGINALS).exists());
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
            imports: Imports::new(needs_reconcile),
            error,
            preview,
            retiring: None,
            thumbs: Thumbnails::new(Arc::new(gallery_thumbs::decode)),
            selection: selection::Selection::default(),
        }
    }

    fn finish_import(&mut self) {
        let Some(result) = self.imports.finish() else {
            return;
        };
        self.error = result.error;
        // Even a cancelled import may have committed earlier complete files.
        // Reload both stores, without rolling back their durable state.
        if let Some(path) = &self.registry_path {
            match Registry::load(path) {
                Ok(registry) => self.registry = Arc::new(registry),
                Err(error) => self.error = Some(error),
            }
        }
        self.thumbs.reset();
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

impl eframe::App for EmptyApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(selection) = files::take_selection() {
            self.error = selection.error.clone();
            self.imports.select(selection);
        }
        self.finish_import();
        if self.preview.is_none() {
            if let (Some(path), Some(request)) =
                (self.registry_path.clone(), crate::lifecycle::request())
            {
                self.imports
                    .start(path, Arc::clone(&self.registry), request, ctx);
            }
        }
        if self.retiring.as_ref().is_some_and(RenderWorker::finished) {
            self.retiring = None;
        }
        if let Some(preview) = &mut self.preview {
            self.thumbs.update(ctx, None, &[], |_| None);
            if self.retiring.is_none() && self.thumbs.idle() {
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
                    if let Some(source) = &preview.source {
                        self.thumbs.invalidate(source.asset.id);
                    }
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
                let ready = self.registry_path.is_some() && self.imports.ready();
                ui.add_enabled_ui(ready, |ui| self.gallery_header(ui));
                self.imports.show(ui, ready);
                if let Some(error) = &self.error {
                    ui.label(error);
                }
                self.show_assets(ui, ready);
            });
    }
}

impl EmptyApp {
    fn gallery_header(&mut self, ui: &mut egui::Ui) {
        let mut change = None;
        let compact = ui.available_width() < 520.0;
        ui.horizontal(|ui| {
            ui.heading("Photos");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.selection.active() {
                    if ui
                        .add_sized([92.0, 44.0], egui::Button::new("Done"))
                        .clicked()
                    {
                        self.selection.done();
                    }
                    if !compact {
                        change = cull::controls(ui, self.selection.len());
                    }
                    ui.label(format!("{} selected", self.selection.len()));
                } else if ui
                    .add_sized([92.0, 44.0], egui::Button::new("Select"))
                    .clicked()
                {
                    self.selection.enter();
                }
            });
        });
        if compact && self.selection.active() {
            ui.horizontal_wrapped(|ui| {
                change = cull::controls(ui, self.selection.len());
            });
        }
        if let (Some(change), Some(catalog)) = (change, self.catalog.as_ref()) {
            if let Err(error) = cull::apply(catalog, &self.selection, change) {
                self.error = Some(error.to_string());
            }
            self.refresh_assets();
        }
    }

    fn show_assets(&mut self, ui: &mut egui::Ui, ready: bool) {
        if !self.unresolved_legacy.is_empty() {
            ui.collapsing("Reconnect photos", |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("reconnect-photos")
                    .max_height(150.0)
                    .show_rows(ui, 44.0, self.unresolved_legacy.len(), |ui, rows| {
                        for index in rows {
                            let source = &self.unresolved_legacy[index];
                            if ui
                                .add_enabled(
                                    ready,
                                    egui::Button::new(if source.grant.managed {
                                        format!("Retry importing {}", source.name())
                                    } else {
                                        format!("Reconnect {}", source.name())
                                    })
                                    .min_size(egui::vec2(ui.available_width(), 44.0)),
                                )
                                .clicked()
                            {
                                if source.grant.managed {
                                    self.imports.retry_reconciliation();
                                } else {
                                    files::pick(source.grant.folder, Mode::Open);
                                }
                            }
                        }
                    });
            });
        }
        let (opened, wanted) = ui
            .add_enabled_ui(ready, |ui| {
                grid::show(
                    ui,
                    &self.assets,
                    &self.registry,
                    &mut self.thumbs,
                    &mut self.selection,
                )
            })
            .inner;
        let request = if ready && opened.is_none() && self.retiring.is_none() {
            crate::lifecycle::request()
        } else {
            None
        };
        let wanted_ids = wanted.iter().map(|photo| photo.id).collect::<Vec<_>>();
        let catalog = self.catalog.as_deref();
        let registry = &self.registry;
        self.thumbs.update(ui.ctx(), request, &wanted_ids, |id| {
            let photo = wanted.iter().find(|photo| photo.id == id)?;
            CatalogPhoto::new(catalog?, (*photo).clone(), registry).ok()
        });
        if let Some(id) = opened {
            self.open_photo(id);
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
