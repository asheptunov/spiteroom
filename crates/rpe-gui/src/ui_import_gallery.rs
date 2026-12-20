//! Import uses the same four panel anchors as Library, with its own active lens.
use super::*;
use crate::v2_glass::Side;
use egui::{Align, Context, Id, Layout, Ui};
const SKIP: &str = "skip_leave_import_warning";

pub(super) fn burst(ui: &mut Ui, ov: &mut ImportOverlay) {
    use rpe_catalog::RollPolicy::{First, Skip, Unpack};
    let choices = [
        (
            Unpack,
            true,
            "All frames as separate DNGs",
            "Save one DNG per frame. This requires extra storage.",
        ),
        (
            Unpack,
            false,
            "All frames in one file",
            "Edit frames individually while keeping them together in the burst file.",
        ),
        (
            First,
            false,
            "First frame only",
            "Import only the first frame. Keep the entire burst file.",
        ),
        (
            Skip,
            false,
            "Skip bursts",
            "Ignore multi-frame burst files during import.",
        ),
    ];
    let mut choice = (ov.rolls, ov.rolls == Unpack && ov.extract_frames);
    let (_, _, label, hint) = choices
        .iter()
        .copied()
        .find(|(policy, extract, ..)| (*policy, *extract) == choice)
        .expect("every burst mode has a label");
    crate::v2::dropdown("import_rolls")
        .selected_text(label)
        .show_ui(ui, |ui| {
            for (policy, extract, title, help) in choices {
                ui.selectable_value(&mut choice, (policy, extract), title)
                    .on_hover_text(help);
            }
        })
        .response
        .on_hover_text(hint);
    (ov.rolls, ov.extract_frames) = choice;
}

#[derive(Default)]
struct Actions {
    scan: bool,
    pick: bool,
    import: bool,
}
fn folders(ui: &mut Ui, ov: &mut ImportOverlay, a: &mut Actions) {
    v2::section(ui, "Source", true, |ui| {
        if ui.button("Choose folder…").clicked() {
            a.pick = true;
        }
        let r = ui.add(
            v2::field(&mut ov.dir)
                .hint_text("Folder path")
                .desired_width(ui.available_width() - 24.),
        );
        if r.changed() {
            drop::reset(ui.ctx());
            ov.scanned = false;
            ov.rows.clear();
            ov.error = None;
        }
        a.scan |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        a.scan |= v2::toggle(ui, &mut ov.recursive, "Include subfolders").changed()
            && (ov.scanned || !ov.dir.is_empty());
        a.scan |= ui.button("Scan").clicked();
    });
    v2::section(ui, "Destination", true, |ui| {
        if !ov.copy {
            ui.label("Add uses the original location. Choose Copy in Import options to set a destination.");
            return;
        }
        if ui.button("Choose destination…").clicked() {
            if let Some(dir) = platform::pick_folder() {
                ov.copy_dest = dir.display().to_string();
            }
        }
        ui.add(
            v2::field(&mut ov.copy_dest)
                .hint_text("Destination folder")
                .desired_width(ui.available_width() - 24.),
        );
        v2::toggle(ui, &mut ov.dated, "Dated subfolders");
    });
}
fn warning(ui: &mut Ui, ov: &ImportOverlay) {
    if ov.extract_frames && ov.rolls == rpe_catalog::RollPolicy::Unpack {
        if ov.copy {
            ui.small("Separate DNGs need extra space. Copy keeps your original bursts.");
        } else {
            ui.colored_label(ui.visuals().error_fg_color,"After verifying the DNGs, Spiteroom will move the original bursts to the Trash or Recycle Bin. Choose Copy to keep them.");
        }
    }
}
fn options(ui: &mut Ui, ov: &mut ImportOverlay) {
    v2::section(ui, "Files", true, |ui| {
        ui.horizontal(|ui| {
            ui.label("File handling");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                v2::dropdown("file handling")
                    .selected_text(if ov.copy {
                        "Copy to a folder"
                    } else {
                        "Add in place"
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut ov.copy, false, "Add in place")
                            .on_hover_text("Use the current folder.");
                        ui.selectable_value(&mut ov.copy, true, "Copy to a folder")
                            .on_hover_text("Keep the original files and import copies.");
                    });
            });
        });
        if ov.copy && ov.copy_dest.trim().is_empty() {
            ui.label("Choose a destination in Folders.");
        }
    });
    v2::section(ui, "Frames", true, |ui| {
        ui.horizontal(|ui| {
            ui.label("RAW bursts");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| burst(ui, ov));
        });
        warning(ui, ov);
    });
}

fn summary(ui: &mut Ui, ov: &ImportOverlay) -> usize {
    let selected = ov.rows.iter().filter(|(_, b)| *b).count();
    let bytes = ov
        .rows
        .iter()
        .filter(|(_, b)| *b)
        .map(|(c, _)| c.file_size)
        .sum();
    ui.label(format!(
        "{selected} of {} checked ({})",
        ov.rows.len(),
        fmt_bytes(bytes)
    ));
    let dups = ov.rows.iter().filter(|(c, _)| c.already_imported).count();
    if dups > 0 {
        ui.weak(format!("{dups} already in catalog"));
    }
    selected
}

