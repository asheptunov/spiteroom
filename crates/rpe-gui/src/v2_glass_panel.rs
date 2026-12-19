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
        Side::Left if photo => (305., Align2::LEFT_CENTER, vec2(42., 0.)),
        Side::Masks | Side::Versions => (
            408.,
            Align2::LEFT_CENTER,
            vec2(42., outer.center().y - anchor.y),
        ),
        Side::Right | Side::Detail | Side::Crop if photo => (
            if side == Side::Crop { 320. } else { 350. },
            Align2::RIGHT_CENTER,
            vec2(-42., outer.center().y - anchor.y),
        ),
        Side::Left => (305., Align2::LEFT_CENTER, vec2(-23., 0.)),
        Side::Top if photo => (
            320.,
            Align2::CENTER_TOP,
            vec2(0., outer.top() + 8. - anchor.y),
        ),
        Side::Bottom if photo => (
            602.,
            Align2::CENTER_BOTTOM,
            vec2(0., outer.bottom() - 8. - anchor.y),
        ),
        Side::Top => (388., Align2::CENTER_TOP, vec2(0., -23.)),
        Side::Right => (408., Align2::RIGHT_CENTER, vec2(23., 0.)),
        Side::Bottom => (520., Align2::CENTER_BOTTOM, vec2(0., 23.)),
        _ => unreachable!("actions have no panel"),
    };
    let bounds = outer.shrink(8.);
    let compact = photo && matches!(side, Side::Top | Side::Bottom);
    let margin = if compact && side == Side::Bottom {
        10
    } else {
        16
    };
    let w = f32::min(width, bounds.width() - 2. * margin as f32).max(1.);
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
        ui.spacing_mut().interact_size.y = 40.;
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
        let response = egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
            ui.set_width(w);
            ui.set_max_height(h);
            ui.horizontal(|ui| {
                if compact {
                    ui.spacing_mut().interact_size.y = 32.;
                }
                if side.direction() == Side::Right
                    && ctx.input(|i| i.pointer.primary_down())
                    && ctx.data_mut(|d| d.get_temp::<bool>(key().with("float")).unwrap_or(false))
                {
                    ui.set_opacity(0.);
                }
                ui.label(egui::RichText::new(label).heading().strong());
                if photo {
                    crate::v2_develop::resets::header(ui, side);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::v2::icon(ui, "Close", "close").clicked() {
                        s.dismiss(side);
                        s.restore = Some(side);
                        ctx.request_repaint();
                    }
                    let pinned = s.pinned[side as usize];
                    if crate::v2::icon(
                        ui,
                        if pinned { "Unpin" } else { "Keep open" },
                        if pinned { "unpin" } else { "pin" },
                    )
                    .clicked()
                    {
                        s.pinned[side as usize] = !pinned;
                        s.active = if pinned { Some(side) } else { None };
                        s.leave = None;
                    }
                });
            });
            ui.add_space(3.);
            if compact || (side == Side::Left && photo) {
                contents(side, ui);
            } else {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .id_salt(side)
                    .max_height(ui.available_height())
                    .show(ui, |ui| {
                        contents(side, ui);
                        ui.add_space(5.);
                    });
            }
        });
        let floating = side.direction() == Side::Right
            && ctx.data_mut(|d| d.get_temp::<bool>(key().with("float")).unwrap_or(false));
        if !floating {
            let full = response.response.rect;
            ctx.data_mut(|d| d.insert_temp(id.with("bounds"), full));
            let rect = expanding(full);
            let mut shapes = vec![];
            shapes.push(Shape::Rect(
                egui::epaint::Shadow {
                    offset: [0, 4],
                    blur: 19,
                    spread: 0,
                    color: Color32::from_black_alpha(62).gamma_multiply(t),
                }
                .as_shape(rect, 22),
            ));
            let backdrop = frost::backdrop(ctx, rect, 22, t);
            let opacity = if backdrop.is_some() { 200 } else { 240 };
            shapes.extend(backdrop);
            shapes.push(Shape::rect_filled(
                rect,
                22,
                crate::v2::glass_color(ctx, opacity).gamma_multiply(t),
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
