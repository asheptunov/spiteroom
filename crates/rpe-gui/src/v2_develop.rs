//! Gallery editor. Keep panel state local to the egui context. The document,
//! preview, tools and edit history are shared with the classic workspace.
use super::*;
use crate::v2_glass::{self, Side};
use egui::{Color32, Context, Id, Ui};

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
    app.photo_surface(ui, &ctx, id, true);
    app.cull_toast_ui(&ctx, area);
}

pub(crate) fn finish(app: &mut RpeApp, ctx: &Context) {
    app.write_through_crop();
    app.record_history(ctx);
}

pub(crate) fn masking(app: &RpeApp) -> bool {
    app.mask_edit().is_some()
}

pub(crate) fn masks(app: &mut RpeApp, ui: &mut Ui) {
    if masking(app) {
        app.mask_sections(ui, true, false);
    }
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
        Side::Top => {
            app.develop_histogram(ui, id);
            ui.horizontal_wrapped(|ui| {
                if app.tool_mode() == DevelopToolMode::Edit {
                    for (shell, label) in [
                        (ComparisonShell::Single, "Single"),
                        (ComparisonShell::Wipe, "Wipe"),
                        (ComparisonShell::Split, "Split"),
                    ] {
                        if ui
                            .selectable_label(app.comparison().shell == shell, label)
                            .clicked()
                        {
                            app.set_comparison_shell(shell);
                        }
                    }
                    if app.comparison().shell == ComparisonShell::Single {
                        let label = if app.comparison().toggled_before {
                            "Show after"
                        } else {
                            "Show before"
                        };
                        if ui.button(label).clicked() {
                            app.toggle_before();
                        }
                    } else {
                        app.preview_state.before_after_mut().toggled_before = false;
                    }
                }
                let zoom = app.preview_state.zoom();
                if let Some(p) = zoom.percent() {
                    ui.label(format!("{p:.0}%"))
                        .on_hover_text(if zoom.is_fit() {
                            "Fit to window"
                        } else {
                            "Zoom level"
                        });
                }
            });
            if app.comparison().shell == ComparisonShell::Wipe {
                ui.spacing_mut().slider_width = ui.available_width();
                ui.add(
                    egui::Slider::new(&mut app.preview_state.before_after_mut().wipe, 0.0..=1.0)
                        .show_value(false),
                )
                .on_hover_text("Move comparison divider");
            }
        }
        Side::Right => {
            let ctx = ui.ctx().clone();
            let key = drag_key();
            if !ctx.input(|i| i.pointer.primary_down()) {
                end_drag(&ctx);
            }
            let floating = ctx.data_mut(|d| d.get_temp::<Id>(key).is_some());
            v2_glass::float(&ctx, floating);
            ctx.data_mut(|d| d.insert_temp(key.with("editor"), true));
            ui.push_id((id, app.develop.working_version), |ui| {
                if floating {
                    ui.set_opacity(0.);
                }
                editor(app, id, ui);
            });
            ctx.data_mut(|d| d.remove::<bool>(key.with("editor")));
        }
        _ => {}
    }
}

fn editor(app: &mut RpeApp, id: AssetId, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        for (mode, label) in [
            (DevelopToolMode::Edit, "Adjust"),
            (DevelopToolMode::Crop, "Crop"),
            (DevelopToolMode::Mask, "Mask"),
            (DevelopToolMode::Versions, "Versions"),
        ] {
            if ui
                .selectable_label(app.tool_mode() == mode, label)
                .clicked()
                && app.tool_mode() != mode
            {
                app.set_develop_tool_mode(mode);
            }
        }
    });
    ui.separator();
    match app.tool_mode() {
        DevelopToolMode::Crop => app.develop_crop_controls(ui),
        DevelopToolMode::Mask => {
            if let Some(i) = app
                .mask_edit()
                .and_then(|e| e.active)
                .filter(|i| *i < app.develop.working().masks.len())
            {
                ui.strong(format!(
                    "Mask {} · {}",
                    i + 1,
                    mask_kind_label(&app.develop.working().masks[i])
                ));
                let label = if app.mask_before_preview_active() {
                    "Show mask after"
                } else {
                    "Show mask before"
                };
                if ui.button(label).clicked() {
                    app.toggle_mask_before_preview();
                }
            }
            app.mask_sections(ui, false, true);
        }
        DevelopToolMode::Versions => app.versions_controls(ui),
        DevelopToolMode::Edit => adjustments(app, id, ui),
    }
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                !app.develop.history.undo.is_empty(),
                egui::Button::new("Undo"),
            )
            .clicked()
        {
            app.undo();
        }
        if ui
            .add_enabled(
                !app.develop.history.redo.is_empty(),
                egui::Button::new("Redo"),
            )
            .clicked()
        {
            app.redo();
        }
        if app.tool_mode() == DevelopToolMode::Edit && ui.button("Reset adjustments").clicked() {
            app.develop
                .replace_working(DevelopSettings::default(), &mut app.canvas);
            app.stage_working(DevelopAction::Reset);
            app.commit_edit();
        }
    });
}

fn adjustments(app: &mut RpeApp, id: AssetId, ui: &mut Ui) {
    let fine = ui.input(|i| {
        app.settings_flow
            .keymap
            .gesture_active(MouseGesture::FineAdjust, i.modifiers)
    });
    ui.spacing_mut().slider_width = (ui.available_width() - SLIDER_LABEL_RESERVE - 24.).max(80.);
    for title in ["Light", "Color", "Detail"] {
        egui::CollapsingHeader::new(
            egui::RichText::new(title)
                .text_style(egui::TextStyle::Button)
                .strong()
                .size(18.),
        )
        .id_salt(("adjustments", title))
        .default_open(title == "Light")
        .show_unindented(ui, |ui| {
            let edited = match title {
                "Light" => app.light_controls(ui, fine),
                "Color" => {
                    app.develop_profile_controls(ui);
                    app.develop_wb_controls(ui, id, fine);
                    app.color_controls(ui, fine)
                }
                _ => app.develop_detail_controls(ui, fine),
            };
            if edited {
                app.stage_working(DevelopAction::Auto);
            }
        });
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
        .expand2(egui::vec2(4., 3.));
        ui.painter()
            .rect_filled(row, 12, Color32::from_rgba_unmultiplied(32, 32, 36, 243));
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
        let caption = ui.label(label);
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

// The idle preview changes paint only. Keeping the mask interaction live lets
// the next stroke start immediately without a separate reveal click.
pub(crate) fn guide_opacity(app: &RpeApp, ui: &Ui, image: egui::Rect) -> f32 {
    let ctx = ui.ctx();
    let key = ui.id().with((
        "guides",
        app.develop.working_id,
        app.develop.working_version,
        app.active_mask_component(),
    ));
    let engaged = ui.rect_contains_pointer(image.expand(8.))
        || ctx.input(|i| i.pointer.primary_down())
        || ctx.memory(|m| m.focused().is_some());
    let now = ctx.input(|i| i.time);
    let remaining = ctx.data_mut(|d| {
        if engaged {
            d.remove::<f64>(key);
            0.5
        } else {
            *d.get_temp_mut_or_insert_with(key, || now + 0.5) - now
        }
    });
    if !engaged && remaining > 0. {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
    }
    ctx.animate_bool_with_time(key.with("fade"), remaining > 0., 0.16)
}

/// The bright end ticks stay on the primary surface. Thin guide lines
/// continue across the neutral matte, below all lens layers.
pub(crate) fn extend_guides(app: &RpeApp, ui: &Ui, image: egui::Rect, area: egui::Rect) {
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
