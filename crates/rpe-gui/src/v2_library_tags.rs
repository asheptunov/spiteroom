use super::*;
use crate::v2::{destructive, icon};

#[derive(Default)]
pub(super) struct Editor {
    pub(super) cached: Option<Vec<(String, usize)>>,
    pending: Option<(String, Option<String>)>,
    error: Option<String>,
}

pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui) {
    let mut editor = std::mem::take(&mut app.review.tags);
    if let Some((name, new)) = editor.pending.as_mut() {
        ui.label(format!("Tag “{name}”"));
        if let Some(text) = new {
            ui.add(crate::v2::field(text).hint_text("Tag name"));
            ui.label("Renaming updates all photos with this tag. Matching tags merge. You can’t undo this.");
        } else {
            ui.label("This removes the tag from all photos in the catalog. You can’t undo this.");
        }
        let mut done = false;
        ui.horizontal(|ui| {
            let proceed = if let Some(text) = new.as_ref() {
                ui.add_enabled(
                    !text.trim().is_empty() && text.trim() != name.as_str(),
                    egui::Button::new("Rename"),
                )
                .clicked()
            } else {
                ui.button(destructive(ui, "Delete tag")).clicked()
            };
            if proceed {
                let result = if let Some(text) = new.as_ref() {
                    app.rename_tag_globally(name, text.trim())
                } else {
                    app.delete_tag_globally(name)
                };
                match result {
                    Ok(()) => {
                        let mut f = app.browse.cull_filter().clone();
                        if f.tag.as_ref().is_some_and(|t| t.eq_ignore_ascii_case(name)) {
                            f.tag = new.as_ref().map(|s| s.trim().to_owned());
                            app.set_cull_filter(f);
                        }
                        keep_visible(app);
                        app.review.changes.remove_tags();
                        done = true;
                    }
                    Err(e) => editor.error = Some(e),
                }
            }
            done |= ui
                .add(egui::Button::new("Cancel").stroke((1., ui.visuals().error_fg_color)))
                .clicked();
        });
        if done {
            editor = Editor::default();
        }
    } else {
        if editor.cached.is_none() {
            match app.session.catalog.list_tags() {
                Ok(rows) => {
                    editor.cached = Some(rows);
                    editor.error = None;
                }
                Err(e) => editor.error = Some(e.to_string()),
            }
        }
        if let Some(rows) = &editor.cached {
            if rows.is_empty() {
                ui.weak("No tags yet.");
            }
            for (name, count) in rows {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 104.).max(45.);
                    ui.add_sized(
                        [width, 36.],
                        egui::Label::new(format!("{name} ({count})")).truncate(),
                    )
                    .on_hover_text(name.as_str());
                    if icon(ui, "Rename tag", "pencil").clicked() {
                        editor.pending = Some((name.clone(), Some(name.clone())));
                    }
                    if icon(ui, "Delete tag", "trash").clicked() {
                        editor.pending = Some((name.clone(), None));
                    }
                });
            }
        }
    }
    if let Some(e) = &editor.error {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    app.review.tags = editor;
}
