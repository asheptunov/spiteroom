//! Session-local gallery shell. Catalog, edits, shortcuts and dialogs have one owner.
use super::*;
use egui::pos2;
use egui::{vec2, Color32, Id, Rect, Ui, UiBuilder};
use v2_glass::Side;
#[path = "v2_actions.rs"]
pub(crate) mod actions;
#[path = "v2_classic.rs"]
mod classic;
pub(crate) use classic::rounding;
#[path = "v2_controls.rs"]
mod controls;
#[path = "v2_preview.rs"]
pub(crate) mod preview;
#[path = "v2_section.rs"]
mod sections;
pub(crate) use sections::{
    draw_caret, help, note, section, section_action, setting_row, settle_scroll,
};
#[path = "v2_field.rs"]
mod fields;
pub(crate) use fields::{field, scrollable_text_area, text_area};
#[path = "v2_info.rs"]
mod help_marker;
#[path = "v2_lenses.rs"]
pub(crate) mod lenses;
#[path = "v2_material.rs"]
mod material;
pub(crate) use help_marker::info;
pub(crate) use lenses::{colorblind, lens_settings};
pub(crate) use material::{appearance, glass_color, instant, light, motion};
#[path = "v2_navigation.rs"]
mod navigation;
#[path = "v2_theme.rs"]
mod theme;
pub(crate) use controls::{
    dropdown, icon, import_branch, import_check, labeled_dropdown, switch, toggle,
};
#[path = "v2_segments.rs"]
mod segments;
pub(crate) use segments::{channels, explained, segment, segment_icons, segment_preview};
pub(crate) const SCROLL_INSET: f32 = 15.;

// Keep the rail outside the controls even before overflow begins.
pub(crate) fn scroll_inset(ui: &mut Ui) {
    ui.set_width((ui.available_width() - SCROLL_INSET).max(1.));
}

/// A button that deletes something, outlined in red in New UI.
pub(crate) fn destructive_button(ui: &Ui, label: &str) -> egui::Button<'static> {
    let button = egui::Button::new(destructive(ui, label));
    if enabled(ui.ctx()) {
        button.stroke((1., Color32::LIGHT_RED))
    } else {
        button
    }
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
        #[cfg(target_os = "macos")]
        crate::settings::appearance::set_theme(
            ctx,
            ctx.options(|options| options.theme_preference),
        );
    }
    ctx.data_mut(|d| d.insert_temp(Id::new("gallery"), value));
    v2_glass::close(ctx);
}

/// Independent of each monitor's display scale.
pub(crate) fn interface_size(ui: &mut Ui) {
    ui.horizontal(|ui| {
        let label = ui.label("Interface size");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let current = ui.ctx().zoom_factor();
            ui.menu_button(format!("{:.0}%", current * 100.), |ui| {
                menu(ui);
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
                    let choice = if factor == 1. {
                        "100% (default)".to_owned()
                    } else {
                        format!("{:.0}%", factor * 100.)
                    };
                    if ui
                        .selectable_label((current - factor).abs() < 0.001, choice)
                        .clicked()
                    {
                        ui.ctx().set_zoom_factor(factor);
                        ui.close();
                    }
                }
            })
            .response
            .labelled_by(label.id);
        });
    });
}

/// Give utility dialogs a single outer frame so the glass pass covers
/// the heading, scrolling body and fixed actions together.
pub(crate) fn utility_dialog(ctx: &egui::Context, id: &'static str) -> egui::Modal {
    let frame = egui::Frame::window(&ctx.global_style())
        .inner_margin(20)
        .corner_radius(rounding(ctx, 20));
    egui::Modal::new(egui::Id::new(id)).frame(frame)
}

pub(crate) fn workspace_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::NONE.fill(if light(ctx) {
        Color32::from_gray(225)
    } else {
        Color32::from_rgb(33, 33, 35)
    })
}

/// The Back and Forward shortcuts. Classic UI has one place to go back to,
/// the Library from Develop, and keeps no history to go forward through.
pub(crate) fn travel(app: &mut RpeApp, ctx: &egui::Context, forward: bool) {
    if egui::Popup::is_any_open(ctx) || ctx.any_popup_open() {
        return;
    }
    // egui gives Alt+arrows to a focused slider too.
    ctx.input_mut(|i| {
        use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
        i.events.retain(|e| {
            !matches!(e, egui::Event::Key { key, .. }
                if matches!(key, ArrowLeft | ArrowRight | ArrowUp | ArrowDown))
        })
    });
    if enabled(ctx) {
        if forward {
            navigation::forward(app, ctx);
        } else {
            navigation::back(app, ctx);
        }
    } else if !forward && app.session.module() == Module::Develop {
        app.set_develop_tool_mode(DevelopToolMode::Edit);
        app.preview_state.filmstrip_mut().set_fullscreen(false);
        app.session.enter_module(Module::Library);
    }
}

