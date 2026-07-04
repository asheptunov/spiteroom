//! One consistent way to show long-running background work (#60): each
//! operation reports a [`TaskStatus`] and [`tasks_ui`] renders whatever is
//! active in a single strip — a label, a determinate bar or an indeterminate
//! spinner, and a Cancel button where the operation supports one — instead of
//! every feature growing its own bespoke indicator.

/// A background task's UI-facing snapshot for this frame.
pub struct TaskStatus {
    /// Short verb phrase, e.g. `"Importing"`.
    pub label: String,
    /// `(done, total)` for a determinate bar; `None` renders a spinner.
    pub progress: Option<(usize, usize)>,
    /// Whether to offer a Cancel button.
    pub cancelable: bool,
}

/// Render the active tasks inline (status-bar style). Returns the index of a
/// task whose Cancel button was clicked this frame, if any.
pub fn tasks_ui(ui: &mut egui::Ui, tasks: &[TaskStatus]) -> Option<usize> {
    let mut cancelled = None;
    for (i, task) in tasks.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(&task.label);
            match task.progress {
                Some((done, total)) => {
                    let frac = done as f32 / total.max(1) as f32;
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_width(140.0)
                            .text(format!("{done} / {total}")),
                    );
                }
                None => {
                    ui.add(egui::Spinner::new());
                }
            }
            if task.cancelable && ui.small_button("Cancel").clicked() {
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
        // The spinner requests repaint every frame, so run() would exceed
        // max_steps; step() paints exactly one frame.
        harness.step();

        // Both tasks render; only the cancelable one grows a Cancel button.
        harness.get_by_label("Importing");
        harness.get_by_label("Exporting");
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
