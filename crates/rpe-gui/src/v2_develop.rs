//! Gallery editor. Keep panel state local to the egui context. The document,
//! preview, tools and edit history are shared with the classic workspace.
use super::*;
use crate::v2_glass::{self, Side};
use egui::{Color32, Context, Id, Ui};

#[path = "v2_resets.rs"]
pub(crate) mod resets;

pub(crate) fn canvas(app: &mut RpeApp, ui: &mut Ui) {
    let Some(id) = app.session.active_id() else {
        app.session.enter_module(Module::Library);
        return;
    };
    let ctx = ui.ctx().clone();
    let held = ctx.input(|i| {
        app.settings_flow
            .keymap
            .action_active(InputContext::Develop, i, Action::ClipHold)
    });
    if !ctx.input(|i| i.pointer.primary_down()) {
        app.preview_state.clip_mut().clear_alt();
        app.preview_state.set_sharpen_mask_view(false);
        end_drag(&ctx);
    }
    app.preview_state.clip_mut().resolve(held);
    let area = ui.max_rect();
    crate::ui_masking_list::prepare(app, ui.ctx());
    app.photo_surface(ui, &ctx, id, true);
    app.cull_toast_ui(&ctx, area);
}

pub(crate) fn finish(app: &mut RpeApp, ctx: &Context) {
    resets::confirm(app, ctx);
    app.write_through_crop();
    app.record_history(ctx);
}

pub(crate) fn masking(app: &RpeApp) -> bool {
    app.mask_edit().is_some()
}

pub(crate) fn panel(app: &mut RpeApp, side: Side, ui: &mut Ui) {
    let Some(id) = app.session.active_id() else {
        return;
    };
    if app.develop.working_id != Some(id) {
        ui.ctx().request_repaint();
        return;
    }
    match side {
        Side::Top => crate::v2_scopes::show(ui, app),
        Side::Right | Side::Detail | Side::Crop => {
            let ctx = ui.ctx().clone();
            let key = drag_key();
            if !ctx.input(|i| i.pointer.primary_down()) {
                end_drag(&ctx);
            }
            let floating = ctx.data_mut(|d| d.get_temp::<Id>(key).is_some());
            v2_glass::float(&ctx, floating);
            ctx.data_mut(|d| d.insert_temp(key.with("editor"), true));
            ui.push_id((id, app.develop.working_version, side), |ui| {
                if floating {
                    ui.set_opacity(0.);
                }
                editor(app, id, side, ui);
            });
            ctx.data_mut(|d| d.remove::<bool>(key.with("editor")));
        }
        _ => {}
    }
}

pub(crate) fn comparison_controls(app: &mut RpeApp, ui: &mut Ui) {
    if let Some(shell) = v2::segment(
        ui,
        ui.id().with("compare"),
        app.comparison().shell,
        &[
            (ComparisonShell::Single, "Single"),
            (ComparisonShell::Wipe, "Wipe"),
            (ComparisonShell::Split, "Split"),
        ],
    ) {
        app.set_comparison_shell(shell);
        app.preview_state.before_after_mut().toggled_before = false;
    }
    if app.comparison().shell == ComparisonShell::Single {
        if ui
            .button(if app.comparison().toggled_before {
                "Show after"
            } else {
                "Show before"
            })
            .clicked()
        {
            app.toggle_before();
        }
    } else if app.comparison().shell == ComparisonShell::Wipe {
        ui.spacing_mut().slider_width = ui.available_width();
        ui.add(
            egui::Slider::new(&mut app.preview_state.before_after_mut().wipe, 0.0..=1.)
                .show_value(false),
        )
        .on_hover_text("Move comparison divider");
    }
}

fn editor(app: &mut RpeApp, id: AssetId, side: Side, ui: &mut Ui) {
    if side == Side::Crop {
        if v2_glass::activated(ui.ctx(), side) {
            app.set_develop_tool_mode(DevelopToolMode::Crop);
        }
        if app.crop_edit().is_some() {
            app.develop_crop_controls(ui);
            if app.crop_edit().is_none() {
                v2_glass::dismiss(ui.ctx(), Side::Crop);
            }
        }
        return;
    }
    if app.crop_edit().is_some() {
        crop_choices(app, ui);
        return;
    }
    let local = if masking(app) {
        let Some(idx) = app
            .mask_edit()
            .and_then(|e| e.active)
            .filter(|i| *i < app.develop.working().masks.len())
        else {
            ui.label("Select or add a mask on the left.");
            return;
        };
        ui.strong(format!(
            "Mask {} · {}",
            idx + 1,
            mask_kind_label(&app.develop.working().masks[idx])
        ));
        Some(idx)
    } else {
        None
    };
    adjustments(app, id, ui, side, local);
}

