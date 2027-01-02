use super::keyboard::{self, Bindings, InputContext, KeybindingEntry};
use egui::{self, Event, Key, RawInput, Ui};
use std::path::PathBuf;

pub(super) struct Shortcuts {
    pub bindings: Bindings,
    path: Option<PathBuf>,
    draft: Option<Draft>,
    warning: Option<String>,
}

struct Draft {
    rows: Vec<KeybindingEntry>,
    capture: Option<usize>,
    error: Option<String>,
    confirm: Option<Confirm>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Reset,
    Discard,
}

fn editable(row: &KeybindingEntry) -> bool {
    // Escape is part of crop's modal dismissal behavior.
    row.id != "crop.cancel"
}

const SECTIONS: &[&str] = &["History", "Develop and Review", "Develop", "Crop"];

fn section(row: &KeybindingEntry) -> &'static str {
    match row.context {
        InputContext::App => SECTIONS[0],
        InputContext::Develop
            if keyboard::metadata_row(row)
                || matches!(row.id, "develop.previous-photo" | "develop.next-photo") =>
        {
            SECTIONS[1]
        }
        InputContext::Develop => SECTIONS[2],
        InputContext::Crop => SECTIONS[3],
    }
}

fn row_values(rows: &[KeybindingEntry]) -> Vec<(String, String)> {
    rows.iter()
        .map(|row| (row.id.to_owned(), row.binding.clone().unwrap_or_default()))
        .collect()
}

fn readable_error(mut error: String, rows: &[KeybindingEntry]) -> String {
    let mut rows: Vec<_> = rows.iter().collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.id.len()));
    for row in rows {
        let label = if row.is_alternate {
            format!("{} (alternate)", row.label)
        } else {
            row.label.clone()
        };
        error = error.replace(row.id, &format!("{} ({})", label, section(row)));
    }
    error.replace(
        " in overlapping contexts",
        ". Choose a different shortcut or clear one.",
    )
}

impl Shortcuts {
    pub fn new(path: Option<PathBuf>) -> Self {
        let (bindings, warning) = match path.as_deref().map(Bindings::load) {
            Some(Ok(bindings)) => (bindings, None),
            Some(Err(_)) => (
                Bindings::default(),
                Some("Could not read saved shortcuts. Default shortcuts are active.".into()),
            ),
            None => (Bindings::default(), None),
        };
        Self {
            bindings,
            path,
            draft: None,
            warning,
        }
    }

    pub fn editing(&self) -> bool {
        self.draft.is_some()
    }

    pub fn begin(&mut self) {
        self.draft = Some(Draft {
            rows: self.bindings.rows(),
            capture: None,
            error: self.warning.clone(),
            confirm: None,
        });
    }

    pub fn cancel(&mut self) {
        self.draft = None;
    }

    pub fn capture(&mut self, raw: &mut RawInput) {
        let Some(draft) = &mut self.draft else { return };
        let Some(index) = draft.capture else { return };
        if raw
            .events
            .iter()
            .any(|event| matches!(event, Event::PointerButton { pressed: true, .. }))
        {
            // Let the pressed control handle the pointer, including Cancel
            // beside the active capture, without changing its hit target.
            return;
        }
        let mut stroke = None;
        let mut unavailable = false;
        raw.events.retain(|event| match event {
            Event::Copy | Event::Cut | Event::Paste(_) => {
                unavailable = true;
                false
            }
            Event::Key { pressed: false, .. } => false,
            _ => {
                if let Some((key, mods, repeat)) = keyboard::pressed(event) {
                    if !repeat {
                        stroke.get_or_insert((key, mods));
                    }
                    return false;
                }
                true
            }
        });
        if let Some((key, mods)) = stroke {
            if key == Key::Escape {
                draft.capture = None;
                draft.error = None;
                return;
            }
            if let Some(binding) = keyboard::capture_binding(&draft.rows[index], key, mods) {
                draft.rows[index].binding = Some(binding);
                draft.capture = None;
                draft.error = None;
                return;
            }
            unavailable = true;
        }
        if unavailable {
            draft.error =
                Some("Shortcut unavailable. Press another key or Escape to cancel.".into());
        }
    }

