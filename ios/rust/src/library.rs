use crate::{
    catalog_session::{self, CatalogPhoto},
    file_registry::{PhotoSource, Registry},
    gallery_thumbs::{self, Thumbnails},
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
#[path = "gallery_filters.rs"]
mod filters;
#[path = "gallery_grid.rs"]
mod grid;
#[path = "library_navigation.rs"]
mod navigation;
#[path = "gallery_organization.rs"]
mod organization;
#[path = "gallery_scopes.rs"]
mod scopes;
#[path = "gallery_selection.rs"]
mod selection;
use spiteroom_ios_bridge::Request;

use super::{develop_navigation, tablet, PreviewApp};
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
    thumbs: Thumbnails<CatalogPhoto>,
    selection: selection::Selection<AssetId>,
    browse: filters::Browse,
    organization: organization::Organization,
    scope_assets: usize,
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
        let scope_assets = assets.len();
        let mut organization = organization::Organization::default();
        let mut error = error;
        if let Some(catalog) = &catalog {
            if let Err(problem) = organization.reload(catalog) {
                error = Some(problem.to_string());
            }
        }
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
            thumbs: Thumbnails::new(Arc::new(gallery_thumbs::decode)),
            selection: selection::Selection::default(),
            browse: filters::Browse::default(),
            organization,
            scope_assets,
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
        self.thumbs.reset();
        if let Some(catalog) = &self.catalog {
            match missing_registry_entries(&self.registry, catalog) {
                Ok(unresolved) => self.unresolved_legacy = unresolved,
                Err(error) => self.error = Some(error),
            }
            if let Err(error) = self.organization.reload(catalog) {
                self.error = Some(error.to_string());
            }
        }
        self.browse.invalidate();
        self.refresh_assets();
    }

    fn refresh_assets(&mut self) {
        if let Some(catalog) = &self.catalog {
            match self
                .browse
                .query(catalog, &self.registry)
                .map_err(|error| error.to_string())
            {
                Ok(mut assets) => {
                    self.scope_assets = self
                        .organization
                        .index
                        .filter(&self.organization.scope, &mut assets);
                    let visible = assets.iter().map(|photo| photo.id).collect::<HashSet<_>>();
                    self.selection.retain(|id| visible.contains(id));
                    self.assets = assets;
                }
                Err(error) => self.error = Some(error),
            }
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
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::gestures::append_key_events(raw);
        if let Some(preview) = &mut self.preview {
            preview.raw_input_hook(ctx, raw);
        } else {
            crate::gestures::route_trackpad(ctx, raw, None);
        }
    }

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
        if let Some(preview) = &mut self.preview {
            self.thumbs.update(ctx, None, &[], |_| None);
            if self.retiring.is_none() && self.thumbs.idle() {
                preview.logic(ctx, frame);
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.preview.is_some() {
            let neighbors = self
                .preview
                .as_ref()
                .and_then(|preview| preview.source.as_ref())
                .map(|source| {
                    develop_navigation::neighbors(
                        self.assets.iter().map(|asset| asset.id),
                        source.asset.id,
                    )
                });
            let preview = self.preview.as_mut().unwrap();
            preview.navigation = neighbors.as_ref().map(|neighbors| neighbors.availability());
            preview.ui(ui, frame);
            if preview.go_back {
                preview.go_back = false;
                self.close_photo();
            } else if !preview.navigation_steps.is_empty() {
                if let Some(source) = &preview.source {
                    let ids = self.assets.iter().map(|asset| asset.id).collect::<Vec<_>>();
                    if let Some(id) = develop_navigation::step_sequence(
                        &ids,
                        source.asset.id,
                        preview.navigation_steps.drain(..),
                    ) {
                        self.open_photo(id);
                    }
                }
            }
            return;
        }
        egui::Frame::central_panel(ui.style())
            .inner_margin(24)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                let ready = self.registry_path.is_some() && self.importing.is_none();
                ui.add_enabled_ui(ready, |ui| self.gallery_header(ui));
                ui.add_enabled_ui(ready, |ui| {
                    ui.horizontal(|ui| {
                        let width = ((ui.available_width() - ui.spacing().item_spacing.x) * 0.5)
                            .clamp(44.0, 140.0);
                        if ui
                            .add_sized([width, 44.0], egui::Button::new("Open folder"))
                            .clicked()
                        {
                            files::pick(true);
                        }
                        if ui
                            .add_sized([width, 44.0], egui::Button::new("Open photos"))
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
                let organization_change = ui
                    .add_enabled_ui(ready, |ui| {
                        let Some(catalog) = self.catalog.as_ref() else {
                            return organization::ScopeChange::default();
                        };
                        match self.organization.show(ui, catalog, &self.selection) {
                            Ok(changed) => changed,
                            Err(error) => {
                                self.error = Some(error.to_string());
                                organization::ScopeChange::default()
                            }
                        }
                    })
                    .inner;
                let scope_changed = organization_change.scope;
                if organization_change.contents {
                    self.browse.invalidate();
                }
                let browse_changed = ui.add_enabled_ui(ready, |ui| self.browse.show(ui)).inner;
                if browse_changed || scope_changed || organization_change.contents {
                    self.refresh_assets();
                }
                if self.assets.is_empty() && self.browse.is_filtered() {
                    ui.label("No photos match your filters.");
                } else if self.assets.is_empty() && self.organization.scope != scopes::Scope::All {
                    ui.label("No photos in this library view.");
                }
                if self.browse.is_filtered() {
                    ui.label(format!(
                        "{} of {} photos",
                        self.assets.len(),
                        self.scope_assets
                    ));
                } else {
                    ui.label(format!("{} photos", self.assets.len()));
                }
                self.show_assets(ui, ready, browse_changed || scope_changed);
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
            self.browse.invalidate();
            self.refresh_assets();
        }
    }

    fn show_assets(&mut self, ui: &mut egui::Ui, ready: bool, reset_scroll: bool) {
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
                                    egui::Button::new(format!("Reconnect {}", source.name()))
                                        .min_size(egui::vec2(ui.available_width(), 44.0)),
                                )
                                .clicked()
                            {
                                files::pick(source.grant.folder);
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
                    reset_scroll,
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
