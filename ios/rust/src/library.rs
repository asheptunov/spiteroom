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
    sync::Arc,
};

use eframe::egui;
use rpe_catalog::{AssetId, Catalog, PhotoSummary};

#[path = "library_backup.rs"]
mod backup;
#[path = "library_export.rs"]
mod batch_export;
#[path = "gallery_compare.rs"]
mod compare;
#[path = "library_copy.rs"]
mod copy;
use super::{cull, keyboard};
#[path = "gallery_filters.rs"]
mod filters;
#[path = "gallery_grid.rs"]
mod grid;
#[path = "library_inspection.rs"]
mod inspection;
#[path = "library_import.rs"]
mod library_import;
#[path = "library_navigation.rs"]
mod navigation;
#[path = "gallery_organization.rs"]
mod organization;
#[path = "library_info.rs"]
mod photo_info;
#[path = "gallery_review.rs"]
mod review;
#[path = "gallery_scopes.rs"]
mod scopes;
#[path = "gallery_selection.rs"]
mod selection;
use library_import::Imports;

use super::{develop_navigation, edit_clipboard, tablet, PreviewApp};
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
    scope_options: super::scopes::Options,
    info: super::photo_info::InfoDialog,
    proof_session: super::proof::Proof,
    retiring: Option<RenderWorker>,
    thumbs: Thumbnails<CatalogPhoto>,
    selection: selection::Selection<AssetId>,
    paste_history: Vec<edit_clipboard::Pasted>,
    paste_pending: bool,
    browse: filters::Browse,
    organization: organization::Organization,
    scope_assets: usize,
    batch_export: batch_export::BatchExport,
    copy_originals: copy::CopyOriginals,
    inspection: Option<inspection::Inspection>,
    inspection_thumbs: Thumbnails<CatalogPhoto>,
    settings: super::app_settings::Settings,
    recovery_conflict: Option<(PathBuf, String)>,
    recovery_read: Option<(
        PathBuf,
        std::sync::mpsc::Receiver<crate::pending_journal::ReadResult>,
    )>,
    backups: backup::CatalogBackups,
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
            crate::local_rename::resume(path)?;
            crate::local_backup::resume_restore(path).map_err(|error| error.to_string())?;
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
        let scope_assets = assets.len();
        let mut organization = organization::Organization::default();
        let mut error = error;
        if let Some(catalog) = &catalog {
            if let Err(problem) = organization.reload(catalog) {
                error = Some(problem.to_string());
            }
        }
        let settings = super::app_settings::Settings::new(
            &context.egui_ctx,
            path.as_ref().map(|p| p.with_file_name("interface-size")),
        );
        let mut app = Self {
            catalog,
            assets,
            unresolved_legacy,
            registry: Arc::new(registry),
            registry_path: if error.is_none() { path } else { None },
            imports: Imports::new(needs_reconcile),
            error,
            preview,
            scope_options: Default::default(),
            info: Default::default(),
            proof_session: Default::default(),
            retiring: None,
            thumbs: Thumbnails::new(Arc::new(gallery_thumbs::decode)),
            selection: selection::Selection::default(),
            paste_history: Vec::new(),
            paste_pending: false,
            browse: filters::Browse::default(),
            organization,
            scope_assets,
            batch_export: Default::default(),
            copy_originals: Default::default(),
            inspection: None,
            inspection_thumbs: Thumbnails::with_capacity(
                Arc::new(gallery_thumbs::decode_comparison),
                2,
            ),
            settings,
            recovery_conflict: None,
            recovery_read: None,
            backups: Default::default(),
        };
        if app.preview.is_none() {
            app.recover_edit();
        }
        app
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