    fn apply(&mut self) {
        let Some(draft) = &mut self.draft else { return };
        let result = Bindings::from_rows(&row_values(&draft.rows)).and_then(|bindings| {
            let path = self
                .path
                .as_deref()
                .ok_or("Settings storage is unavailable.")?;
            bindings
                .save(path)
                .map_err(|_| "Could not save shortcuts. Try again.".to_owned())?;
            Ok(bindings)
        });
        match result {
            Ok(bindings) => {
                self.bindings = bindings;
                self.draft = None;
                self.warning = None;
            }
            Err(error) => draft.error = Some(readable_error(error, &draft.rows)),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(draft) = &mut self.draft else { return };
        let mut cancel = false;
        let mut apply = false;
        let mut discard = false;
        let modal = super::tablet::dialog("keyboard-shortcuts", ctx).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(220., 550.));
            ui.set_height((ctx.content_rect().height() - 80.).clamp(260., 720.));
            ui.horizontal(|ui| {
                ui.heading("Keyboard shortcuts");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    cancel = ui
                        .add_sized([62., 44.], egui::Button::new("Close"))
                        .clicked();
                });
            });
            ui.label("Select a shortcut, then press the new keys.");
            ui.weak(
                "Undo also works in Review. Rating, flag and label shortcuts also work in Photos.",
            );
            let mut footer_height = if ui.available_width() < 250. {
                116.
            } else {
                70.
            };
            if draft.error.is_some() {
                footer_height += 54.;
            }
            if draft.confirm.is_some() {
                footer_height += 32.;
            }
            let height = (ui.available_height() - footer_height).max(100.);
            egui::ScrollArea::vertical()
                .max_height(height)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                .show(ui, |ui| {
                    if draft.confirm.is_some() {
                        ui.disable();
                    }
                    for &heading in SECTIONS {
                        ui.heading(heading);
                        for (index, row) in draft.rows.iter_mut().enumerate() {
                            if section(row) == heading {
                                let response = ui
                                    .push_id(row.id, |ui| {
                                        shortcut_row(ui, row, draft.capture == Some(index))
                                    })
                                    .inner;
                                if response == RowAction::Change {
                                    draft.capture = Some(index);
                                    draft.error = None;
                                } else if response == RowAction::Clear {
                                    row.binding = None;
                                    draft.capture = None;
                                    draft.error = None;
                                } else if response == RowAction::CancelCapture {
                                    draft.capture = None;
                                    draft.error = None;
                                }
                            }
                        }
                        ui.separator();
                    }
                    ui.heading("Keyboard navigation");
                    fixed_row(ui, "Move focus", "Tab / Shift+Tab");
                    fixed_row(ui, "Activate focused control", "Enter");
                    fixed_row(ui, "Dismiss dialog", "Escape");
                });
            if let Some(error) = &draft.error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            ui.separator();
            if let Some(confirm) = draft.confirm {
                ui.label(match confirm {
                    Confirm::Reset => "Restore all default shortcuts?",
                    Confirm::Discard => "Discard shortcut changes?",
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Cancel").clicked() {
                        draft.confirm = None;
                    }
                    let label = match confirm {
                        Confirm::Reset => "Reset defaults",
                        Confirm::Discard => "Discard changes",
                    };
                    let response = ui.add(
                        egui::Button::new(label)
                            .stroke(egui::Stroke::new(1., egui::Color32::LIGHT_RED)),
                    );
                    #[cfg(test)]
                    remember_control(ui, "shortcut-confirm", &response);
                    if response.clicked() {
                        match confirm {
                            Confirm::Reset => {
                                draft.rows = Bindings::default().rows();
                                draft.capture = None;
                                draft.error = None;
                                draft.confirm = None;
                            }
                            Confirm::Discard => discard = true,
                        }
                    }
                });
            } else {
                let footer = |ui: &mut Ui| {
                    let reset = ui.add_sized([104., 44.], egui::Button::new("Reset defaults"));
                    #[cfg(test)]
                    remember_control(ui, "shortcut-reset", &reset);
                    if reset.clicked() {
                        draft.confirm = Some(Confirm::Reset);
                        draft.capture = None;
                    }
                    if ui.available_width() < 140. {
                        ui.end_row();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let response = ui.add_enabled(
                            draft.capture.is_none(),
                            egui::Button::new("Apply").min_size(egui::vec2(62., 44.)),
                        );
                        #[cfg(test)]
                        remember_control(ui, "shortcut-apply", &response);
                        apply = response.clicked();
                        cancel |= ui
                            .add_sized([62., 44.], egui::Button::new("Cancel"))
                            .clicked();
                    });
                };
                ui.horizontal_wrapped(footer);
            }
        });
        if apply {
            self.apply();
        } else if discard {
            self.cancel();
        } else if cancel || modal.should_close() {
            if draft.confirm.is_some() && !cancel {
                draft.confirm = None;
            } else if row_values(&draft.rows) != row_values(&self.bindings.rows()) {
                draft.confirm = Some(Confirm::Discard);
                draft.capture = None;
            } else {
                self.cancel();
            }
        }
    }
}

