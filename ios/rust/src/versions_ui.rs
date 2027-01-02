use super::edit_clipboard;
use super::edit_history::{
    version_history::{Source, VersionAction, VersionLists},
    EditHistory,
};
use eframe::egui::{self, Button, Context, Ui};
use rpe_catalog::SnapshotSource;

#[derive(Default)]
pub struct VersionsUi {
    open: bool,
    lists: Option<VersionLists>,
    selected: Tab,
    error: Option<String>,
    naming: Option<NamePrompt>,
    confirm: Option<(String, VersionAction)>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Tab {
    #[default]
    History,
    Snapshots,
    Versions,
}

struct NamePrompt {
    title: &'static str,
    value: String,
    action: NameAction,
}

enum NameAction {
    Snapshot(SnapshotSource),
    RenameVersion(rpe_catalog::DevelopVersionId),
    RenameSnapshot(rpe_catalog::DevelopSnapshotId),
}

impl NamePrompt {
    fn new(title: &'static str, value: &str, action: NameAction) -> Self {
        Self {
            title,
            value: value.into(),
            action,
        }
    }
    fn finish(self) -> VersionAction {
        match self.action {
            NameAction::Snapshot(source) => VersionAction::Snapshot(source, self.value),
            NameAction::RenameVersion(id) => VersionAction::RenameVersion(id, self.value),
            NameAction::RenameSnapshot(id) => VersionAction::RenameSnapshot(id, self.value),
        }
    }
}

impl VersionsUi {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, edits: &EditHistory) {
        self.open = true;
        self.reload(edits);
    }