impl eframe::App for EmptyApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::gestures::append_key_events(raw);
        // Keep ordinary key/text events for the confirmation's filename field,
        // focus and dismissal. No shortcut-capture or review routing may run
        // behind a pending catalog confirmation or its exclusive worker.
        if self.backups.confirming() || self.backups.active() {
            crate::gestures::route_trackpad(ctx, raw, None);
            return;
        }
        if let Some(preview) = &mut self.preview {
            preview.handle_input(ctx, raw, &self.settings.shortcuts.bindings);
        } else {
            if self.settings.open {
                self.settings.shortcuts.capture(raw);
            } else if let Some(inspection::Inspection::Review(review)) = &mut self.inspection {
                review.raw_input(ctx, raw, &self.settings.shortcuts.bindings);
            }
            crate::gestures::route_trackpad(ctx, raw, None);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll_recovery();
        self.settings.apply_motion(ctx);
        if let Some(selection) = files::take_selection() {
            self.error = selection.error.clone();
            self.imports.select(selection);
        }
        self.finish_import();
        if self.preview.is_none() && self.proof_session.work_pending() {
            self.proof_session.poll(ctx);
        }
        self.poll_backups(ctx);
        let in_gallery = self.preview.is_none() && self.inspection.is_none();
        self.batch_export.poll(
            ctx,
            in_gallery
                && self.thumbs.idle()
                && self.inspection_thumbs.idle()
                && self.retiring.is_none(),
        );
        self.copy_originals.poll(
            in_gallery
                && self.thumbs.idle()
                && self.inspection_thumbs.idle()
                && self.retiring.is_none()
                && self.imports.ready()
                && !self.backups.running()
                && !self.proof_session.work_pending(),
        );
        if in_gallery
            && self.recovery_ready()
            && self.inspection_thumbs.idle()
            && !self.batch_export.active()
            && !self.backups.running()
            && !self.copy_originals.active()
        {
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
            self.inspection_thumbs.update(ctx, None, &[], |_| None);
            if self.retiring.is_none() && self.thumbs.idle() && self.inspection_thumbs.idle() {
                preview.logic(ctx, frame);
            }
        }
        files::set_drop_enabled(self.drop_ready());
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.take_resolved_leave() {
            ui.ctx().request_repaint();
            return;
        }
        if self.preview.is_some() {
            let order = match &self.inspection {
                Some(inspection::Inspection::Compare(pair)) => pair.ids.to_vec(),
                _ => self.assets.iter().map(|asset| asset.id).collect(),
            };
            let neighbors = self
                .preview
                .as_ref()
                .and_then(|preview| preview.source.as_ref())
                .map(|source| {
                    develop_navigation::neighbors(order.iter().copied(), source.asset.id)
                });
            let preview = self.preview.as_mut().unwrap();
            preview.navigation = neighbors.as_ref().map(|neighbors| neighbors.availability());
            preview.ui(ui, frame);
            if preview.ready_leave.is_some() {
                self.take_resolved_leave();
            } else if preview.go_back {
                preview.go_back = false;
                self.close_photo();
            } else if !preview.navigation_steps.is_empty() {
                if let Some(source) = &preview.source {
                    let ids = order;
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
        if self.inspection.is_some() {
            self.show_inspection(ui);
            return;
        }
        self.inspection_thumbs.update(ui.ctx(), None, &[], |_| None);
        egui::Frame::central_panel(ui.style())
            .inner_margin(24)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                if self.info.is_open()
                    || self.settings.open
                    || self.backups.confirming()
                    || !self.recovery_ready()
                {
                    ui.disable();
                }
                let ready = self.gallery_ready();
                self.gallery_header(ui, ready);
                self.imports.show(ui, ready);
                if !self.settings.open {
                    if self.backups.active() {
                        self.backups.show_progress(ui);
                    } else {
                        self.backups.show_notice(ui);
                    }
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
                self.batch_export.show(ui.ctx());
                self.copy_originals.show(ui.ctx());
            });
        if self.settings.open && self.recovery_ready() {
            let ready = self.backup_ready();
            let path = self.registry_path.as_deref();
            self.settings.show(ui.ctx(), self.catalog.is_some(), |ui| {
                self.backups.show(ui, path, ready)
            });
        }
        if self.recovery_ready() {
            let ready = self.backup_ready();
            self.backups.show_confirmation(
                ui.ctx(),
                ready,
                tablet::dialog("catalog-restore-confirm", ui.ctx()),
            );
        }
        if self.recovery_read.is_some() {
            tablet::dialog("read-recovery", ui.ctx()).show(ui.ctx(), |ui| {
                ui.heading("Recovering edit");
                ui.spinner();
            });
        } else if crate::pending_journal::clearing() {
            super::pending_edit::cleanup_dialog(ui.ctx());
        } else if let Some((path, problem)) = &self.recovery_conflict {
            let response = tablet::dialog("recovery-conflict", ui.ctx()).show(ui.ctx(), |ui| {
                ui.set_width(340.0_f32.min((ui.ctx().content_rect().width() - 48.0).max(200.0)));
                ui.heading("Recovered edit unavailable");
                ui.label(problem);
                ui.label(
                    "Retry reading the recovery file, or discard the recovered edit to continue.",
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(
                            egui::Button::new("Discard recovery file")
                                .stroke(egui::Stroke::new(1., egui::Color32::LIGHT_RED)),
                        )
                        .clicked()
                    {
                        return Some(false);
                    }
                    if ui.button("Retry").clicked() {
                        return Some(true);
                    }
                    None
                })
                .inner
            });
            if let Some(retry) = response.inner {
                if retry {
                    self.recover_edit();
                } else {
                    crate::pending_journal::start_clear(path.clone(), false);
                    self.recovery_conflict = None;
                }
            }
        } else if self.info.show(ui.ctx()) {
            self.browse.invalidate();
            self.refresh_assets();
        }
        files::set_drop_enabled(self.drop_ready());
    }
}

