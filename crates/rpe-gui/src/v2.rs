//! Session-local gallery shell. Catalog, edits, shortcuts and dialogs have one owner.
use super::*;
use egui::pos2;
use egui::{vec2, Color32, Id, Rect, Ui, UiBuilder};
use v2_glass::Side;
#[path = "v2_controls.rs"]
mod controls;
#[path = "v2_material.rs"]
mod material;
pub(crate) use material::{appearance, glass_color, instant, light, motion};
#[path = "v2_navigation.rs"]
mod navigation;
#[path = "v2_theme.rs"]
mod theme;
pub(crate) use controls::{icon, menu, segment};
pub(crate) fn field<'a>(text: &'a mut dyn egui::TextBuffer) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(text).margin(egui::Margin::symmetric(11, 7))
}
pub(crate) fn destructive(ui: &Ui, label: &str) -> egui::RichText {
    let text = egui::RichText::new(label);
    if enabled(ui.ctx()) {
        text.color(Color32::from_rgb(255, 132, 129))
    } else {
        text
    }
}
const SIZES: [f32; 9] = [0.75, 0.85, 0.95, 1., 1.15, 1.3, 1.5, 1.75, 2.];
pub(crate) fn step_size(ctx: &egui::Context, larger: bool) {
    let now = ctx.zoom_factor();
    let next = if larger {
        SIZES.into_iter().find(|s| *s > now + 0.001)
    } else {
        SIZES.into_iter().rev().find(|s| *s < now - 0.001)
    };
    if let Some(size) = next {
        ctx.set_zoom_factor(size);
    }
}

pub(crate) fn enabled(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(Id::new("gallery")).unwrap_or(false))
}

pub(crate) fn enable(ctx: &egui::Context, value: bool) {
    if value != enabled(ctx) {
        navigation::reset(ctx);
        theme::switch(ctx, value);
        if value {
            material::install(ctx);
        } else {
            material::restore(ctx);
        }
    }
    ctx.data_mut(|d| d.insert_temp(Id::new("gallery"), value));
    v2_glass::close(ctx);
}

/// Session preference, independent of the scale supplied by each monitor.
pub(crate) fn interface_size(ui: &mut Ui) {
    ui.menu_button("Interface size", |ui| {
        menu(ui);
        let current = ui.ctx().zoom_factor();
        if let Some(scale) = ui.ctx().native_pixels_per_point() {
            ui.weak(format!("Display scale  {:.0}%", scale * 100.));
        }
        ui.separator();
        ui.small(if cfg!(target_os = "macos") {
            "⌘ Shift + / −"
        } else {
            "Ctrl Shift + / −"
        });
        for factor in SIZES {
            let label = if factor == 1. {
                "Default".to_string()
            } else {
                format!("{:.0}%", factor * 100.)
            };
            if ui
                .selectable_label((current - factor).abs() < 0.001, label)
                .clicked()
            {
                ui.ctx().set_zoom_factor(factor);
                ui.close();
            }
        }
    });
}

pub(crate) fn workspace(app: &mut RpeApp, ui: &mut Ui) {
    navigation::begin(app, ui.ctx());
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(if light(ui.ctx()) {
            Color32::from_gray(225)
        } else {
            Color32::from_rgb(33, 33, 35)
        }))
        .show_inside(ui, |ui| {
            let ctx = ui.ctx().clone();
            let photo = app.session.module() == Module::Develop;
            let full = photo && app.preview_state.filmstrip().fullscreen();
            let outer = ui.max_rect();
            let inner = if full {
                outer
            } else {
                v2_glass::canvas_inset(&ctx, outer, photo)
            };
            let masking = photo && v2_develop::masking(app);
            if !full {
                grid(ui, photo && app.crop_edit().is_some());
            }
            let mut content =
                ui.new_child(UiBuilder::new().id_salt(("art", photo)).max_rect(inner));
            content.set_clip_rect(outer.intersect(ui.clip_rect()));
            let first = ctx.graphics_mut(|g| g.entry(ui.layer_id()).next_idx());
            if photo {
                v2_develop::canvas(app, &mut content);
            } else {
                v2_library::grid(app, &mut content);
            }
            if !full {
                navigation::animate(app, ui, first, inner);
                v2_glass::prepare(app, &ctx, photo);
                header(app, ui, photo);
                let labels = if !photo {
                    ["Browse", "Filter", "Properties", "Actions"]
                } else if masking {
                    ["Masks", "Scopes", "Adjust", "Rate"]
                } else {
                    ["Filmstrip", "Scopes", "Edit", "Rate"]
                };
                v2_glass::show(ui, photo, labels, |side, ui| {
                    if app.session.module()
                        != if photo {
                            Module::Develop
                        } else {
                            Module::Library
                        }
                    {
                        return;
                    }
                    match side {
                        Side::Left if masking => v2_develop::masks(app, ui),
                        Side::Top | Side::Right if photo => v2_develop::panel(app, side, ui),
                        _ => v2_library::panel(app, side, ui),
                    }
                });
            }
            if photo {
                v2_develop::finish(app, &ctx);
            }
            if photo != (app.session.module() == Module::Develop) {
                v2_glass::close(&ctx);
            }
        });
}