pub(crate) fn crop_choices(app: &mut RpeApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if ui
            .button("Apply")
            .on_hover_text("Apply crop and rotation")
            .clicked()
        {
            app.set_develop_tool_mode(DevelopToolMode::Edit);
            v2_glass::dismiss(ui.ctx(), Side::Crop);
        }
        if crate::ui_import_overlay::dialog::cancel(ui) {
            app.cancel_crop();
            v2_glass::dismiss(ui.ctx(), Side::Crop);
        }
    });
}

fn adjustments(app: &mut RpeApp, id: AssetId, ui: &mut Ui, side: Side, local: Option<usize>) {
    let fine = ui.input(|i| {
        app.settings_flow
            .keymap
            .gesture_active(MouseGesture::FineAdjust, i.modifiers)
    });
    ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_LABEL_RESERVE - 24.).max(80.);
    if side == Side::Detail {
        if let Some(idx) = local {
            if app.masking_local_adjustments(ui, idx, fine, "Detail") {
                app.stage_working(DevelopAction::Mask);
            }
        } else if app.develop_detail_controls(ui, fine) {
            app.stage_working(DevelopAction::Auto);
        }
        return;
    }
    for title in ["Light", "Color"] {
        let section = egui::CollapsingHeader::new(
            egui::RichText::new(title)
                .text_style(egui::TextStyle::Button)
                .strong()
                .size(18.),
        )
        .id_salt(("adjustments", title))
        .default_open(title != "Color")
        .show_unindented(ui, |ui| {
            if let Some(idx) = local {
                if app.masking_local_adjustments(ui, idx, fine, title) {
                    app.stage_working(DevelopAction::Mask);
                }
                return;
            }
            let edited = if title == "Light" {
                app.light_controls(ui, fine)
            } else {
                app.develop_profile_controls(ui);
                app.develop_wb_controls(ui, id, fine);
                app.color_controls(ui, fine)
            };
            if edited {
                app.stage_working(DevelopAction::Auto);
            }
        });
        if let Some(body) = section.body_response {
            let header = section.header_response.rect;
            let top = ui.clip_rect().top();
            if header.top() < top && body.rect.bottom() > top {
                let sticky = header.translate(egui::vec2(
                    0.,
                    (top.min(body.rect.bottom() - header.height())) - header.top(),
                ));
                let rect = egui::Rect::from_min_size(
                    sticky.min,
                    egui::vec2(ui.available_width(), sticky.height()),
                );
                let rect = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), rect.y_range());
                ui.painter()
                    .rect_filled(rect, 0, v2::glass_color(ui.ctx(), 234));
                v2::header_edge(ui, rect);
                let mut sticky_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(egui::Rect::from_min_max(
                            egui::pos2(header.left(), rect.top()),
                            rect.max,
                        ))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                sticky_ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
                sticky_ui.label(
                    egui::RichText::new(title)
                        .text_style(egui::TextStyle::Button)
                        .strong()
                        .size(18.),
                );
                let r = ui.interact(
                    rect,
                    section.header_response.id.with("sticky"),
                    egui::Sense::click(),
                );
                if r.clicked() {
                    if let Some(mut state) = egui::collapsing_header::CollapsingState::load(
                        ui.ctx(),
                        section.header_response.id,
                    ) {
                        state.toggle(ui);
                        state.store(ui.ctx());
                    }
                }
            }
        }
    }
}

fn drag_key() -> Id {
    Id::new("gallery slider")
}
fn end_drag(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Id>(drag_key()));
    v2_glass::float(ctx, false);
}

