//! Compact versions, snapshots and durable history for the gallery editor.
//! Keep fixed action slots so hover and rename never move neighboring rows.
use super::*;
use crate::v2;
use egui::{vec2, Button, Color32, Id, Rect, StrokeKind, Ui};

pub(super) fn show(app: &mut RpeApp, ui: &mut Ui) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        versions(app, ui);
        if ui.ctx().data_mut(|d| {
            d.remove_temp::<bool>(Id::new("new version"))
                .unwrap_or(false)
        }) {
            app.create_version();
        }
        v2::section(ui, "History", false, |ui| history(app, ui));
        v2::section(ui, "Snapshots", false, |ui| snapshots(app, ui));
    });
}

fn space(ui: &Ui, buttons: u8) -> f32 {
    (ui.available_width() - (32. + ui.spacing().item_spacing.x) * f32::from(buttons)).max(16.)
}

fn selected(ui: &Ui, photo: Rect) {
    let ink = ui.visuals().strong_text_color();
    ui.painter().rect_stroke(
        photo.expand(1.),
        5,
        (1.4, ink.gamma_multiply(0.75)),
        StrokeKind::Inside,
    );
    let c = photo.right_bottom() - vec2(9., 9.).min(photo.size() * 0.5);
    ui.painter().circle_filled(c, 9., ink);
    let check = if v2::light(ui.ctx()) {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    ui.painter().add(egui::Shape::line(
        vec![c + vec2(-4., 0.), c + vec2(-1., 3.), c + vec2(4., -3.)],
        (1.8, check),
    ));
}

enum Rename {
    Apply,
    Cancel,
}
fn rename(ui: &mut Ui, buffer: &mut String, id: Id, name: &str) -> Option<Rename> {
    let width = space(ui, 2);
    let field = ui.add_sized(
        [width, 34.],
        v2::field(ui, buffer)
            .id(id)
            .desired_width((width - 32.).max(1.)),
    );
    // Wait for the field to exist in the accessibility tree before moving focus.
    if ui.data_mut(|d| d.remove_temp::<bool>(id.with("focus")).unwrap_or(false)) {
        field.request_focus();
    }
    let save = v2::icon(ui, &format!("Save name  ({name})"), "check");
    let cancel = v2::icon(ui, &format!("Cancel rename  ({name})"), "close");
    ui.painter()
        .circle_stroke(cancel.rect.center(), 15.5, (1.3, Color32::LIGHT_RED));
    if save.clicked() || cancel.clicked() {
        field.surrender_focus();
        save.surrender_focus();
        cancel.surrender_focus();
        Some(if save.clicked() {
            Rename::Apply
        } else {
            Rename::Cancel
        })
    } else {
        None
    }
}

fn versions(app: &mut RpeApp, ui: &mut Ui) {
    // Defer mutations until after the loop so indices remain valid. Only
    // copy the display name, never the whole develop recipe.
    let mut activate = None;
    let mut compare = None;
    let compared = crate::version_compare::active(app);
    let mut delete = None;
    for index in 0..app.develop.develop_versions.len() {
        let v = &app.develop.develop_versions[index];
        let (id, name) = (v.id, v.name.clone());
        let active = app.develop.working_version == Some(id);
        let edit = Id::new(("version-rename", id));
        ui.push_id(("version", id), |ui| {
            let row = ui.horizontal(|ui| {
                let preview = thumbs::show(ui, app, index, false);
                if app.develop.version_rename.is_renaming(id) {
                    match rename(ui, app.develop.version_rename.buffer_for(id), edit, &name) {
                        Some(Rename::Apply) => app.rename_version(id),
                        Some(Rename::Cancel) => app.develop.version_rename.cancel(),
                        None => {}
                    }
                } else {
                    let label = ui
                        .add_sized([space(ui, 2), 34.], Button::new(&name).truncate())
                        .on_hover_text(&name);
                    if !active && preview.clicked() {
                        activate = Some(id);
                    }
                    if label.clicked() {
                        app.begin_rename_version(id, &name);
                        ui.data_mut(|d| d.insert_temp(edit.with("focus"), true));
                    }
                    if !active {
                        let (action, glyph) = if compared == Some(id) {
                            ("Stop comparing", "close")
                        } else {
                            ("Compare with", "compare")
                        };
                        if v2::icon(ui, &format!("{action} {name}"), glyph).clicked() {
                            compare = Some(id);
                        }
                    }
                    if app.develop.develop_versions.len() > 1
                        && v2::icon(ui, &format!("Delete  ({name})"), "trash").clicked()
                    {
                        delete = Some(id);
                    }
                }
                preview.rect
            });
            if active {
                selected(ui, row.inner);
            }
        });
    }
    if let Some(id) = compare {
        if compared == Some(id) {
            crate::version_compare::close(app);
        } else {
            crate::version_compare::open(app, id);
        }
    }
    if let Some(id) = activate {
        app.select_version(id);
    }
    if let Some(id) = delete {
        if app
            .develop
            .develop_versions
            .iter()
            .any(|version| version.id == id && version.is_primary)
        {
            super::begin_primary_delete_prompt(app, id);
        } else {
            app.delete_version(id);
        }
    }
    super::primary_delete_prompt(app, ui);
}

fn snapshots(app: &mut RpeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        let width = space(ui, 1);
        ui.add_sized(
            [width, 34.],
            v2::field(ui, &mut app.snapshot_name_input)
                .desired_width((width - 32.).max(1.))
                .hint_text("Snapshot name"),
        );
        if v2::icon(ui, "Create snapshot", "plus").clicked() {
            app.create_develop_snapshot(SnapshotSource::Current);
        }
    });
    let mut restore = None;
    let mut delete = None;
    for index in 0..app.develop.develop_snapshots.len() {
        let snap = &app.develop.develop_snapshots[index];
        let (id, name) = (snap.id, snap.name.clone());
        let edit = Id::new(("snapshot-rename", id));
        ui.push_id(("snapshot", id), |ui| {
            ui.horizontal(|ui| {
                let preview = thumbs::show(ui, app, index, true);
                if app.develop.snapshot_rename.is_renaming(id) {
                    match rename(ui, app.develop.snapshot_rename.buffer_for(id), edit, &name) {
                        Some(Rename::Apply) => app.rename_develop_snapshot(id),
                        Some(Rename::Cancel) => app.develop.snapshot_rename.cancel(),
                        None => {}
                    }
                } else {
                    let label = ui
                        .add_sized([space(ui, 2), 34.], Button::new(&name).truncate())
                        .on_hover_text(&name);
                    if label.clicked() {
                        app.develop.snapshot_rename.begin(id, &name);
                        ui.data_mut(|d| d.insert_temp(edit.with("focus"), true));
                    }
                    if v2::icon(ui, &format!("Restore  ({name})"), "restore").clicked()
                        || preview.on_hover_text("Restore snapshot").clicked()
                    {
                        restore = Some(id);
                    }
                    if v2::icon(ui, &format!("Delete  ({name})"), "trash").clicked() {
                        delete = Some(id);
                    }
                }
            })
        });
    }
    if let Some(id) = restore {
        app.restore_snapshot_entry(id);
    }
    if let Some(id) = delete {
        app.delete_develop_snapshot(id);
    }
}

