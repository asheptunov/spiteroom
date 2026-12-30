//! Gallery editor. Keep panel state local to the egui context. The document,
//! preview, tools and edit history are shared with the classic workspace.
use super::*;
use crate::v2_glass::{self, Side};
use egui::{Color32, Context, Id, Ui};

#[path = "v2_picker.rs"]
pub(crate) mod picker;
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
    crate::ui_masking_list::prepare(app, ui.ctx());
    let area = ui.max_rect();
    app.photo_surface(ui, &ctx, id, true);
    crate::ui_process::invite::show(app, ui, area);
}

pub(crate) fn finish(app: &mut RpeApp, ctx: &Context) {
    if ctx
        .data_mut(|d| d.remove_temp::<bool>(Id::new("finish crop panel")))
        .unwrap_or(false)
    {
        app.confirm_crop();
    }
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

pub(crate) fn leave_comparison(app: &mut RpeApp) -> bool {
    if crate::version_compare::close(app) {
        return true;
    }
    if app.session.module() != Module::Develop
        || (app.comparison().shell == ComparisonShell::Single && !app.comparison().toggled_before)
    {
        return false;
    }
    app.set_comparison_shell(ComparisonShell::Single);
    app.preview_state.before_after_mut().toggled_before = false;
    true
}

pub(crate) fn comparison_controls(app: &mut RpeApp, ui: &mut Ui) {
    if let Some(shell) = v2::segment_icons(
        ui,
        ui.id().with("compare"),
        app.comparison().shell,
        &[
            (
                ComparisonShell::Single,
                if app.comparison().toggled_before {
                    "After"
                } else {
                    "Before"
                },
            ),
            (ComparisonShell::Wipe, "Wipe"),
            (ComparisonShell::Split, "Split"),
        ],
        Some(|ui, c, shell| {
            let p = ui.painter();
            let stroke = egui::Stroke::new(1.2, ui.visuals().text_color());
            let frame = |x, w| {
                p.rect_stroke(
                    egui::Rect::from_center_size(c + egui::vec2(x, 0.), egui::vec2(w, 12.)),
                    2,
                    stroke,
                    egui::StrokeKind::Inside,
                )
            };
            if shell == ComparisonShell::Split {
                frame(-5.5, 7.);
                frame(5.5, 7.);
            } else {
                frame(0., 18.);
            }
            if shell != ComparisonShell::Single {
                for y in [-6., -2., 2.] {
                    p.line_segment([c + egui::vec2(0., y), c + egui::vec2(0., y + 2.)], stroke);
                }
            }
        }),
    ) {
        app.set_comparison_shell(shell);
        if shell == ComparisonShell::Single {
            app.toggle_before();
        }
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
        crate::v2_library::finish_tool(app, side, ui, "Finish cropping");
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
    for title in ["Light", "Color adjustments", "Color grading"] {
        v2::section(ui, title, title == "Light", |ui| {
            if let Some(idx) = local {
                if app.masking_local_adjustments(ui, idx, fine, title) {
                    app.stage_working(DevelopAction::Mask);
                }
                return;
            }
            let edited = if title == "Light" {
                app.light_controls(ui, fine)
            } else if title == "Color grading" {
                app.grade_controls(ui, fine)
            } else {
                app.develop_profile_controls(ui);
                app.develop_wb_controls(ui, id, fine);
                app.color_controls(ui, fine)
            };
            if edited {
                app.stage_working(DevelopAction::Auto);
            }
        });
    }
    if local.is_none() {
        crate::ui_screen::controls(
            &mut app.preview_state,
            ui,
            crate::platform::pick_rgb_profile,
        );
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
        let colors = match label {
            "Temp (K)" | "Temp" => Some([
                Color32::from_rgb(91, 157, 255),
                Color32::from_rgb(255, 171, 65),
            ]),
            "Tint" => Some([
                Color32::from_rgb(90, 198, 110),
                Color32::from_rgb(222, 105, 210),
            ]),
            _ => None,
        };
        if let Some(colors) = colors {
            widgets.inactive.bg_fill = Color32::TRANSPARENT;
            let rail = ui.painter().add(egui::Shape::Noop);
            let response = ui.add(slider.trailing_fill(false)).labelled_by(caption.id);
            let start = response.rect.left_center();
            let width = ui.spacing().slider_width;
            let mut mesh = egui::Mesh::default();
            for (i, color) in [colors[0], Color32::from_gray(165), colors[1]]
                .into_iter()
                .enumerate()
            {
                let x = width * 0.5 * i as f32;
                for y in [-2., 2.] {
                    mesh.colored_vertex(start + egui::vec2(x, y), color);
                }
            }
            mesh.indices.extend([0, 1, 2, 1, 2, 3, 2, 3, 4, 3, 4, 5]);
            ui.painter().set(rail, egui::Shape::mesh(mesh));
            response
        } else {
            ui.add(slider).labelled_by(caption.id)
        }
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
