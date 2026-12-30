//! Secondary help. Mouse hover and keyboard focus are instant. A tap
//! pins the explanation until a second tap, outside click or Escape.
use egui::{Align2, FontId, Sense, Ui, Vec2, WidgetInfo, WidgetType};

/// Keyboard help can overlap nearby controls. Make the entire layer
/// pointer-transparent so the first mouse click always reaches the control.
pub(super) fn focus_hint(r: &egui::Response, text: &str) {
    let ctx = &r.ctx;
    let rect = ctx
        .layer_transform_to_global(r.layer_id)
        .unwrap_or_default()
        * r.rect;
    // Even hover-only Areas register widgets in egui's hit test. Paint
    // this transient hint without widgets, and expose it to assistive tech.
    let id = r.id.with("focus hint");
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, id));
    let view = ctx.content_rect().shrink(6.);
    let style = ctx.global_style();
    let ink = style.visuals.text_color();
    let galley = p.layout(
        text.to_owned(),
        egui::TextStyle::Body.resolve(&style),
        ink,
        (view.width() - 24.).clamp(48., 300.),
    );
    let size = galley.size() + egui::vec2(24., 16.);
    let top = rect.top() - size.y - 6.;
    let next = if top >= view.top() {
        top
    } else {
        rect.bottom() + 6.
    };
    let bounds = egui::Rect::from_min_size(egui::pos2(rect.left(), next), size);
    let bounds = bounds.translate((view.max - bounds.max).min(Vec2::ZERO));
    let bounds = bounds.translate((view.min - bounds.min).max(Vec2::ZERO));
    let blurred = crate::v2_glass::frost::backdrop(ctx, bounds, 12, 1.);
    let opacity = if blurred.is_some() { 215 } else { 244 };
    p.extend(blurred);
    p.rect(
        bounds,
        super::rounding(ctx, 12),
        super::glass_color(ctx, opacity),
        style.visuals.window_stroke,
        egui::StrokeKind::Inside,
    );
    p.galley(bounds.min + egui::vec2(12., 8.), galley, ink);
    ctx.accesskit_node_builder(id, |node| {
        node.set_role(egui::accesskit::Role::Tooltip);
        node.set_label(text);
    });
}

pub(crate) fn info(ui: &mut Ui, text: &str) {
    let (slot, r) = ui.allocate_exact_size(Vec2::splat(24.), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text));
    let id = r.id.with("info");
    let mut open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    if r.clicked() {
        open = !open;
    }
    let ink = if open || r.has_focus() || r.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let center = slot.center();
    ui.painter().circle_stroke(center, 8., (1.2, ink));
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        "i",
        FontId::proportional(13.),
        ink,
    );
    if r.has_focus() {
        ui.painter().circle_stroke(center, 11., (1., ink));
    }
    let r = r.on_hover_cursor(egui::CursorIcon::Help);
    if open {
        egui::Popup::from_response(&r)
            .open_bool(&mut open)
            .sense(crate::v2_focus::SURFACE)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_max_width(290.);
                ui.label(text);
            });
        if !open {
            r.surrender_focus();
        }
    } else if r.hovered() || r.has_focus() {
        focus_hint(&r, text);
    }
    ui.data_mut(|d| d.insert_temp(id, open));
}

#[test]
fn help_is_small_and_keyboard_accessible() {
    use egui_kittest::kittest::Queryable;
    let mut h = egui_kittest::Harness::new_ui(|ui| info(ui, "Model download"));
    let tip = h.get_by_label("Model download");
    assert!(tip.rect().width() <= 24.);
    tip.focus();
    h.run_steps(4);
    assert!(h.query_all_by_label("Model download").count() >= 2);
}

#[test]
fn tap_keeps_info_readable_until_outside_click() {
    use egui_kittest::kittest::Queryable;
    let mut h = egui_kittest::Harness::new_ui(|ui| {
        info(ui, "First use downloads a model");
        ui.add_space(110.);
        let _ = ui.button("Elsewhere");
    });
    h.get_by_label("First use downloads a model").click();
    h.run_steps(8);
    let away = h.get_by_label("Elsewhere").rect().center();
    h.hover_at(away);
    h.run_steps(10);
    assert!(h.query_all_by_label("First use downloads a model").count() >= 2);
    h.get_by_label("Elsewhere").click();
    h.run_steps(8);
    assert_eq!(
        h.query_all_by_label("First use downloads a model").count(),
        1
    );
}