pub(crate) fn workspace(app: &mut RpeApp, ui: &mut Ui) {
    navigation::begin(app, ui.ctx());
    egui::CentralPanel::default()
        .frame(workspace_frame(ui.ctx()))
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
                v2_library::note_photo(app);
                v2_develop::canvas(app, &mut content);
                crate::v2_library::albums::dialog(app, &ctx);
            } else {
                v2_library::grid(app, &mut content);
            }
            if !full {
                navigation::animate(app, ui, first, inner);
                v2_glass::prepare(app, &ctx, photo);
                ui.scope(|ui| {
                    ui.set_opacity(v2_glass::visibility(&ctx));
                    header(app, ui, photo);
                });
                let labels = if !photo {
                    ["Browse", "Filter", "Properties", "Review & compare"]
                } else {
                    ["Info", "Scopes", "Adjust", "Photos"]
                };
                let actions = if photo {
                    v2_library::photo_actions(app)
                } else {
                    v2_library::gallery_actions(app)
                };
                crate::v2_develop::resets::availability(app, &ctx);
                if !photo {
                    v2_library::filter::prepare(app, &ctx);
                }
                let clicked = v2_glass::show(
                    ui,
                    photo,
                    labels,
                    masking,
                    app.crop_edit().is_some(),
                    actions,
                    |side, ui| {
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
                            Side::Top | Side::Right | Side::Detail | Side::Crop if photo => {
                                v2_develop::panel(app, side, ui)
                            }
                            _ => v2_library::panel(app, side, ui),
                        }
                    },
                );
                if let Some(side) = clicked {
                    if photo {
                        v2_library::photo_action(app, side);
                    } else {
                        v2_library::gallery_action(app, side);
                    }
                }
            }
            if photo {
                v2_develop::finish(app, &ctx);
            }
            if photo != (app.session.module() == Module::Develop) {
                v2_glass::close(&ctx);
            }
        });
}

#[path = "v2_rename.rs"]
pub(crate) mod rename;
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
    let band = Rect::from_min_size(left, vec2(rect.width() - 48., 38.));
    crate::v2_glass::hold_header(ui.ctx(), ui.layer_id(), band);
    let width = (rect.width() * 0.5 - 52.).max(58.);
    let mut row = ui.new_child(
        UiBuilder::new()
            .id(Id::new("workspace title"))
            .max_rect(Rect::from_min_size(left, vec2(width, 38.)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let forward = navigation::can_forward(app, ui.ctx());
    let t = if motion(ui.ctx()) {
        ui.ctx()
            .animate_bool_with_time(Id::new("forward reveal"), forward, 0.16)
    } else {
        f32::from(forward)
    };
    if back || forward || t > 0. {
        let navctx = ui.ctx().clone();
        let mut at = |offset: f32, label: &str, glyph: &str, alpha: f32| {
            let mut button = ui.new_child(
                UiBuilder::new()
                    .id(Id::new(("workspace nav", label)))
                    .max_rect(Rect::from_min_size(left + vec2(offset, 3.), vec2(32., 32.))),
            );
            // Compose the forward reveal with the header's idle fade.
            button.multiply_opacity(alpha);
            // Accept a click that wakes the header before its fade has completed.
            if alpha < 0.6 {
                button.disable();
            }
            crate::mouse_click::clicked(&icon(&mut button, label, glyph))
        };
        if back && at(10. * (1. - t), "Back", "prev", 1.) {
            navigation::back(app, &navctx);
        }
        if t > 0.12 && at(if back { 10. + 31. * t } else { 10. }, "Forward", "next", t) && forward {
            navigation::forward(app, ui.ctx());
        }
    }
    row.add_space(86.);
    if rename::editor(app, &mut row) {
    } else if subtitle.is_empty() {
        row.add(egui::Label::new(egui::RichText::new(&title).heading().strong()).truncate())
            .on_hover_text(&title);
        if photo && crate::mouse_click::clicked(&icon(&mut row, "Rename photo", "pencil")) {
            if let Some(id) = app.session.active_id() {
                rename::start(app, ui.ctx(), id);
            }
        }
    } else {
        row.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.add(egui::Label::new(egui::RichText::new(&title).heading().strong()).truncate())
                .on_hover_text(&title);
            ui.add(egui::Label::new(egui::RichText::new(subtitle).small().weak()).truncate());
        });
    }
    // A changing auto-ID at the same bounds triggers egui's red debug rectangles.
    let mut utility = ui.new_child(
        UiBuilder::new()
            .id(Id::new("workspace utilities"))
            .max_rect(Rect::from_min_size(
                rect.right_top() + vec2(-width - 24., 21.),
                vec2(width, 38.),
            ))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    utility.spacing_mut().interact_size.y = 38.;
    utility.spacing_mut().item_spacing.x = 5.;
    app.file_menu(&mut utility);
    if photo {
        crate::overlays::notices::develop_saved(&mut utility, &app.status);
    }
}

#[path = "ui_crop_grid.rs"]
mod measuring;
use measuring::grid;

#[cfg(test)]
#[path = "v2_tests.rs"]
mod tests;
pub(crate) fn depart(ctx: &egui::Context) {
    if !crate::v2::enabled(ctx) || !crate::v2::motion(ctx) {
        return;
    }
    let t = ctx.animate_bool_with_time(egui::Id::new("settings veil"), false, 0.2);
    if t > 0. && crate::v2_glass::frost::enabled(ctx) {
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            Id::new("departing settings"),
        ));
        let rect = ctx.content_rect();
        if let Some(shape) = crate::v2_glass::frost::backdrop(ctx, rect, 0, t) {
            p.add(shape);
        }
        p.rect_filled(rect, 0, crate::v2::glass_color(ctx, (220. * t) as u8));
    }
}

pub(crate) fn menu(ui: &mut Ui) {
    if !enabled(ui.ctx()) {
        return;
    }
    ui.spacing_mut().button_padding = vec2(12., 5.);
    ui.spacing_mut().item_spacing = vec2(6., 3.);
    ui.spacing_mut().interact_size.y = 33.;
}
