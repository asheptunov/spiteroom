use super::*;
use egui::Id;

pub(crate) fn begin_primary_delete_prompt(app: &mut RpeApp, primary_id: DevelopVersionId) {
    let Some(asset_id) = app.develop.working_id else {
        return;
    };
    if !app
        .develop
        .develop_versions
        .iter()
        .any(|version| version.id != primary_id && !version.is_primary)
    {
        return;
    }
    let Some(primary_ordinal) = app
        .develop
        .develop_versions
        .iter()
        .find(|version| version.id == primary_id && version.is_primary)
        .map(|version| version.ordinal)
    else {
        return;
    };
    app.develop.primary_delete = Some(crate::develop_state::PrimaryDeletePrompt {
        asset_id,
        primary_id,
        primary_ordinal,
        replacement_id: None,
        replacement_ordinal: None,
    });
}

pub(crate) fn primary_delete_prompt(app: &mut RpeApp, ui: &mut egui::Ui) {
    let Some(mut prompt) = app.develop.primary_delete else {
        return;
    };
    if app.develop.working_id != Some(prompt.asset_id) {
        app.develop.primary_delete = None;
        return;
    }
    let Some(primary_name) = app
        .develop
        .develop_versions
        .iter()
        .find(|version| {
            version.id == prompt.primary_id
                && version.ordinal == prompt.primary_ordinal
                && version.is_primary
        })
        .map(|version| version.name.clone())
    else {
        app.develop.primary_delete = None;
        return;
    };
    let key = Id::new(("delete-primary-version-prompt", prompt.asset_id));
    let versions: Vec<_> = app
        .develop
        .develop_versions
        .iter()
        .filter(|version| !version.is_primary && version.id != prompt.primary_id)
        .map(|version| (version.id, version.ordinal, version.name.clone()))
        .collect();
    let mut confirm = false;
    let mut cancel = false;
    egui::Window::new("Choose replacement Primary")
        .id(key)
        .collapsible(false)
        .resizable(false)
        .show(ui.ctx(), |ui| {
            ui.label("Choose the surviving version that will become Primary.");
            ui.label(format!("Deleting {primary_name} permanently removes its edits, History, and Snapshots. The photo and surviving versions are kept."));
            egui::ComboBox::from_id_salt(key.with("replacement"))
                .selected_text(
                    prompt
                        .replacement_id
                        .and_then(|id| {
                            versions.iter().find(|(version, ordinal, _)| {
                                *version == id && Some(*ordinal) == prompt.replacement_ordinal
                            })
                        })
                        .map(|(_, _, name)| name.as_str())
                        .unwrap_or("Choose a version…"),
                )
                .show_ui(ui, |ui| {
                    for (id, ordinal, name) in &versions {
                        if ui
                            .selectable_value(&mut prompt.replacement_id, Some(*id), name)
                            .clicked()
                        {
                            prompt.replacement_ordinal = Some(*ordinal);
                        }
                    }
                });
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel").clicked();
                confirm = ui
                    .add_enabled(
                        versions.iter().any(|(id, ordinal, _)| {
                            Some(*id) == prompt.replacement_id && Some(*ordinal) == prompt.replacement_ordinal
                        }),
                        egui::Button::new("Delete Primary"),
                    )
                    .clicked();
            });
        });
    app.develop.primary_delete = if confirm || cancel {
        None
    } else {
        Some(prompt)
    };
    if confirm {
        if let (Some(replacement), Some(ordinal)) =
            (prompt.replacement_id, prompt.replacement_ordinal)
        {
            app.delete_version_with_primary(
                prompt.primary_id,
                Some(prompt.primary_ordinal),
                Some((replacement, ordinal)),
            );
        }
    }
}