fn panel(ui: &mut Ui, side: Side, ov: &mut ImportOverlay, a: &mut Actions, busy: bool) {
    match side {
        Side::Left => folders(ui, ov, a),
        Side::Right => options(ui, ov),
        Side::Top => {
            summary(ui, ov);
            ui.horizontal_wrapped(|ui| {
                for (label, value) in [("Check all", true), ("Uncheck all", false)] {
                    if ui.button(label).clicked() {
                        for (c, checked) in &mut ov.rows {
                            *checked = value && !c.already_imported;
                        }
                    }
                }
            });
            ui.weak("Drag to highlight photos. Click a highlighted checkbox to change the group.");
        }
        Side::Bottom => {
            let count = summary(ui, ov);
            if ov.copy {
                if ov.copy_dest.trim().is_empty() {
                    ui.label("Choose a destination in Folders first.");
                } else {
                    ui.label(format!("Copy to {}", ov.copy_dest));
                }
            } else {
                ui.label("Add in place");
            }
            warning(ui, ov);
            let ready = count > 0 && !busy && (!ov.copy || !ov.copy_dest.trim().is_empty());
            a.import = ui
                .add_enabled(ready, egui::Button::new("Import checked photos"))
                .clicked();
            if busy {
                ui.small("An import is already running.");
            }
        }
        _ => {}
    }
}

fn key() -> Id {
    Id::new("pending import exit")
}
pub(super) fn show(app: &mut RpeApp, ctx: &Context) {
    let busy = app.import_flow.importer.is_busy();
    let Some(ov) = app.import_flow.overlay.as_mut() else {
        return;
    };
    let mut a = Actions::default();
    let title = if ov.rows.is_empty() {
        "Import photos".to_owned()
    } else {
        format!("Import photos ({})", ov.rows.len())
    };
    let pending = ctx.data(|d| d.get_temp::<bool>(key()));
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let back = ui_settings_overlay::page(ctx, &title, |ui| {
        let outer = ctx.content_rect();
        let inner = v2_glass::inset(outer, true);
        let mut grid = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("import grid")
                .max_rect(inner),
        );
        grid.set_clip_rect(inner);
        if let Some(e) = &ov.error {
            grid.colored_label(
                grid.visuals().error_fg_color,
                format!("Could not scan this folder. {e}"),
            );
        } else if ov.rows.is_empty() {
            grid.centered_and_justified(|ui| {
                ui.label(if ov.scanned {
                    "No supported photos found."
                } else {
                    "Drop photos or folders here, or open Folders to choose a source."
                })
            });
        } else {
            tiles::grid(&mut grid, ov, &mut app.thumbs);
        }
        let mut lenses = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("import lenses")
                .max_rect(outer),
        );
        lenses.set_clip_rect(outer);
        v2_glass::show(
            &mut lenses,
            v2_glass::Mode::Import,
            ["Folders", "Selection", "Import options", "Confirm import"],
            false,
            false,
            [false; 4],
            |side, ui| panel(ui, side, ov, &mut a, busy),
        );
    });
    let mut leave = false;
    let mut persist = false;
    if let Some(mut skip) = pending {
        let n = ov.rows.iter().filter(|(_, b)| *b).count();
        let mut stay = false;
        let close = dialog::surface(ctx, "Leave Import?", |ui| {
            if n == 0 {
                ui.label("Discard the current import selection? Your files will stay in place.");
            } else {
                ui.label(format!(
                    "Cancel importing {n} photo{}? Your files will stay in place.",
                    if n == 1 { "" } else { "s" }
                ));
            }
            v2::toggle(ui, &mut skip, "Don’t ask again");
            ui.horizontal_wrapped(|ui| {
                stay = ui.button("Stay in Import").clicked();
                leave = ui.button(v2::destructive(ui, "Cancel import")).clicked();
            });
        });
        persist = leave && skip;
        ctx.data_mut(|d| {
            if leave || close || stay {
                d.remove::<bool>(key());
            } else {
                d.insert_temp(key(), skip);
            }
        });
    } else if back {
        if esc && tiles::clear(ctx) {
            ctx.request_repaint();
            return;
        }
        if (ov.rows.is_empty() && ov.dir.trim().is_empty())
            || app
                .settings_flow
                .settings
                .extra
                .get(SKIP)
                .and_then(|x| x.as_bool())
                == Some(true)
        {
            leave = true;
        } else {
            ctx.data_mut(|d| d.insert_temp(key(), false));
            ctx.request_repaint();
        }
    }
    if a.pick {
        if let Some(dir) = platform::pick_folder() {
            drop::reset(ctx);
            ov.dir = dir.display().to_string();
            a.scan = true;
        }
    }
    if a.scan {
        tiles::clear(ctx);
        if !drop::rescan(ctx, &app.session.catalog, ov) {
            app.import_flow.rescan(&app.session.catalog);
        }
    }
    if a.import || leave {
        v2_glass::reset_import(ctx);
        drop::reset(ctx);
        if let Some(ov) = app.import_flow.overlay.take() {
            if a.import {
                app.import_checked(ctx, &ov);
            } else {
                ctx.data_mut(|d| d.insert_temp(Id::new("return screen"), false));
            }
        }
        if persist {
            app.settings_flow
                .settings
                .extra
                .insert(SKIP.into(), true.into());
            if let Err(err) = app.persist_settings() {
                app.settings_flow.settings.extra.remove(SKIP);
                app.status = err;
            }
        }
    }
}
