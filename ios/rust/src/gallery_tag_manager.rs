//! Catalog-wide tag changes follow the desktop's rename and delete semantics.
use eframe::egui;
use rpe_catalog::{Catalog, Result};

use super::tablet;

#[derive(Default)]
pub(super) struct TagManager {
    open: bool,
    tags: Vec<(String, usize)>,
    pending: Option<Action>,
    error: Option<String>,
    focus: bool,
}

#[derive(Clone)]
enum Action {
    Rename { old: String, new: String },
    Delete(String),
}

impl Action {
    fn apply(&self, catalog: &Catalog) -> Result<()> {
        match self {
            Self::Rename { old, new } => catalog.rename_tag(old, new),
            Self::Delete(tag) => catalog.delete_tag(tag),
        }
    }
}

impl TagManager {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, catalog: &Catalog) {
        self.open = true;
        self.pending = None;
        self.reload(catalog);
    }

    fn reload(&mut self, catalog: &Catalog) {
        match catalog.list_tags() {
            Ok(tags) => {
                self.tags = tags;
                self.error = None;
            }
            Err(error) => {
                self.tags.clear();
                self.error = Some(format!("Could not load tags. {error}"));
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, catalog: &Catalog) -> bool {
        if !self.open {
            return false;
        }
        let mut close = false;
        let mut apply = false;
        let focus = std::mem::take(&mut self.focus);
        let modal = tablet::dialog("manage-tags", ctx).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 72.).clamp(180., 420.));
            ui.horizontal(|ui| {
                ui.heading(match self.pending {
                    Some(Action::Rename { .. }) => "Rename tag",
                    Some(Action::Delete(_)) => "Delete tag?",
                    None => "Manage tags",
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                });
            });
            if let Some(action) = &mut self.pending {
                (close, apply) = confirmation(ui, action, focus, close);
            } else {
                self.rows(ui, ctx);
            }
            if let Some(error) = &self.error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
        });
        if close || modal.should_close() {
            if self.pending.take().is_none() {
                self.open = false;
            }
            self.error = None;
            return false;
        }
        if apply {
            let Some(action) = &self.pending else {
                return false;
            };
            match action.apply(catalog) {
                Ok(()) => {
                    self.pending = None;
                    self.reload(catalog);
                    return true;
                }
                Err(error) => self.error = Some(format!("Could not save tag. {error}")),
            }
        }
        false
    }
    fn rows(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::ScrollArea::vertical()
            .max_height((ctx.content_rect().height() - 152.).max(90.))
            .show(ui, |ui| {
                if self.tags.is_empty() && self.error.is_none() {
                    ui.weak("No tags yet.");
                }
                for (name, count) in &self.tags {
                    ui.push_id(name, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("{name} ({count})"));
                            if ui
                                .button("Rename")
                                .on_hover_text(format!("Rename {name}"))
                                .clicked()
                            {
                                self.pending = Some(Action::Rename {
                                    old: name.clone(),
                                    new: name.clone(),
                                });
                                self.focus = true;
                                self.error = None;
                            }
                            if ui
                                .add(destructive("Delete"))
                                .on_hover_text(format!("Delete {name}"))
                                .clicked()
                            {
                                self.pending = Some(Action::Delete(name.clone()));
                                self.error = None;
                            }
                        });
                    });
                }
            });
    }
}

fn confirmation(
    ui: &mut egui::Ui,
    action: &mut Action,
    focus: bool,
    mut close: bool,
) -> (bool, bool) {
    let mut apply = false;
    match action {
        Action::Rename { old, new } => {
            let field = ui.add(egui::TextEdit::singleline(new).hint_text("Tag name"));
            if focus {
                field.request_focus();
            }
            ui.label(format!("Renaming “{old}” will update every photo with this tag. Matching tags will merge. You can’t undo this."));
            ui.horizontal(|ui| {
                close |= ui.button("Cancel").clicked();
                apply = ui
                    .add_enabled(
                        !new.trim().is_empty() && new.trim() != old,
                        egui::Button::new("Rename"),
                    )
                    .clicked();
            });
        }
        Action::Delete(tag) => {
            ui.label(format!(
                "This will remove “{tag}” from all photos. You can’t undo this."
            ));
            ui.horizontal(|ui| {
                close |= ui.button("Cancel").clicked();
                apply = ui.add(destructive("Delete tag")).clicked();
            });
        }
    }
    (close, apply)
}

fn destructive(label: &str) -> egui::Button<'_> {
    egui::Button::new(label).stroke(egui::Stroke::new(1., egui::Color32::LIGHT_RED))
}
