use super::*;

fn describe(location: &Location) -> String {
    let mut name = location
        .folder
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "Beside each original".to_owned());
    if !location.subfolder.is_empty() {
        name.push_str(" / ");
        name.push_str(&location.subfolder);
    }
    name
}

impl Choice {
    pub(crate) fn is_agent(&self) -> bool {
        self.request
    }
    pub(crate) fn ready(&self) -> bool {
        self.validate().is_ok()
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        if self.selected_folder && self.location.folder.is_none() {
            return Err("Choose an export folder.".into());
        }
        self.location.validate()
    }

    pub(crate) fn controls(
        &mut self,
        ui: &mut egui::Ui,
        pick_folder: impl FnOnce() -> Option<PathBuf>,
    ) {
        if self.request {
            ui.label("Your AI agent requested this export.");
            ui.add(egui::Label::new(egui::RichText::new(describe(&self.location)).strong()).wrap());
            if self.once {
                v2::note(ui, "Use this destination once.");
            } else {
                let hint = "Allow agents to export from this catalog to this destination without asking again.";
                v2::preview::toggle(
                    ui,
                    &mut self.remember,
                    "Allow future exports here",
                    v2::preview::Feature::Agents,
                    hint,
                );
                v2::note(
                    ui,
                    "For this catalog only. Change access in Settings under AI agents.",
                );
            }
            return;
        }
        let before = self.selected_folder;
        let label = ui.label("Export to");
        v2::dropdown("export destination")
            .width(ui.available_width())
            .selected_text(if before {
                "Selected folder"
            } else {
                "Beside each original"
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.selected_folder, false, "Beside each original");
                ui.selectable_value(&mut self.selected_folder, true, "Selected folder");
            })
            .response
            .labelled_by(label.id);
        if before != self.selected_folder {
            self.error = None;
        }
        if self.selected_folder {
            let mut path = self
                .location
                .folder
                .as_ref()
                .map_or_else(String::new, |p| p.to_string_lossy().into_owned());
            let choose = ui
                .horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let choose = crate::mouse_click::button(ui, "Choose…");
                        let field = v2::field(ui, &mut path)
                            .hint_text("Folder path")
                            .desired_width(ui.available_width().max(0.));
                        if ui.add(field).changed() {
                            self.location.folder = (!path.is_empty()).then(|| PathBuf::from(path));
                            self.error = None;
                        }
                        choose
                    })
                    .inner
                })
                .inner;
            if let Some(folder) = choose.then(pick_folder).flatten() {
                self.location.folder = Some(folder);
                self.error = None;
            }
        } else {
            self.location.folder = None;
        }
        ui.horizontal(|ui| {
            let hint = "Create or reuse a folder inside each export location.";
            let label = ui.label("Subfolder").on_hover_text(hint);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = v2::field(ui, &mut self.location.subfolder)
                    .hint_text("Optional")
                    .desired_width((ui.available_width() - 36.).clamp(40., 200.));
                if ui
                    .add(text)
                    .labelled_by(label.id)
                    .on_hover_text(hint)
                    .changed()
                {
                    self.error = None;
                }
            });
        });
        if let Err(e) = self.validate() {
            ui.add(
                egui::Label::new(egui::RichText::new(e).color(ui.visuals().error_fg_color)).wrap(),
            );
        }
    }
}

pub(crate) fn permission(app: &mut RpeApp, ui: &mut egui::Ui, on: bool) {
    if app.session.catalog.path().is_none() {
        return;
    }
    ui.add_space(12.);
    crate::ui_settings_overlay::heading(ui, "Export");
    let mut prefs = saved(app);
    let changed = ui
        .add_enabled_ui(on || prefs.approved, |ui| {
            v2::preview::toggle(
                ui,
                &mut prefs.approved,
                "Allow exports without asking",
                v2::preview::Feature::Agents,
                "Let agents save JPEGs from this catalog to the default destination.",
            )
            .changed()
        })
        .inner;
    v2::note(
        ui,
        format!("{} · This catalog only", describe(&prefs.location)),
    );
    if changed {
        if let Err(e) = save(app, prefs) {
            app.status = e;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn export_destination_dropdown_keeps_picker_explicit() {
        let (app, _) = crate::smoke_helpers::app_with_photos(1);
        let mut h = Harness::builder()
            .with_size(egui::vec2(320., 440.))
            .with_pixels_per_point(2.)
            .build_ui_state(
                |ui, (choice, calls): &mut (Choice, usize)| {
                    choice.controls(ui, || {
                        *calls += 1;
                        None
                    });
                },
                (Choice::new(&app), 0),
            );
        h.run();
        let click = |h: &mut Harness<'_, (Choice, usize)>, center: egui::Pos2| {
            let point = (center.to_vec2() / h.ctx.pixels_per_point()).to_pos2();
            h.hover_at(point);
            h.run();
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            h.run();
        };
        let center = h
            .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Export to")
            .rect()
            .center();
        click(&mut h, center);
        let center = h.get_by_label("Selected folder").rect().center();
        click(&mut h, center);
        assert_eq!(h.state().1, 0);
        assert!(!h.state().0.ready());
        let center = h.get_by_label("Choose…").rect().center();
        click(&mut h, center);
        assert_eq!(h.state().1, 1);
        assert!(!h.state().0.ready());
    }
}