fn header(app: &mut RpeApp, ui: &mut Ui, photo: bool) {
    let rect = ui.max_rect();
    let (title, subtitle, back) = if photo {
        (
            app.session
                .active_id()
                .and_then(|id| app.asset(id))
                .map(|a| a.display_name())
                .unwrap_or_else(|| "Photo".into()),
            String::new(),
            true,
        )
    } else {
        v2_library::title(app, ui.ctx())
    };
    let left = rect.left_top() + vec2(24., 21.);
    let width = (rect.width() * 0.5 - 52.).max(58.);
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(left, vec2(width, 38.)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    if back && icon(&mut row, "Back", "prev").clicked() {
        navigation::back(app, ui.ctx());
    }
    if navigation::can_forward(app, ui.ctx()) && icon(&mut row, "Forward", "next").clicked() {
        navigation::forward(app, ui.ctx());
    }
    if subtitle.is_empty() {
        row.add(egui::Label::new(egui::RichText::new(&title).heading().strong()).truncate())
            .on_hover_text(&title);
    } else {
        row.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.add(egui::Label::new(egui::RichText::new(&title).heading().strong()).truncate())
                .on_hover_text(&title);
            ui.add(egui::Label::new(egui::RichText::new(subtitle).small().weak()).truncate());
        });
    }
    let mut utility = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                rect.right_top() + vec2(-width - 24., 21.),
                vec2(width, 38.),
            ))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    utility.spacing_mut().interact_size.y = 38.;
    utility.spacing_mut().item_spacing.x = 5.;
    app.file_menu(&mut utility);
    let add = icon(&mut utility, "Add", "plus");
    egui::Popup::menu(&add).show(|ui| {
        menu(ui);
        if ui.button("Import photos…").clicked() {
            app.open_import_overlay();
            ui.close();
        }
        if ui.button("New catalog…").clicked() {
            app.catalog_flow.request =
                platform::pick_catalog(true).map(catalog_flow::CatalogRequest::New);
            ui.close();
        }
    });
    if photo && app.tool_mode() == DevelopToolMode::Edit {
        let compare = icon(&mut utility, "Compare edits", "compare");
        egui::Popup::menu(&compare)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                menu(ui);
                ui.set_width(265.);
                v2_develop::comparison_controls(app, ui);
            });
    }
    app.tasks_strip(&mut utility);
    let key = Id::new("gallery status");
    let now = ui.input(|i| i.time);
    let since = ui.ctx().data_mut(|d| {
        let entry = d.get_temp_mut_or_insert_with(key, || (app.status.clone(), now - 7.));
        if entry.0 != app.status {
            *entry = (app.status.clone(), now);
        }
        entry.1
    });
    if now - since < 6. && !app.status.is_empty() {
        utility
            .add(egui::Label::new(egui::RichText::new(&app.status).small()).truncate())
            .on_hover_text(&app.status);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(6. - (now - since)));
    }
}

#[path = "ui_crop_grid.rs"]
mod measuring;
use measuring::grid;

#[cfg(test)]
#[path = "v2_tests.rs"]
mod tests;
