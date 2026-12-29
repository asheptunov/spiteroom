use super::*;
use egui::Ui;

pub(super) fn show(ui: &mut Ui, ov: &mut ImportOverlay, catalog: &Catalog) -> bool {
    let settings = &mut ov.organization;
    if v2::toggle(ui, &mut settings.group, "Group into shoots")
        .on_hover_text("Start a shoot after a gap in capture times. Photos without a time zone group separately by camera time.")
        .changed()
    {
        ov.settings_message = None;
        ov.gallery.mode=None;
    }
    if settings.group {
        ui.horizontal(|ui| {
            ui.label("New shoot after");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                v2::dropdown("shoot gap presets")
                    .width(24.)
                    .selected_text("")
                    .show_ui(ui, |ui| {
                        for m in [15, 30, 45, 60, 90, 120, 180, 240] {
                            ui.selectable_value(&mut ov.gap, m, format!("{m} min"));
                        }
                    })
                    .response
                    .on_hover_text("Choose a preset interval");
                ui.add(
                    egui::DragValue::new(&mut ov.gap)
                        .range(1..=1440)
                        .suffix(" min")
                        .speed(1),
                )
                .on_hover_text("Click to enter 1 to 1440 minutes, or drag to adjust.");
            });
        });
        ui.weak("Click the number to type minutes or choose a preset.");
    }
    if v2::toggle(ui, &mut settings.managed, "Manage folders")
        .on_hover_text("Organize new photos in dated folders under one library folder.")
        .changed()
    {
        ov.settings_message = None;
        ov.move_files = false;
        if settings.managed {
            ov.extract_frames = false;
        }
    }
    if settings.managed {
        ui.horizontal(|ui| {
            ui.label("This import");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.selectable_value(&mut ov.move_files, true, "Move");
                ui.selectable_value(&mut ov.move_files, false, "Copy");
            });
        });
        if ov.move_files {
            ui.label("Move originals and XMP files on this drive. Other catalogs may lose track of the files. Check your backup first.");
        } else {
            ui.weak("Copy new photos into dated folders and keep the source files.");
        }
        ui.horizontal(|ui| {
            ui.label("Library folder");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Choose…").clicked() {
                    if let Some(dir) = platform::pick_folder() {
                        settings.root = dir;
                        ov.settings_message = None;
                    }
                }
            });
        });
        if settings.root.as_os_str().is_empty() {
            ui.weak("Choose a library folder for new photos.");
        } else {
            ui.label(format!(
                "{} into dated folders under {}",
                if ov.move_files { "Move" } else { "Copy" },
                settings.destination().display()
            ));
        }
    }
    if !settings.managed {
        ui.weak("Add photos in place or choose a folder for copies below.");
    }
    if (settings.group || settings.managed)
        && rpe_catalog::organization::needs_upgrade(catalog).unwrap_or(true)
    {
        ui.label("Saving or importing will back up this catalog and upgrade it. Spiteroom 0.6 can only open the backup.");
    }
    ui.horizontal(|ui| {
        ui.label("Import defaults");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(
                    !settings.managed || !settings.root.as_os_str().is_empty(),
                    egui::Button::new("Save"),
                )
                .on_hover_text("Save grouping and folder preferences. Choose moves separately for each import.")
                .clicked()
            {
                ov.settings_message = Some(match settings.save(catalog) {
                    Ok(()) => "Saved for this catalog.".into(),
                    Err(e) => format!("Could not save settings. {e}"),
                });
            }
        });
    });
    if let Some(msg) = &ov.settings_message {
        ui.label(msg);
    }
    let managed = settings.managed;
    if !v2::enabled(ui.ctx()) && settings.group && ov.rows.iter().any(|(_, checked)| *checked) {
        let summary = super::gallery::plan::selected(ui, ov);
        ui.label(format!("Suggested shoots ({})", summary.shoots.len()))
            .on_hover_text("Preview checked files. Import skips identical copies.");
        for super::gallery::plan::Shoot {
            hovered_time: _,
            members: _,
            date,
            existing,
            start,
            end,
            count,
        } in summary.shoots
        {
            let name = match existing {
                Some(name) => format!("Add to {name}"),
                None => format!("New shoot · {date}"),
            };
            ui.label(name);
            let unit = if count == 1 { "file" } else { "files" };
            let time = if start == end {
                start
            } else {
                format!("{start}–{end}")
            };
            ui.weak(format!("{time} · {count} {unit}"));
        }
        if summary.missing > 0 {
            ui.weak(format!("Could not read {} files.", summary.missing));
        }
        if summary.pending > 0 {
            ui.weak(format!("Reading dates for {} photos…", summary.pending));
        }
        if summary.undated > 0 {
            ui.weak(format!(
                "{} without a capture time will import ungrouped.",
                summary.undated
            ));
        }
    }
    managed
}

#[test]
fn import_switches_are_independent_in_both_interfaces() {
    use egui_kittest::{kittest::Queryable, Harness};
    for gallery in [false, true] {
        let mut flow = crate::import_flow::ImportFlow::new();
        flow.open();
        let catalog = Catalog::open_in_memory().unwrap();
        let mut h = Harness::new_ui_state(
            move |ui, ov: &mut ImportOverlay| {
                if v2::enabled(ui.ctx()) != gallery {
                    v2::enable(ui.ctx(), gallery);
                }
                ui.set_width(280.);
                show(ui, ov, &catalog);
            },
            flow.overlay.take().unwrap(),
        );
        h.run_steps(6);
        h.get_by_label("Group into shoots").focus();
        h.run_steps(6);
        h.key_press(egui::Key::Space);
        h.run_steps(6);
        assert!(h.state().organization.group);
        assert!(!h.state().needs_destination());
        h.get_by_label("Manage folders").click();
        h.run_steps(6);
        assert!(h.state().needs_destination());
        assert!(h.state().organization.group);
        assert!(!h.state().extract_frames);
        h.get_by_label("Move").click();
        h.run_steps(6);
        assert!(h.state().move_files);
        h.get_by_label("Manage folders").click();
        h.run_steps(6);
        assert!(!h.state().move_files);
        h.run_steps(6);
        assert!(!h.state().needs_destination());
        assert!(h.state().organization.group);
    }
}