fn history(app: &mut RpeApp, ui: &mut Ui) {
    let mut restore = None;
    let mut snapshot = None;
    if !app.develop.develop_history.is_empty() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(60));
    }
    for (index, entry) in app.develop.develop_history.iter().enumerate() {
        let id = entry.id;
        ui.horizontal(|ui| {
            if !ui.is_rect_visible(Rect::from_min_size(
                ui.cursor().min,
                vec2(ui.available_width(), ui.spacing().interact_size.y.max(34.)),
            )) {
                ui.allocate_space(vec2(
                    ui.available_width(),
                    ui.spacing().interact_size.y.max(34.),
                ));
                return;
            }
            let label = history_label(&entry.label, &entry.created_at, index == 0);
            let on = app.develop.selected_history == Some(id);
            if ui
                .add_sized(
                    [space(ui, 2), 34.],
                    Button::selectable(on, &label).right_text("").truncate(),
                )
                .on_hover_text(format!("{} · {}", entry.label, entry.created_at))
                .clicked()
            {
                app.develop.selected_history = Some(id);
            }
            if v2::icon(ui, &format!("Restore  ({label})"), "restore").clicked() {
                restore = Some(id);
            }
            if v2::icon(ui, &format!("Save as snapshot  ({label})"), "plus").clicked() {
                snapshot = Some((id, entry.label.clone()));
            }
        });
    }
    if app.develop.develop_history.is_empty() {
        crate::v2::note(ui, "No edits yet");
    }
    if let Some(id) = app.develop.pending_restore {
        if ui.button("Retry restore").clicked() {
            restore = Some(id);
        }
    }
    if let Some((id, name)) = snapshot {
        let draft = std::mem::replace(&mut app.snapshot_name_input, name);
        app.create_develop_snapshot(SnapshotSource::History(id));
        app.snapshot_name_input = draft;
    }
    if let Some(id) = restore {
        app.restore_history_entry(id);
    }
}