#[derive(PartialEq, Eq)]
enum RowAction {
    None,
    Change,
    Clear,
    CancelCapture,
}

fn shortcut_row(ui: &mut Ui, row: &KeybindingEntry, capturing: bool) -> RowAction {
    let mut action = RowAction::None;
    ui.horizontal(|ui| {
        let label = if row.is_alternate {
            format!("{} (alternate)", row.label)
        } else {
            row.label.clone()
        };
        let label_width = (ui.available_width() - 180.).max(36.);
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, 44.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(label_width);
                ui.add(egui::Label::new(label).wrap());
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let binding = row.binding.as_deref().unwrap_or("None");
            if editable(row) {
                let secondary_label = if capturing { "Cancel" } else { "Clear" };
                let secondary = ui.add_enabled(
                    capturing || row.binding.is_some(),
                    egui::Button::new(secondary_label).min_size(egui::vec2(56., 44.)),
                );
                let accessible = if capturing {
                    "Cancel shortcut capture".into()
                } else {
                    format!("Clear {}", row.label)
                };
                secondary.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        secondary.enabled(),
                        accessible.clone(),
                    )
                });
                #[cfg(test)]
                remember_control(ui, &format!("shortcut-secondary-{}", row.id), &secondary);
                if secondary.on_hover_text(accessible).clicked() {
                    action = if capturing {
                        RowAction::CancelCapture
                    } else {
                        RowAction::Clear
                    };
                }
                let text = if capturing {
                    "Press keys"
                } else if binding == "None" {
                    "Unassigned"
                } else {
                    binding
                };
                let button = egui::Button::new(text)
                    .truncate()
                    .min_size(egui::vec2(104., 44.))
                    .selected(capturing);
                let response = ui.add_sized([104., 44.], button);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        response.enabled(),
                        format!("{} shortcut, {text}", row.label),
                    )
                });
                #[cfg(test)]
                remember_control(ui, row.id, &response);
                if response
                    .on_hover_text(format!(
                        "{} shortcut. Default: {}",
                        row.label, row.default_binding
                    ))
                    .clicked()
                {
                    action = RowAction::Change;
                }
            } else {
                ui.label(binding);
            }
        });
    });
    action
}

fn fixed_row(ui: &mut Ui, label: &str, binding: &str) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(binding);
        });
    });
}

#[cfg(test)]
fn remember_control(ui: &Ui, name: &str, response: &egui::Response) {
    ui.ctx()
        .data_mut(|data| data.insert_temp(egui::Id::new(name), response.rect));
}

#[cfg(test)]
#[path = "shortcut_settings_tests.rs"]
mod tests;
