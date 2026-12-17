use super::*;
use egui::{Align, Align2, Color32, Layout, Shape, Stroke, StrokeKind};

pub(super) struct Surface<'a> {
    pub outer: Rect,
    pub anchor: Pos2,
    pub side: Side,
    pub photo: bool,
    pub label: &'a str,
    pub t: f32,
    pub open: bool,
}

pub(super) fn show(
    ctx: &Context,
    p: Surface<'_>,
    s: &mut Reveal,
    contents: &mut impl FnMut(Side, &mut Ui),
) -> Rect {
    let Surface {
        outer,
        anchor,
        side,
        photo,
        label,
        t,
        open,
    } = p;
    let (width, pivot, offset) = match side {
        Side::Left => (275., Align2::LEFT_CENTER, vec2(-23., 0.)),
        Side::Top => (340., Align2::CENTER_TOP, vec2(0., -23.)),
        Side::Right => (330., Align2::RIGHT_CENTER, vec2(23., 0.)),
        Side::Bottom => (470., Align2::CENTER_BOTTOM, vec2(0., 23.)),
    };
    let bounds = outer.shrink(8.);
    let w = f32::min(width, bounds.width() - 32.).max(1.);
    let h = (bounds.height() - 32.).max(1.);
    let id = side.id().with("panel");
    let area = egui::Area::new(id)
        .order(egui::Order::Middle)
        .pivot(pivot)
        .fixed_pos(anchor + offset)
        .default_size(vec2(w + 32., h + 32.))
        .constrain_to(bounds)
        .sense(egui::Sense::click())
        .fade_in(false)
        .interactable(open);
    area.show(ctx, |ui| {
        let style = ui.style_mut();
        style.visuals = egui::Visuals::dark();
        style.spacing.item_spacing = vec2(7., 7.);
        style.spacing.button_padding = vec2(9., 5.);
        style.spacing.interact_size.y = 27.;
        style.visuals.override_text_color = Some(Color32::from_gray(233));
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_white_alpha(13);
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_white_alpha(32);
        style.visuals.widgets.hovered.bg_stroke = Stroke::new(1., Color32::from_white_alpha(75));
        for v in [
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered,
            &mut style.visuals.widgets.active,
        ] {
            v.corner_radius = 8.into();
        }
        let bg = ui.painter().add(Shape::Noop);
        let painter = ui.painter().clone();
        if !open {
            ui.disable();
        }
        // Clip the emerging content to the moving edge, including reverse transitions.
        let button = Rect::from_center_size(anchor, Vec2::splat(46.));
        let expanding = |full: Rect| {
            Rect::from_min_max(button.min.lerp(full.min, t), button.max.lerp(full.max, t))
        };
        if t < 1. {
            let last = ctx
                .data(|d| d.get_temp::<Rect>(id.with("bounds")))
                .unwrap_or(button);
            ui.set_clip_rect(ui.clip_rect().intersect(expanding(last).shrink(6.)));
        }
        ui.set_opacity(t * t);
        let response = egui::Frame::NONE.inner_margin(16).show(ui, |ui| {
            ui.set_width(w);
            ui.set_max_height(h);
            ui.horizontal(|ui| {
                if side == Side::Right
                    && ctx.input(|i| i.pointer.primary_down())
                    && ctx.data_mut(|d| d.get_temp::<bool>(key().with("float")).unwrap_or(false))
                {
                    ui.set_opacity(0.);
                }
                ui.label(egui::RichText::new(label).strong().size(16.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        s.dismiss(side);
                        s.restore = Some(side);
                        ctx.request_repaint();
                    }
                    if photo
                        && side == Side::Top
                        && ui.selectable_label(s.pinned, "Keep open").clicked()
                    {
                        s.pinned = !s.pinned;
                        s.active = if s.pinned { None } else { Some(side) };
                        s.leave = None;
                    }
                });
            });
            ui.add_space(3.);
            if side == Side::Left && label == "Filmstrip" {
                contents(side, ui);
            } else {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .id_salt(label)
                    .max_height(ui.available_height())
                    .show(ui, |ui| {
                        contents(side, ui);
                        ui.add_space(5.);
                    });
            }
        });
        let floating = side == Side::Right
            && ctx.data_mut(|d| d.get_temp::<bool>(key().with("float")).unwrap_or(false));
        if !floating {
            let full = response.response.rect;
            ctx.data_mut(|d| d.insert_temp(id.with("bounds"), full));
            let rect = expanding(full);
            let mut shapes = vec![];
            for (spread, alpha) in [(12., 6), (7., 9), (3., 16)] {
                shapes.push(Shape::rect_filled(
                    rect.expand(spread).translate(vec2(0., 5.)),
                    24,
                    Color32::from_black_alpha(alpha).gamma_multiply(t),
                ));
            }
            shapes.push(Shape::rect_filled(
                rect,
                22,
                Color32::from_rgba_unmultiplied(36, 36, 39, 244).gamma_multiply(t),
            ));
            shapes.push(Shape::rect_stroke(
                rect,
                22,
                Stroke::new(1., Color32::from_white_alpha(49).gamma_multiply(t)),
                StrokeKind::Inside,
            ));
            if let Some(pointer) = ctx.pointer_hover_pos() {
                paint::rim(&mut shapes, rect, pointer, t);
            }
            painter.set(bg, Shape::Vec(shapes));
        }
    })
    .response
    .rect
}
