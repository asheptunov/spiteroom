use super::*;

pub(in super::super) fn controls(
    ui: &mut Ui,
    ov: &mut ImportOverlay,
    organization_available: bool,
) {
    let mut mode = ov.gallery.current(ov);
    ui.horizontal_wrapped(|ui| {
        ui.label("Group by");
        v2::dropdown("import groups")
            .selected_text(mode.label())
            .show_ui(ui, |ui| {
                for choice in [Mode::None, Mode::Shoots, Mode::Folders] {
                    if choice == Mode::Shoots && !organization_available {
                        continue;
                    }
                    if choice == Mode::Shoots && !ov.organization.group {
                        ui.add_enabled(false, egui::Button::selectable(false, choice.label()))
                            .on_disabled_hover_text(
                                "Open Folders and turn on Group into shoots under Destination.",
                            );
                        continue;
                    }
                    if ui
                        .selectable_value(&mut mode, choice, choice.label())
                        .changed()
                    {
                        ov.gallery.mode = Some(choice);
                        ov.gallery.cancel_edit();
                    }
                }
            });
        let view = &mut ov.gallery;
        if mode == Mode::Shoots
            && !view.edits.groups.is_empty()
            && ui
                .button("Reset grouping")
                .on_hover_text(
                    "Remove manual splits and merges and regroup by the selected interval.",
                )
                .clicked()
        {
            view.reset_groups();
        }
        if mode != Mode::None && !view.visible.is_empty() {
            let all = view.visible.iter().all(|id| view.closed.contains(id));
            if ui
                .button(if all { "Expand all" } else { "Collapse all" })
                .clicked()
            {
                if all {
                    view.closed.clear()
                } else {
                    view.closed.extend(&view.visible)
                }
            }
        }
    });
}