fn history_label(label: &str, created: &str, current: bool) -> String {
    let timestamp = chrono::DateTime::parse_from_rfc3339(created)
        .map(|v| crate::ui_catalog::relative(chrono::Utc::now() - v.with_timezone(&chrono::Utc)))
        .unwrap_or_else(|_| created.to_owned());
    let suffix = if current { "  ·  Current" } else { "" };
    format!("{label}  ·  {timestamp}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn independent_gallery_sections_and_inline_rename() {
        let (mut app, _) = crate::smoke_helpers::app_in_develop();
        app.set_develop_tool_mode(DevelopToolMode::Versions);
        let id = app.develop.working_version.unwrap();
        let primary = app.develop.develop_versions[0].name.clone();
        app.develop.working_mut().exposure = 0.5;
        app.stage_working(DevelopAction::Auto);
        app.commit_edit();
        let entry = &app.develop.develop_history[0];
        let label = history_label(&entry.label, &entry.created_at, true);
        let save = format!("Save as snapshot  ({label})");
        let mut h = Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(Id::new("gallery"), true));
                app.versions_controls(ui);
            },
            app,
        );
        h.set_size(vec2(335., 900.));
        h.run();
        assert!(h.query_by_label("Create snapshot").is_none());
        h.get_by_label("History").click();
        h.run();
        assert!(h.query_by_label("Create version").is_none());
        h.get_by_label(&save);
        assert!(h.query_by_label("Create snapshot").is_none());
        h.get_by_label("Snapshots").click();
        h.run();
        h.get_by_label("Create snapshot");
        h.state_mut().snapshot_name_input = "Draft".to_owned();
        h.get_by_label(&save).click();
        h.run();
        assert_eq!(h.state().snapshot_name_input, "Draft");
        assert_eq!(h.state().develop.develop_snapshots.len(), 1);
        for action in ["Cancel rename", "Save name"] {
            h.get_by_label(&primary).click();
            h.run();
            *h.state_mut().develop.version_rename.buffer_for(id) = "Dawn".to_owned();
            h.get_by_label(&format!("{action}  ({primary})")).click();
            h.run();
        }
        h.get_by_label("Preview Dawn");
        let name = h.state().develop.develop_snapshots[0].name.clone();
        h.get_by_label(&name).click();
        h.run();
        h.get_by_label(&format!("Cancel rename  ({name})")).click();
        h.run();
        h.get_by_label(&format!("Preview {name}"));
        assert_eq!(h.state().develop.working_version, Some(id));
    }
}
