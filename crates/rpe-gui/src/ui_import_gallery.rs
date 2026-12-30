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
                if ov.organization.managed && extract {
                    continue;
                }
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
#[path = "ui_import_folders.rs"]
mod tree;

fn folders(ui: &mut Ui, ov: &mut ImportOverlay, a: &mut Actions, catalog: &Catalog) {
    v2::section(ui, "Source", true, |ui| {
        let (browse, response) = tree::path_row(ui, &mut ov.dir, "Source folder");
        a.pick = browse;
        if response.changed() {
            drop::reset(ui.ctx());
            ov.scanned = false;
            ov.rows.clear();
            ov.gallery.reset_source();
            ov.error = None;
        }
        a.scan |= response.lost_focus() && !ov.scanned && !ov.dir.trim().is_empty();
        a.scan |= v2::toggle(ui, &mut ov.recursive, "Include subfolders").changed()
            && (ov.scanned || !ov.dir.is_empty());
        tree::source(ui, ov, false);
    });
    let mut save = false;
    let enabled = organization::can_save(ov);
    v2::section_action(
        ui,
        "Destination",
        true,
        |ui| {
            save = organization::save_button(ui, enabled);
        },
        |ui| {
            if organization::show(ui, ov, catalog) {
                return;
            }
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

            if !ov.copy {
                tree::source(ui, ov, true);
                return;
            }
            if tree::path_row(ui, &mut ov.copy_dest, "Destination folder").0 {
                if let Some(dir) = platform::pick_folder() {
                    ov.copy_dest = dir.display().to_string();
                }
            }
            v2::toggle(ui, &mut ov.dated, "Dated subfolders");
            tree::destination(ui, ov);
        },
    );
    if save {
        organization::save(ov, catalog);
    }
}
#[path = "ui_import_plan.rs"]
pub(crate) mod plan;
fn options(ui: &mut Ui, ov: &mut ImportOverlay) {
    v2::section(ui, "Frames", true, |ui| {
        ui.horizontal(|ui| {
            ui.label("RAW bursts");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| burst(ui, ov));
        });
        plan::warning(ui, ov);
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
        crate::v2::note(ui, format!("{dups} already in catalog"));
    }
    selected
}

fn panel(
    ui: &mut Ui,
    side: Side,
    ov: &mut ImportOverlay,
    a: &mut Actions,
    wait: Option<&str>,
    catalog: &Catalog,
) {
    match side {
        Side::Left => folders(ui, ov, a, catalog),
        Side::Right => options(ui, ov),
        Side::Top => {
            groups::controls(ui, ov);
            crate::v2_library::grid_keys::slider(ui, true);
            ui.horizontal_wrapped(|ui| {
                for (label, value) in [("Check all", true), ("Uncheck all", false)] {
                    if ui.button(label).clicked() {
                        for (c, checked) in &mut ov.rows {
                            *checked = value && !c.already_imported;
                        }
                    }
                }
            });
        }
        Side::Bottom => {
            let count = summary(ui, ov);
            if ov.organization.managed {
                if ov.needs_destination() {
                    ui.label("Choose a library folder in Folders.");
                } else {
                    ui.label(format!(
                        "{} to {}",
                        if ov.move_files {
                            "Move originals and XMP files on this drive"
                        } else {
                            "Copy"
                        },
                        ov.organization.destination().display()
                    ));
                }
            } else if ov.copy {
                if ov.copy_dest.trim().is_empty() {
                    ui.label("Choose a destination in Folders first.");
                } else {
                    ui.label(format!("Copy to {}", ov.copy_dest));
                }
            } else {
                ui.label("Add in place");
            }
            let checked = plan::warning(ui, ov);
            let ready = !ov.gallery.editing()
                && (!ov.organization.group || ov.gallery.prefs.valid())
                && checked
                && count > 0
                && wait.is_none()
                && !ov.needs_destination();
            a.import = ui
                .add_enabled(
                    ready,
                    if ov.move_files {
                        v2::destructive_button(ui, "Import and move originals")
                    } else {
                        egui::Button::new("Import checked photos")
                    },
                )
                .clicked();
            if let Some(reason) = wait {
                crate::v2::note(ui, reason);
            }
        }
        _ => {}
    }
}

fn key() -> Id {
    Id::new("pending import exit")
}
pub(super) fn show(app: &mut RpeApp, ctx: &Context) {
    let wait = if app.import_flow.importer.is_busy() {
        Some("An import is already running.")
    } else {
        app.overlays.rename.is_busy().then_some(rename_flow::BUSY)
    };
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
        let inner = v2_glass::canvas_inset(ctx, outer, v2_glass::Mode::Import);
        let mut viewport = inner;
        let mut pad = 0.;
        if !ov.rows.is_empty() && ov.error.is_none() {
            viewport.min.y = ui.max_rect().top();
            viewport.max.y = ui.max_rect().bottom();
            pad = (inner.top() - viewport.top()).clamp(0., viewport.height().max(0.) * 0.3);
        }
        let mut grid = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("import grid")
                .max_rect(viewport),
        );
        grid.set_clip_rect(viewport);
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
            if let Some(message) = ov.gallery.instruction() {
                grid.label(message);
            }
            let cmd = if pending.is_none() && !ov.gallery.editing() && tiles::owns_keys(ctx) {
                crate::keymap::grid::read(ctx, &app.settings_flow.keymap)
            } else {
                None
            };
            tiles::grid(&mut grid, ov, &mut app.thumbs, pad, cmd);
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
            |side, ui| panel(ui, side, ov, &mut a, wait, &app.session.catalog),
        );
    });
    let mut leave = false;
    let mut persist = false;
    if groups::confirm(ctx, &mut ov.gallery) {
        return;
    }
    if let Some(mut skip) = pending {
        let n = ov.rows.iter().filter(|(_, b)| *b).count();
        let mut stay = false;
        let close = dialog::surface(ctx, "Leave Import?", |ui| {
            if n == 0 {
                ui.label("Discard the current import selection?");
            } else {
                ui.label(format!(
                    "Cancel importing {n} photo{}?",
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
        if esc && (ov.gallery.cancel_edit() || tiles::release(ctx)) {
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
        plan::clear(ctx);
        tiles::clear(ctx);
        if !drop::rescan(ctx, &app.session.catalog, ov) {
            app.import_flow.rescan(&app.session.catalog);
        }
    }
    if a.import || leave {
        plan::clear(ctx);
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
