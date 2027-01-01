use super::*;
impl PanicRecoveryFlow {
    pub(crate) fn reports(&mut self, ui: &mut egui::Ui) {
        let mut command = None;
        if self.pending.is_empty() && self.archive.is_empty() && self.queued == 0 {
            crate::v2::note(ui, "No crash reports.");
        }
        if self.queued > 0 {
            ui.label(format!("{} queued for delivery", self.queued));
        }
        ui.add_enabled_ui(!self.busy, |ui| {
            for report in &self.pending {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&report.captured_at);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::v2::icon(ui, "Delete report", "trash").clicked() {
                            command = Some(Command::Delete(report.source_file.clone()));
                        }
                        if ui.button("Dismiss").clicked() {
                            command = Some(Command::Dismiss(report.source_file.clone()));
                        }
                        if ui.button("Review").clicked() {
                            command = Some(Command::Dismiss(report.source_file.clone()));
                            self.review = Some(report.clone());
                        }
                    });
                });
            }
            for name in &self.archive {
                ui.horizontal_wrapped(|ui| {
                    let sent = name.ends_with(".sent");
                    let when = name
                        .split('-')
                        .nth(1)
                        .and_then(|s| s.parse::<i64>().ok())
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map_or_else(
                            || name.clone(),
                            |d| d.format("%Y-%m-%d %H:%M UTC").to_string(),
                        );
                    ui.label(format!("{when} · {}", if sent { "Sent" } else { "Read" }));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::v2::icon(ui, "Delete archived report", "trash").clicked() {
                            command = Some(Command::Archive(name.clone(), false));
                        }
                        if ui.button("Review").clicked() {
                            command = Some(Command::ReviewArchive(name.clone()))
                        }
                        if !sent
                            && ui
                                .button("Mark unread")
                                .on_hover_text("Return this report to the review list.")
                                .clicked()
                        {
                            command = Some(Command::Archive(name.clone(), true));
                        }
                    });
                });
            }
        });
        if let Some(c) = command {
            self.dispatch(c);
        }
        if self.busy {
            crate::tasks::pending(ui, "Working…");
        } else if let Some(message) = &self.message {
            ui.label(message);
        }
    }
}

pub(super) fn metadata_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(label);
    ui.monospace(value);
    ui.end_row();
}

pub(super) fn readonly_text(ui: &mut egui::Ui, value: &str, rows: usize) {
    let mut visible = value.to_owned();
    ui.add(
        crate::v2::text_area(ui, &mut visible)
            .font(egui::TextStyle::Monospace)
            .desired_width(f32::INFINITY)
            .desired_rows(rows)
            .interactive(false),
    );
}