impl EmptyApp {
    fn recovery_ready(&self) -> bool {
        self.recovery_read.is_none()
            && self.recovery_conflict.is_none()
            && !crate::pending_journal::clearing()
    }
    fn gallery_ready(&self) -> bool {
        self.recovery_ready()
            && self.preview.is_none()
            && self.inspection.is_none()
            && self.registry_path.is_some()
            && self.catalog.is_some()
            && !self.backups.active()
            && self.imports.ready()
            && !files::busy()
            && !self.batch_export.active()
            && !self.copy_originals.active()
    }

    fn drop_ready(&self) -> bool {
        self.gallery_ready()
            && !self.info.is_open()
            && !self.settings.open
            && !self.backups.confirming()
            && !self.organization.modal_open()
            && !self.paste_pending
            && crate::lifecycle::request().is_some()
    }

    fn gallery_header(&mut self, ui: &mut egui::Ui, ready: bool) {
        let width = ui.available_width();
        let compact = width < 1240.0;
        let review_inline = width >= 420.0;
        let mut change = None;
        let actions = |ui: &mut egui::Ui| {
            if ui
                .add_enabled(
                    !self.batch_export.active()
                        && !self.copy_originals.active()
                        && !self.paste_pending
                        && !files::busy()
                        && !self.organization.modal_open(),
                    egui::Button::new("Settings").min_size(egui::vec2(100.0, 44.0)),
                )
                .clicked()
            {
                self.settings.open = true;
            }
            ui.add_enabled_ui(ready, |ui| {
                if self.selection.active() {
                    if ui
                        .add_sized([92.0, 44.0], egui::Button::new("Done"))
                        .clicked()
                    {
                        self.selection.done();
                    }
                } else if ui
                    .add_sized([92.0, 44.0], egui::Button::new("Select"))
                    .clicked()
                {
                    self.selection.enter();
                }
                if self.selection.active() && !compact {
                    change = self.selection_controls(ui);
                } else if !self.selection.active() && review_inline {
                    self.inspection_controls(ui);
                }
            });
        };
        if width < 330.0 {
            ui.heading("Photos");
            ui.horizontal_wrapped(actions);
        } else {
            ui.horizontal(|ui| {
                ui.heading("Photos");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
            });
        }
        ui.add_enabled_ui(ready, |ui| {
            if self.selection.active() && compact {
                ui.horizontal_wrapped(|ui| {
                    change = self.selection_controls(ui);
                });
            } else if !self.selection.active() && !review_inline {
                self.inspection_controls(ui);
            }
            self.paste_controls(ui);
            if self.selection.active() {
                let ids = self.selected_order();
                let ready = self.backup_ready() && !self.settings.open;
                let local = if let [id] = ids.as_slice() {
                    self.assets
                        .iter()
                        .find(|asset| asset.id == *id)
                        .and_then(|asset| {
                            let candidates = self.registry.candidates(&asset.content_hash);
                            (candidates
                                .iter()
                                .filter(|source| source.grant.managed)
                                .count()
                                == 1
                                && candidates
                                    .first()
                                    .is_some_and(|source| source.grant.managed))
                            .then(|| {
                                (
                                    *id,
                                    self.registry
                                        .preferred_name(&asset.content_hash)
                                        .unwrap_or(&asset.filename),
                                )
                            })
                        })
                } else {
                    None
                };
                ui.horizontal_wrapped(|ui| {
                    self.backups.remove_button(ui, &ids, ready);
                    self.backups.rename_button(ui, local, ready);
                });
            }
        });
        if let (Some(change), Some(catalog)) = (change, self.catalog.as_ref()) {
            if let Err(error) = cull::apply(catalog, self.selection.ids().copied(), change) {
                self.error = Some(error.to_string());
            }
            self.browse.invalidate();
            self.refresh_assets();
        }
    }

