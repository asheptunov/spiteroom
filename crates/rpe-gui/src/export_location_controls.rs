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
        self.location.validate().is_ok()
    }

    pub(crate) fn controls(&mut self, ui: &mut egui::Ui) {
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
        let choose = ui
            .horizontal_wrapped(|ui| {
                ui.label("Export to");
                let custom = self.location.folder.is_some();
                if ui.radio(!custom, "Beside each original").clicked() && custom {
                    self.location.folder = None;
                    self.error = None;
                }
                ui.radio(self.location.folder.is_some(), "Selected folder")
                    .clicked()
                    && self.location.folder.is_none()
            })
            .inner;
        let custom = self.location.folder.is_some();
        if let Some(path) = &self.location.folder {
            ui.add(egui::Label::new(path.display().to_string()).wrap());
        }
        let change = custom && crate::mouse_click::button(ui, "Change folder…");
        if let Some(folder) = (choose || change).then(platform::pick_folder).flatten() {
            self.location.folder = Some(folder);
            self.error = None;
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
        if let Err(e) = self.location.validate() {
            ui.colored_label(ui.visuals().error_fg_color, e);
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