    fn reload(&mut self, edits: &EditHistory) {
        match edits.version_lists() {
            Ok(lists) => {
                self.lists = lists;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        edits: &mut EditHistory,
        before: &mut bool,
        source: Option<&crate::catalog_session::CatalogPhoto>,
    ) -> bool {
        let mut changed = false;
        if !self.open {
            return false;
        }
        let mut action = None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("develop versions")).show(ctx, |ui| {
            ui.set_width(480.0_f32.min((ctx.content_rect().width() - 50.0).max(200.0)));
            ui.horizontal(|ui| {
                ui.heading("Versions");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                });
            });
            if let Some(error) = &self.error {
                ui.label(error);
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!edits.working().is_identity(), Button::new("Copy edits…"))
                    .clicked()
                {
                    edit_clipboard::begin(ctx, edits.working());
                }
                if ui
                    .add_enabled(edit_clipboard::ready(ctx), Button::new("Paste edits"))
                    .clicked()
                {
                    match edit_clipboard::paste_current(ctx, edits, |next| {
                        edit_clipboard::validate_profile(source, next)
                    }) {
                        Ok(result) => {
                            changed |= result;
                            *before = false;
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.selectable_label(*before, "Before").clicked() {
                    *before = !*before;
                    changed = true;
                }
                ui.label(edits.before_name());
                if ui.button("Original").clicked() {
                    action = Some(VersionAction::Original);
                }
            });
            ui.separator();
            if let Some(lists) = &self.lists {
                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (Tab::History, "History"),
                        (Tab::Snapshots, "Snapshots"),
                        (Tab::Versions, "Versions"),
                    ] {
                        ui.selectable_value(&mut self.selected, tab, label);
                    }
                });
                let height = (ctx.content_rect().height() * 0.52).max(80.0);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| match self.selected {
                        Tab::History => {
                            for step in &lists.steps {
                                ui.push_id(step.id, |ui| {
                                    ui.strong(&step.label);
                                    ui.small(&step.created_at);
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.button("Restore").clicked() {
                                            action = Some(VersionAction::Restore(Source::History(
                                                step.id,
                                            )));
                                        }
                                        if ui.button("Compare").clicked() {
                                            action = Some(VersionAction::Compare(Source::History(
                                                step.id,
                                            )));
                                        }
                                        if ui.button("New version").clicked() {
                                            action =
                                                Some(VersionAction::CreateFromHistory(step.id));
                                        }
                                        if ui.button("Save snapshot").clicked() {
                                            self.naming = Some(NamePrompt::new(
                                                "Save snapshot",
                                                &step.label,
                                                NameAction::Snapshot(SnapshotSource::History(
                                                    step.id,
                                                )),
                                            ));
                                        }
                                    });
                                });
                                ui.separator();
                            }
                        }
                        Tab::Snapshots => {
                            if lists.snapshots.is_empty() {
                                ui.label("Save a snapshot to return to these edits later.");
                            }
                            for snapshot in &lists.snapshots {
                                ui.push_id(snapshot.id, |ui| {
                                    ui.strong(&snapshot.name);
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.button("Restore").clicked() {
                                            action = Some(VersionAction::Restore(
                                                Source::Snapshot(snapshot.id),
                                            ));
                                        }
                                        if ui.button("Compare").clicked() {
                                            action = Some(VersionAction::Compare(
                                                Source::Snapshot(snapshot.id),
                                            ));
                                        }
                                        if ui.button("Rename…").clicked() {
                                            self.naming = Some(NamePrompt::new(
                                                "Rename snapshot",
                                                &snapshot.name,
                                                NameAction::RenameSnapshot(snapshot.id),
                                            ));
                                        }
                                        if delete_button(ui) {
                                            self.confirm = Some((
                                                format!("Delete snapshot ‘{}’?", snapshot.name),
                                                VersionAction::DeleteSnapshot(snapshot.id),
                                            ));
                                        }
                                    });
                                });
                                ui.separator();
                            }
                        }
                        Tab::Versions => {
                            for version in &lists.versions {
                                ui.push_id(version.id, |ui| {
                                    ui.strong(if version.id == lists.version {
                                        format!("{} · Active", version.name)
                                    } else if version.is_primary {
                                        format!("{} · Primary", version.name)
                                    } else {
                                        version.name.clone()
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .add_enabled(
                                                version.id != lists.version,
                                                Button::new("Select"),
                                            )
                                            .clicked()
                                        {
                                            action = Some(VersionAction::Select(version.id));
                                        }
                                        if ui.button("Compare").clicked() {
                                            action = Some(VersionAction::Compare(Source::Version(
                                                version.id,
                                            )));
                                        }
                                        if ui.button("Rename…").clicked() {
                                            self.naming = Some(NamePrompt::new(
                                                "Rename version",
                                                &version.name,
                                                NameAction::RenameVersion(version.id),
                                            ));
                                        }
                                        if !version.is_primary && delete_button(ui) {
                                            self.confirm = Some((
                                                format!(
                                                    "Delete ‘{}’ and its history and snapshots?",
                                                    version.name
                                                ),
                                                VersionAction::DeleteVersion(version.id),
                                            ));
                                        }
                                    });
                                });
                                ui.separator();
                            }
                        }
                    });
                if self.selected == Tab::Snapshots && ui.button("Save current snapshot").clicked() {
                    self.naming = Some(NamePrompt::new(
                        "Save snapshot",
                        "",
                        NameAction::Snapshot(SnapshotSource::Current),
                    ));
                }
                if self.selected == Tab::Versions && ui.button("Create version").clicked() {
                    action = Some(VersionAction::Create);
                }
            } else {
                ui.label("Open a photo from your library to use saved history and versions.");
            }
        });
        close |= modal.should_close();
        if let Some((question, _)) = &self.confirm {
            close = false;
            let dialog =
                egui::Modal::new(egui::Id::new("confirm delete version")).show(ctx, |ui| {
                    ui.label(question);
                    ui.horizontal(|ui| (ui.button("Cancel").clicked(), delete_button(ui)))
                        .inner
                });
            if dialog.inner.1 {
                action = self.confirm.take().map(|(_, action)| action);
            } else if dialog.inner.0 || dialog.should_close() {
                self.confirm = None;
            }
        }
        if let Some(prompt) = &mut self.naming {
            let dialog = egui::Modal::new(egui::Id::new("name develop version")).show(ctx, |ui| {
                ui.heading(prompt.title);
                ui.label("Name");
                let field = ui.text_edit_singleline(&mut prompt.value);
                if !ui.memory(|memory| memory.focused().is_some()) {
                    field.request_focus();
                }
                ui.horizontal(|ui| {
                    let cancel = ui.button("Cancel").clicked();
                    let valid = !prompt.value.trim().is_empty();
                    let save = ui.add_enabled(valid, Button::new("Save")).clicked()
                        || (valid
                            && field.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                    (cancel, save)
                })
                .inner
            });
            if dialog.inner.1 {
                action = self.naming.take().map(NamePrompt::finish);
            } else if dialog.inner.0 || dialog.should_close() {
                self.naming = None;
            }
            close = false;
        }
        if let Some(action) = action {
            let compare = matches!(action, VersionAction::Compare(_) | VersionAction::Original);
            match edits.version_action(action) {
                Ok(render) => {
                    if render {
                        close |= compare;
                        *before = compare;
                        changed = true;
                    }
                    self.reload(edits);
                }
                Err(error) => self.error = Some(error),
            }
        } else if changed {
            self.reload(edits);
        }
        if edit_clipboard::show(ctx) {
            close = false;
        }
        if close {
            self.open = false;
            self.lists = None;
            self.naming = None;
            self.confirm = None;
        }
        changed
    }
}

fn delete_button(ui: &mut Ui) -> bool {
    ui.add(Button::new("Delete").stroke(egui::Stroke::new(1.0, egui::Color32::LIGHT_RED)))
        .clicked()
}

#[cfg(test)]
#[path = "versions_ui_tests.rs"]
mod tests;
