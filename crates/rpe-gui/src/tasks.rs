//! One consistent way to show long-running background work (#60): each
//! operation reports a [`TaskStatus`] and [`tasks_ui`] renders whatever is
//! active in a single strip — a label, a determinate bar or an indeterminate
//! status label, and a Cancel button where the operation supports one — instead of
//! every feature growing its own bespoke indicator.

/// A background task's UI-facing snapshot for this frame.
pub struct TaskStatus {
    /// Short verb phrase, e.g. `"Importing"`.
    pub label: String,
    /// `(done, total)` for a determinate bar; `None` renders a compact status label.
    pub progress: Option<(usize, usize)>,
    /// Whether to offer a Cancel button.
    pub cancelable: bool,
}

pub(crate) fn cancel_button(ui: &mut egui::Ui, label: &str) -> bool {
    let stroke = egui::Stroke::new(1., ui.visuals().error_fg_color);
    ui.add(egui::Button::new(label).stroke(stroke)).clicked()
}

/// Give indeterminate work one quiet text label while retaining background polling.
pub(crate) fn pending(ui: &mut egui::Ui, label: impl Into<egui::RichText>) {
    ui.weak(label);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
}

/// Render the active tasks inline (status-bar style). Returns the index of a
/// task whose Cancel button was clicked this frame, if any.
pub fn tasks_ui(ui: &mut egui::Ui, tasks: &[TaskStatus]) -> Option<usize> {
    let mut cancelled = None;
    for (i, task) in tasks.iter().enumerate() {
        ui.horizontal(|ui| {
            let room = (ui.available_width() - 230.).max(64.);
            ui.scope(|ui| {
                ui.set_max_width(room);
                if task.progress.is_some_and(|(_, total)| total > 0) {
                    ui.add(egui::Label::new(&task.label).truncate());
                } else {
                    let label = format!("{}…", task.label.trim_end_matches(['.', '…']));
                    ui.add(egui::Label::new(egui::RichText::new(label).weak()).truncate());
                }
            });
            match task.progress.filter(|&(_, total)| total > 0) {
                Some((done, total)) => {
                    let frac = done as f32 / total.max(1) as f32;
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_width(140.0)
                            .text(format!("{done} / {total}")),
                    );
                }
                None => {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
            if task.cancelable && cancel_button(ui, "Cancel") {
                cancelled = Some(i);
            }
        });
    }
    cancelled
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn strip_renders_each_task_and_reports_the_cancel_click() {
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, cancelled: &mut Option<usize>| {
                let tasks = [
                    TaskStatus {
                        label: "Importing".into(),
                        progress: Some((3, 10)),
                        cancelable: true,
                    },
                    TaskStatus {
                        label: "Exporting".into(),
                        progress: None,
                        cancelable: false,
                    },
                ];
                if let Some(i) = tasks_ui(ui, &tasks) {
                    *cancelled = Some(i);
                }
            },
            None,
        );
        harness.step();

        // Both tasks render; only the cancelable one grows a Cancel button.
        harness.get_by_label("Importing");
        harness.get_by_label("Exporting…");
        let cancels: Vec<_> = harness.get_all_by_label("Cancel").collect();
        assert_eq!(cancels.len(), 1, "one Cancel: the import's");

        harness.get_by_label("Cancel").click();
        harness.step();
        assert_eq!(
            *harness.state(),
            Some(0),
            "the click names the importing task"
        );
    }
}