    fn selection_controls(&mut self, ui: &mut egui::Ui) -> Option<cull::Cull> {
        ui.label(format!("{} selected", self.selection.len()));
        let change = cull::controls(ui, self.selection.len());
        self.info_controls(ui);
        self.export_button(ui);
        self.copy_originals_button(ui);
        self.inspection_controls(ui);
        change
    }

    fn inspection_controls(&mut self, ui: &mut egui::Ui) {
        if self.selection.active()
            && ui
                .add_enabled(
                    self.selection.len() == 2,
                    egui::Button::new(if self.selection.len() == 2 {
                        "Compare"
                    } else {
                        "Compare (select 2)"
                    })
                    .min_size(egui::vec2(100., 44.)),
                )
                .on_disabled_hover_text("Select exactly two photos to compare.")
                .clicked()
        {
            self.start_compare();
        }
        let count = if self.selection.active() {
            self.selection.len()
        } else {
            self.assets.len()
        };
        if ui
            .add_enabled(
                count > 0,
                egui::Button::new("Review").min_size(egui::vec2(100., 44.)),
            )
            .clicked()
        {
            self.start_review();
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
        let enabled = ready
            && !self.info.is_open()
            && !self.organization.modal_open()
            && !self.backups.confirming();
        let (opened, wanted, changes) = ui
            .add_enabled_ui(enabled, |ui| {
                grid::show(
                    ui,
                    &self.assets,
                    &self.registry,
                    &mut self.thumbs,
                    &mut self.selection,
                    reset_scroll,
                    &self.settings.shortcuts.bindings,
                )
            })
            .inner;
        let request = if ready
            && opened.is_none()
            && self.retiring.is_none()
            && self.inspection_thumbs.idle()
            && self.inspection.is_none()
        {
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
        if !changes.is_empty() {
            if let Some(catalog) = &self.catalog {
                for (focused, change) in changes {
                    let result = if self.selection.active() && self.selection.len() > 0 {
                        cull::apply(catalog, self.selection.ids().copied(), change)
                    } else {
                        cull::apply_one(catalog, focused, change)
                    };
                    if let Err(error) = result {
                        self.error = Some(error.to_string());
                    }
                }
            }
            self.browse.invalidate();
            self.refresh_assets();
        }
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

#[path = "gallery_paste.rs"]
mod gallery_paste;
