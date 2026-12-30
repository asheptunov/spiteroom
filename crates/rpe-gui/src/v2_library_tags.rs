use super::*;
use crate::v2::{destructive, icon};
const SKIP: &str = "skip_rename_tag_warning";
#[derive(Default)]
pub(super) struct Editor {
    pub(super) cached: Option<Vec<(String, usize)>>,
    pending: Option<(String, Option<String>)>,
    confirm: bool,
    skip: bool,
    error: Option<String>,
}
pub(super) fn show(app: &mut RpeApp, ui: &mut egui::Ui) {
    let mut editor = std::mem::take(&mut app.review.tags);
    if editor.cached.is_none() {
        match app.session.catalog.list_tags() {
            Ok(rows) => editor.cached = Some(rows),
            Err(e) => editor.error = Some(e.to_string()),
        }
    }
    let mut apply = false;
    if let Some(rows) = &editor.cached {
        if rows.is_empty() {
            crate::v2::note(ui, "No tags yet.");
        }
        for (name, count) in rows {
            ui.push_id(name, |ui| {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 92.).max(36.);
                    if let Some((_, Some(text))) =
                        editor.pending.as_mut().filter(|(old, _)| old == name)
                    {
                        ui.add_sized(
                            [width, 36.],
                            crate::v2::field(ui, text).hint_text("Tag name"),
                        );
                        let valid = !text.trim().is_empty() && text.trim() != name;
                        if ui
                            .add_enabled_ui(valid, |ui| icon(ui, "Confirm rename", "check"))
                            .inner
                            .clicked()
                        {
                            apply = app
                                .settings_flow
                                .settings
                                .extra
                                .get(SKIP)
                                .and_then(|x| x.as_bool())
                                .unwrap_or(false);
                            editor.confirm = !apply;
                        }
                        if icon(ui, "Cancel rename", "close").clicked() {
                            editor.pending = None;
                        }
                    } else {
                        ui.add_sized(
                            [width, 36.],
                            egui::Label::new(format!("{name} ({count})")).truncate(),
                        )
                        .on_hover_text(name);
                        if icon(ui, "Rename tag", "pencil").clicked() {
                            editor.pending = Some((name.clone(), Some(name.clone())));
                        }
                        if icon(ui, "Delete tag", "trash").clicked() {
                            editor.pending = Some((name.clone(), None));
                            editor.confirm = true;
                        }
                    }
                })
            });
        }
    }
    if let Some((old, new)) = editor.pending.clone() {
        if editor.confirm {
            let mut cancel = false;
            let modal=egui::Modal::new(egui::Id::new("tag warning")).show(ui.ctx(),|ui|{
 ui.set_width((ui.ctx().content_rect().width()-80.).clamp(160.,360.));
 ui.horizontal(|ui|{ui.heading(if new.is_some(){"Rename tag?"}else{"Delete tag?"});ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{cancel=icon(ui,"Close","close").clicked();});});
 if let Some(text)=&new{
 ui.label(format!("Renaming “{old}” to “{}” will update all photos with this tag. Matching tags will merge. You can’t undo this.",text.trim()));
 crate::v2::toggle(ui,&mut editor.skip,"Don’t ask again for tag renames");
 }else{ui.label(format!("This will remove “{old}” from all photos. You can’t undo this."));}
 ui.horizontal(|ui|{
 cancel|=ui.button("Cancel").clicked();
 apply=if new.is_some(){ui.button("Rename").clicked()}else{ui.button(destructive(ui,"Delete tag")).clicked()};
 });
 });
            if cancel || modal.should_close() {
                apply = false;
                editor.confirm = false;
                editor.skip = false;
                if new.is_none() {
                    editor.pending = None;
                }
            }
        }
        if apply {
            let result = match &new {
                Some(text) => app.rename_tag_globally(&old, text.trim()),
                None => app.delete_tag_globally(&old),
            };
            match result {
                Ok(()) => {
                    if new.is_some() && editor.skip {
                        app.settings_flow
                            .settings
                            .extra
                            .insert(SKIP.to_owned(), true.into());
                        if let Err(e) = app.persist_settings() {
                            app.settings_flow.settings.extra.remove(SKIP);
                            app.status = e;
                        }
                    }
                    let mut f = app.browse.cull_filter().clone();
                    if f.tag.as_ref().is_some_and(|t| t.eq_ignore_ascii_case(&old)) {
                        f.tag = new.map(|s| s.trim().into());
                        app.set_cull_filter(f);
                    }
                    keep_visible(app);
                    app.review.changes.remove_tags();
                    editor = Editor::default();
                }
                Err(e) => {
                    editor.error = Some(e);
                    editor.confirm = false;
                }
            }
        }
    }
    if let Some(e) = &editor.error {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    app.review.tags = editor;
}
