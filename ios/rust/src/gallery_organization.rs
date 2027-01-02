//! Gallery scope controls and catalog-backed organization actions.
use eframe::egui;
use rpe_catalog::{collections, AssetId, Catalog, FolderFilter, ImportFilter, Result};

#[path = "gallery_tag_manager.rs"]
mod tags;

use super::{
    scopes::{Scope, ScopeIndex},
    selection::Selection,
    tablet,
};

#[derive(Default)]
pub(super) struct Organization {
    pub scope: Scope,
    pub index: ScopeIndex,
    picker_open: bool,
    action: Option<Action>,
    undo_visibility: Option<(Vec<AssetId>, bool)>,
    action_error: Option<String>,
    focus_action: bool,
    tag_manager: tags::TagManager,
}

#[derive(Default)]
pub(super) struct ScopeChange {
    pub scope: bool,
    pub contents: bool,
}

#[derive(Clone)]
enum Action {
    Create(String),
    Rename(i64, String),
    Tag { name: String, add: bool },
    Hide(FolderFilter),
    Restore(FolderFilter),
}

impl Organization {
    pub fn modal_open(&self) -> bool {
        self.picker_open || self.action.is_some() || self.tag_manager.is_open()
    }

    pub fn reload(&mut self, catalog: &Catalog) -> Result<()> {
        self.index = ScopeIndex::load(catalog)?;
        if matches!(self.scope, Scope::Album(id) if !self.index.albums.groups.contains_key(&id)) {
            self.scope = Scope::All;
        }
        Ok(())
    }