/// Keep the real slider (including its value field) and the same layout
/// throughout capture. Only the paint around it changes.
pub(crate) fn slider_start(ui: &mut Ui) -> Option<(Id, f32)> {
    let key = drag_key();
    let id = ui.next_auto_id();
    let active = ui.ctx().data_mut(|d| {
        if !d.get_temp::<bool>(key.with("editor"))? {
            return None;
        }
        Some(d.get_temp::<Id>(key) == Some(id))
    })?;
    let old = ui.opacity();
    if active {
        ui.set_opacity(1.);
        let row = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(
                ui.available_width(),
                ui.text_style_height(&egui::TextStyle::Body) + 26.,
            ),
        )
        .expand2(egui::vec2(10., 9.));
        ui.painter()
            .rect_filled(row, 12, v2::glass_color(ui.ctx(), 243));
        ui.painter().rect_stroke(
            row,
            12,
            egui::Stroke::new(1., Color32::from_white_alpha(62)),
            egui::StrokeKind::Inside,
        );
    }
    Some((id, old))
}

// Keep the numeric field on the rail and give long names their own line.
pub(crate) fn adjustment_row(ui: &mut Ui, label: &str, slider: egui::Slider<'_>) -> egui::Response {
    ui.scope(|ui| {
        let spacing = ui.spacing_mut();
        spacing.interact_size = egui::vec2(78., 26.);
        spacing.item_spacing.y = 0.;
        spacing.button_padding = egui::vec2(6., 1.);
        ui.spacing_mut().slider_width = (ui.available_width() - 90.).max(48.);
        let mut caption = ui.label(label);
        if let Some(desc) = crate::slider_description(label) {
            caption = caption.on_hover_text(crate::help_text(desc));
        }
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.inactive.bg_fill = Color32::from_gray(112);
        widgets.hovered.bg_fill = Color32::from_gray(208);
        widgets.active.bg_fill = Color32::WHITE;
        ui.add(slider).labelled_by(caption.id)
    })
    .inner
}

pub(crate) fn slider_end(ui: &mut Ui, state: Option<(Id, f32)>, resp: &egui::Response) {
    if let Some((id, opacity)) = state {
        ui.set_opacity(opacity);
        if resp.drag_started() || resp.dragged() {
            let changed = ui.ctx().data_mut(|d| {
                let changed = d.get_temp::<Id>(drag_key()) != Some(id);
                d.insert_temp(drag_key(), id);
                changed
            });
            if changed {
                ui.ctx().request_repaint();
            }
        }
    }
}

pub(crate) fn slider_active(ctx: &Context) -> bool {
    ctx.input(|i| i.pointer.primary_down()) && ctx.data(|d| d.get_temp::<Id>(drag_key()).is_some())
}
pub(crate) fn guide_opacity(_: &RpeApp, ui: &Ui, _: egui::Rect) -> f32 {
    if slider_active(ui.ctx()) {
        0.
    } else {
        1.
    }
}

/// The bright end ticks stay on the primary surface. Thin guide lines
/// continue across the neutral matte, below all lens layers.
pub(crate) fn extend_guides(app: &RpeApp, ui: &Ui, image: egui::Rect, area: egui::Rect) {
    if slider_active(ui.ctx()) {
        return;
    }
    let Some((mi, ci)) = app.active_mask_component() else {
        return;
    };
    let MaskGeometry::Linear { start, end } =
        &app.develop.working().masks[mi].components[ci].geometry
    else {
        return;
    };
    let screen = |p| {
        let [x, y] = app.to_display_uv(p, image.size());
        image.min + egui::vec2(x * image.width(), y * image.height())
    };
    let a = screen(*start);
    let b = screen(*end);
    let axis = b - a;
    if axis.length_sq() < 0.001 {
        return;
    }
    let bounds = ui.ctx().content_rect();
    let extent =
        egui::vec2(-axis.y, axis.x).normalized() * (bounds.size().length() + image.size().length());
    let mut painter = ui.painter().clone();
    painter.set_clip_rect(bounds);
    for point in [a, a.lerp(b, 0.5), b] {
        let line = [point - extent, point + extent];
        painter.line_segment(line, egui::Stroke::new(1., Color32::from_white_alpha(47)));
        painter
            .with_clip_rect(image.intersect(area))
            .line_segment(line, egui::Stroke::new(1., Color32::from_white_alpha(85)));
    }
}

#[cfg(test)]
#[path = "v2_develop_tests.rs"]
mod tests;
