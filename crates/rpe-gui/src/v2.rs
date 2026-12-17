//! Session-local gallery shell. Catalog, edits, shortcuts and dialogs have one owner.
use super::*;
use egui::{pos2, vec2, Color32, Id, Rect, Ui, UiBuilder};
use v2_glass::Side;
#[path = "v2_theme.rs"]
mod theme;

pub(crate) fn enabled(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(Id::new("gallery")).unwrap_or(false))
}

pub(crate) fn enable(ctx: &egui::Context, value: bool) {
    if value != enabled(ctx) {
        theme::switch(ctx, value);
    }
    ctx.data_mut(|d| d.insert_temp(Id::new("gallery"), value));
    v2_glass::close(ctx);
}

/// Session preference, independent of the scale supplied by each monitor.
pub(crate) fn interface_size(ui: &mut Ui) {
    ui.menu_button("Interface size", |ui| {
        let current = ui.ctx().zoom_factor();
        if let Some(scale) = ui.ctx().native_pixels_per_point() {
            ui.weak(format!("Display scale  {:.0}%", scale * 100.));
        }
        ui.separator();
        for (label, factor) in [
            ("Default", 1.),
            ("115%", 1.15),
            ("130%", 1.3),
            ("150%", 1.5),
        ] {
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
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(Color32::from_rgb(33, 33, 35)))
        .show_inside(ui, |ui| {
            let ctx = ui.ctx().clone();
            let photo = app.session.module() == Module::Develop;
            let full = photo && app.preview_state.filmstrip().fullscreen();
            let outer = ui.max_rect();
            let inner = if full {
                outer
            } else {
                v2_glass::inset(outer, photo)
            };
            let masking = photo && v2_develop::masking(app);
            if !full {
                grid(ui, photo && app.crop_edit().is_some());
            }
            let mut content =
                ui.new_child(UiBuilder::new().id_salt(("art", photo)).max_rect(inner));
            content.set_clip_rect(inner.intersect(ui.clip_rect()));
            if photo {
                v2_develop::canvas(app, &mut content);
            } else {
                v2_library::grid(app, &mut content);
            }
            if !full {
                header(app, ui, photo);
                let labels = if !photo {
                    ["Browse", "Filter", "Properties", "Review"]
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
    let left = rect.left_top() + vec2(16., 12.);
    let width = (rect.width() * 0.5 - 52.).max(58.);
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(left, vec2(width, 38.)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    if back {
        let response = row
            .add_sized([78., 40.], egui::Button::new("Back").frame(false))
            .on_hover_text("Return to the previous view");
        let c = response.rect.left_center() + vec2(7., 0.);
        row.painter().add(egui::Shape::line(
            vec![c + vec2(4., -5.), c + vec2(-1., 0.), c + vec2(4., 5.)],
            (1.5, Color32::LIGHT_GRAY),
        ));
        if response.clicked() {
            if photo {
                app.set_develop_tool_mode(DevelopToolMode::Edit);
                app.session.enter_module(Module::Library);
            } else {
                v2_library::back(app, ui.ctx());
            }
            v2_glass::close(ui.ctx());
        }
    }
    row.vertical_centered_justified(|ui| {
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            if subtitle.is_empty() {
                ui.add_space(5.);
            }
            ui.add(egui::Label::new(egui::RichText::new(&title).heading().strong()).truncate())
                .on_hover_text(&title);
            if !subtitle.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(subtitle).small().weak()).truncate());
            }
        });
    });
    let mut utility = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_size(
                rect.right_top() + vec2(-width - 16., 12.),
                vec2(width, 38.),
            ))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    utility.spacing_mut().interact_size.y = 38.;
    app.file_menu(&mut utility);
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

// A stationary measuring surface. Only short segments of the wires catch light.
fn grid(ui: &Ui, active: bool) {
    let t = ui
        .ctx()
        .animate_bool_with_time(Id::new("measuring"), active, 0.22);
    if t <= 0. {
        return;
    }
    let rect = ui.max_rect();
    let center = rect.center();
    let radius = (rect.size() * 0.5).length() * t;
    let pointer = ui.input(|i| i.pointer.hover_pos());
    for vertical in [false, true] {
        let point = |x: f32, y: f32| if vertical { pos2(x, y) } else { pos2(y, x) };
        let axis = |p: egui::Pos2| if vertical { p.x } else { p.y };
        let along = |p: egui::Pos2| if vertical { p.y } else { p.x };
        let n = (axis(rect.max) - axis(center)) / 24.;
        for i in -(n as i32)..=n as i32 {
            let d = i as f32 * 24.;
            if d.abs() > radius {
                continue;
            }
            let x = axis(center) + d;
            let half = (radius * radius - d * d).sqrt();
            let lo = along(center) - half;
            let hi = along(center) + half;
            let line = |a, b, alpha: f32| {
                ui.painter().line_segment(
                    [point(x, a), point(x, b)],
                    (1., Color32::from_white_alpha((alpha * t) as u8)),
                )
            };
            line(lo, hi, if i % 5 == 0 { 19. } else { 9. });
            if let Some(p) = pointer.filter(|p| (axis(*p) - x).abs() < 112.) {
                for j in -7..7 {
                    let a = along(p) + 16. * j as f32;
                    let light = (1. - point(x, a + 8.).distance(p) / 112.).max(0.);
                    if a < hi && a + 16. > lo && light > 0. {
                        line(a.max(lo), (a + 16.).min(hi), light * light * 38.);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "v2_tests.rs"]
mod tests;