    /// Returns whether the scope changed, allowing the caller to reset the grid scroll.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        selection: &Selection<AssetId>,
    ) -> Result<ScopeChange> {
        let before = self.scope.clone();
        let ids: Vec<_> = selection.ids().copied().collect();
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = 44.0;
            if ui
                .add(
                    egui::Button::new(format!("Library · {}", self.index.label(&self.scope)))
                        .selected(self.picker_open)
                        .wrap(),
                )
                .clicked()
            {
                self.picker_open = !self.picker_open;
            }
            if ui.button("New album").clicked() {
                self.action_error = None;
                self.focus_action = true;
                self.action = Some(Action::Create(String::new()));
            }
            if ui.button("Manage tags").clicked() {
                self.tag_manager.open(catalog);
            }
            if let Scope::Album(id) = self.scope {
                if self.index.is_album(id) && ui.button("Rename album").clicked() {
                    self.action_error = None;
                    self.focus_action = true;
                    self.action = Some(Action::Rename(id, self.index.label(&self.scope)));
                }
            }
            if let Scope::Folder(folder) = &self.scope {
                if ui.button("Hide folder").clicked() {
                    self.action_error = None;
                    self.focus_action = true;
                    self.action = Some(Action::Hide(folder.clone()));
                }
            }
        });
        if !ids.is_empty() {
            changed = self.selection_actions(ui, catalog, &ids)?;
        }
        if self.picker_open {
            self.show_picker(ui);
        }
        if let Some((ids, hidden)) = &self.undo_visibility {
            if ui
                .button(if *hidden { "Undo hide" } else { "Undo restore" })
                .clicked()
            {
                if *hidden {
                    catalog.unhide_assets(ids)?;
                } else {
                    catalog.hide_assets(ids)?;
                }
                self.undo_visibility = None;
                changed = true;
            }
        }
        if let Some(action) = self.action.take() {
            changed |= self.show_action(ui.ctx(), catalog, &ids, action)?;
        }
        changed |= self.tag_manager.show(ui.ctx(), catalog);
        if changed {
            self.reload(catalog)?;
        }
        Ok(ScopeChange {
            scope: before != self.scope,
            contents: changed,
        })
    }

    fn show_picker(&mut self, ui: &mut egui::Ui) {
        let mut picked = None;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 44.0;
            egui::ScrollArea::vertical()
                .id_salt("gallery-scopes")
                .max_height((ui.available_height() * 0.45).max(100.0))
                .show(ui, |ui| {
                    scope_row(ui, &self.scope, Scope::All, "All photos", None, &mut picked);
                    if !self.index.folders.is_empty() {
                        ui.strong("Folders");
                        for node in &self.index.folders {
                            let label = self.index.folder_label(node);
                            scope_row(
                                ui,
                                &self.scope,
                                Scope::Folder(node.filter()),
                                label,
                                Some(node.total_assets),
                                &mut picked,
                            );
                        }
                    }
                    if !self.index.imports.is_empty() || self.index.count_untracked() > 0 {
                        ui.strong("Imports");
                        for entry in &self.index.imports {
                            let scope = Scope::Import(ImportFilter::Known(entry.id));
                            let label = format!("{} · {}", self.index.label(&scope), entry.id);
                            scope_row(
                                ui,
                                &self.scope,
                                scope,
                                &label,
                                Some(entry.asset_count as usize),
                                &mut picked,
                            );
                        }
                        let untracked = self.index.count_untracked();
                        if untracked > 0 {
                            let scope = Scope::Import(ImportFilter::Untracked);
                            scope_row(
                                ui,
                                &self.scope,
                                scope.clone(),
                                &self.index.label(&scope),
                                Some(untracked),
                                &mut picked,
                            );
                        }
                    }
                    if !self.index.albums.groups.is_empty() {
                        ui.strong("Albums");
                        for (id, name) in self.index.album_names() {
                            let scope = Scope::Album(id);
                            scope_row(
                                ui,
                                &self.scope,
                                scope.clone(),
                                name,
                                Some(self.index.album_count(id)),
                                &mut picked,
                            );
                        }
                    }
                    if !self.index.hidden_folders.is_empty() {
                        ui.strong("Hidden folders");
                        for node in &self.index.hidden_folders {
                            let label = self.index.folder_label(node);
                            if ui
                                .button(format!("Restore {label} ({})", node.total_assets))
                                .clicked()
                            {
                                self.action_error = None;
                                self.focus_action = true;
                                self.action = Some(Action::Restore(node.filter()));
                            }
                        }
                    }
                });
        });
        if let Some(scope) = picked {
            self.scope = scope;
            self.picker_open = false;
        }
    }

    fn selection_actions(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        ids: &[AssetId],
    ) -> Result<bool> {
        let mut add = None;
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = 44.0;
            ui.add_enabled_ui(self.index.has_writable_album(), |ui| {
                ui.menu_button("Add to album", |ui| {
                    for (id, name) in self
                        .index
                        .album_names()
                        .into_iter()
                        .filter(|(id, _)| self.index.is_album(*id))
                    {
                        if ui.button(name).clicked() {
                            add = Some(id);
                            ui.close();
                        }
                    }
                })
            });
            ui.menu_button("Tags", |ui| {
                for (label, add) in [("Add tag", true), ("Remove tag", false)] {
                    if ui.button(label).clicked() {
                        self.action_error = None;
                        self.focus_action = true;
                        self.action = Some(Action::Tag {
                            name: String::new(),
                            add,
                        });
                        ui.close();
                    }
                }
            });
            if let Scope::Album(id) = self.scope {
                if self.index.is_album(id) && ui.button("Remove from album").clicked() {
                    remove = Some(id);
                }
            }
        });
        if let Some(id) = add {
            collections::add(catalog, id, ids)?;
        }
        if let Some(id) = remove {
            collections::remove(catalog, id, ids)?;
        }
        Ok(add.is_some() || remove.is_some())
    }

    fn show_action(
        &mut self,
        ctx: &egui::Context,
        catalog: &Catalog,
        selected: &[AssetId],
        mut action: Action,
    ) -> Result<bool> {
        let mut confirm = false;
        let mut cancel = false;
        let hide = matches!(&action, Action::Hide(_));
        let rename = matches!(&action, Action::Rename(_, _));
        let focus = std::mem::take(&mut self.focus_action);
        let response = tablet::dialog("gallery-organization", ctx).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 72.0).clamp(200.0, 360.0));
            let (label, enabled, destructive) = match &mut action {
                Action::Create(name) | Action::Rename(_, name) => {
                    cancel |= dialog_heading(ui, if rename { "Rename album" } else { "New album" });
                    if !rename && !selected.is_empty() { ui.label(format!("{} selected photos", selected.len())); }
                    let field = ui.add(egui::TextEdit::singleline(name).hint_text("Album name").id(egui::Id::new("gallery-album-name")));
                    if focus { field.request_focus(); }
                    (if rename { "Save" } else { "Create" }, !name.trim().is_empty(), false)
                }
                Action::Tag { name, add } => {
                    cancel |= dialog_heading(ui, if *add { "Add tag" } else { "Remove tag" });
                    ui.label(format!("{} selected photos", selected.len()));
                    let field = ui.add(egui::TextEdit::singleline(name).id(egui::Id::new("gallery-tag-name")).hint_text("Tag"));
                    if focus { field.request_focus(); }
                    (if *add { "Add" } else { "Remove" }, !name.trim().is_empty() && !selected.is_empty(), false)
                }
                Action::Hide(folder) | Action::Restore(folder) => {
                    let count = self.index.folder_count(folder, !hide);
                    let name = match folder { FolderFilter::Known(path) => path.display().to_string(), FolderFilter::Unknown => "unknown folder".into() };
                    cancel |= dialog_heading(ui, if hide { "Hide folder?" } else { "Restore folder?" });
                    ui.label(if hide { format!("Hide {count} photos in {} from the library without deleting the originals.", name) } else { format!("Show {count} photos in {} in the library.", name) });
                    (if hide { "Hide" } else { "Restore" }, count > 0, hide)
                }
            };
            if let Some(error) = &self.action_error {
                ui.label(error);
            }
            ui.horizontal(|ui| {
                cancel |= ui.button("Cancel").clicked();
                let mut button = egui::Button::new(label);
                if destructive { button = button.stroke(egui::Stroke::new(1.0, egui::Color32::LIGHT_RED)); }
                confirm = ui.add_enabled(enabled, button).clicked();
            });
        });
        if !confirm {
            if !cancel && !response.should_close() {
                self.action = Some(action);
            }
            return Ok(false);
        }
        let result = match &action {
            Action::Create(name) => collections::create(catalog, name, selected).map(|id| {
                self.scope = Scope::Album(id);
            }),
            Action::Rename(id, name) => collections::rename(catalog, *id, name),
            Action::Tag { name, add } => rpe_catalog::batch::tags(catalog, selected, name, *add),
            Action::Hide(folder) => self.change_visibility(catalog, folder.clone(), true),
            Action::Restore(folder) => self.change_visibility(catalog, folder.clone(), false),
        };
        match result {
            Ok(()) => {
                self.action_error = None;
                Ok(true)
            }
            Err(error) => {
                self.action_error = Some(format!("Could not save changes. {error}"));
                self.action = Some(action);
                Ok(false)
            }
        }
    }

    fn change_visibility(
        &mut self,
        catalog: &Catalog,
        folder: FolderFilter,
        hide: bool,
    ) -> Result<()> {
        let scope = Scope::Folder(folder);
        let ids: Vec<_> = self.index.ids(&scope, !hide).into_iter().collect();
        if hide {
            catalog.hide_assets(&ids)?;
            self.scope = Scope::All;
        } else {
            catalog.unhide_assets(&ids)?;
            self.scope = scope;
        }
        self.undo_visibility = Some((ids, hide));
        Ok(())
    }
}

fn dialog_heading(ui: &mut egui::Ui, title: &str) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.heading(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = ui.button("Close").clicked();
        });
    });
    close
}

fn scope_row(
    ui: &mut egui::Ui,
    current: &Scope,
    value: Scope,
    label: &str,
    count: Option<usize>,
    picked: &mut Option<Scope>,
) {
    let label = count.map_or_else(|| label.to_owned(), |n| format!("{label} ({n})"));
    let help = match &value {
        Scope::Folder(FolderFilter::Known(path)) => Some(path.display().to_string()),
        _ => None,
    };
    let mut response = ui.add(
        egui::Button::new(&label)
            .wrap()
            .selected(current == &value)
            .min_size(egui::vec2(ui.available_width(), 44.0)),
    );
    if let Some(path) = help {
        response = response.on_hover_text(path);
    }
    if response.clicked() {
        *picked = Some(value);
    }
}
