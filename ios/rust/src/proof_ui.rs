use super::{Intent, Proof};
use eframe::egui::{self, Align, Layout, Ui};

const HELP: &str = "Preview colors with an RGB output profile without changing your edits.";
const RELATIVE: &str =
    "Preserve reproducible colors and map other colors to the closest available match.";
const PERCEPTUAL: &str =
    "Fit colors into the output range while preserving differences between colors.";
const CONTROL: f32 = 44.0;

fn intent_label(intent: Intent) -> &'static str {
    match intent {
        Intent::RelativeColorimetric => "Relative",
        Intent::Perceptual => "Perceptual",
    }
}

impl Proof {
    pub(in crate::app) fn controls(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        ui.heading("Soft proof");
        ui.separator();
        // Keep the header visible and allow all actions on a compact tablet.
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.picking {
                    ui.label("Choose an RGB ICC or ICM profile in Files.");
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                #[cfg(target_os = "ios")]
                if self.grant.is_some() {
                    ui.label("Preparing profile…");
                    if ui
                        .add_sized(
                            [ui.available_width(), CONTROL],
                            egui::Button::new("Cancel")
                                .stroke(egui::Stroke::new(1.0, ui.visuals().error_fg_color)),
                        )
                        .clicked()
                    {
                        self.grant = None;
                    }
                    return;
                }
                if self.pending.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if self.cancelled {
                            "Canceling…"
                        } else {
                            "Preparing profile…"
                        });
                    });
                    if !self.cancelled
                        && ui
                            .add_sized(
                                [ui.available_width(), CONTROL],
                                egui::Button::new("Cancel")
                                    .stroke(egui::Stroke::new(1.0, ui.visuals().error_fg_color)),
                            )
                            .clicked()
                    {
                        self.cancel_preparation();
                    }
                    return;
                }
                if let Some(offer) = &self.offer {
                    ui.add(egui::Label::new(&offer.name).truncate())
                        .on_hover_text(&offer.name);
                    ui.label(format!(
                        "This profile doesn’t support {} intent.",
                        intent_label(self.choice.intent())
                    ));
                    let accept = ui
                        .add_sized(
                            [ui.available_width(), CONTROL],
                            egui::Button::new(format!("Use {}", intent_label(offer.intent))),
                        )
                        .clicked();
                    let dismiss_button = if self.choice.selected.is_some() {
                        egui::Button::new("Keep current profile")
                    } else {
                        egui::Button::new("Cancel")
                            .stroke(egui::Stroke::new(1.0, ui.visuals().error_fg_color))
                    };
                    let dismiss = ui
                        .add_sized([ui.available_width(), CONTROL], dismiss_button)
                        .clicked();
                    if accept || dismiss {
                        if let Some(offer) = self.offer.take() {
                            if accept {
                                changed |= self.activate(offer);
                            }
                        }
                    }
                    return;
                }
                if self.choice.selected.is_none() {
                    ui.label(HELP);
                }
                ui.horizontal(|ui| {
                    ui.label("Profile");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_sized([100.0, CONTROL], egui::Button::new("Choose…"))
                            .on_hover_text("Choose an RGB ICC or ICM profile in Files.")
                            .clicked()
                        {
                            #[cfg(target_os = "ios")]
                            {
                                self.picking = crate::files::pick_profile();
                                self.error = (!self.picking)
                                    .then_some("Files is unavailable. Try again.".into());
                            }
                        }
                    });
                });
                if let Some(selected) = &self.choice.selected {
                    ui.horizontal(|ui| {
                        ui.label("Selected");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(egui::Label::new(&selected.name).truncate())
                                .on_hover_text(&selected.name);
                        });
                    });
                    changed |= super::super::tablet::switch::toggle(
                        ui,
                        &mut self.choice.enabled,
                        "Show soft proof",
                        HELP,
                    );
                    let mut next = selected.intent;
                    ui.horizontal(|ui| {
                        let label = intent_help(ui);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().interact_size.y = CONTROL;
                            let picker = egui::ComboBox::from_id_salt("proof-intent")
                                .width(104.0)
                                .selected_text(intent_label(next))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut next,
                                        Intent::RelativeColorimetric,
                                        "Relative",
                                    )
                                    .on_hover_text(RELATIVE);
                                    ui.selectable_value(
                                        &mut next,
                                        Intent::Perceptual,
                                        "Perceptual",
                                    )
                                    .on_hover_text(PERCEPTUAL);
                                })
                                .response
                                .labelled_by(label.id);
                            let help = if next == Intent::Perceptual {
                                PERCEPTUAL
                            } else {
                                RELATIVE
                            };
                            if picker.has_focus() {
                                picker.show_tooltip_text(help);
                            }
                            picker.on_hover_text(help);
                        });
                    });
                    if selected.intent != next {
                        self.choose_intent(ui.ctx(), next);
                    }
                    if ui
                        .add_sized(
                            [ui.available_width(), CONTROL],
                            egui::Button::new("Clear proof"),
                        )
                        .on_hover_text("Remove the output profile from the preview.")
                        .clicked()
                    {
                        changed |= self.choice.clear();
                        self.error = None;
                    }
                }
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
            });
        changed
    }
}

fn intent_help(ui: &mut Ui) -> egui::Response {
    let id = ui.id().with("proof-intent-help");
    let button = ui
        .button("Proof intent ⓘ")
        .on_hover_text("Choose how the profile maps colors into its available range.");
    button.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            "Proof intent help",
        )
    });
    let mut open = ui.data(|data| data.get_temp::<bool>(id).unwrap_or(false));
    if button.clicked() {
        open = !open;
    }
    if open {
        egui::Window::new("Proof intent")
            .id(id)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(240.0)
            .show(ui.ctx(), |ui| {
                ui.strong("Relative");
                ui.label(RELATIVE);
                ui.strong("Perceptual");
                ui.label(PERCEPTUAL);
            });
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            open = false;
        }
    }
    ui.data_mut(|data| data.insert_temp(id, open));
    button
}
