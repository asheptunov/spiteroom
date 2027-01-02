use super::*;
use egui::{Align2, Color32, Shape, Stroke, StrokeKind};

pub(super) struct Surface<'a> {
    pub parent: Option<egui::LayerId>,
    pub widget: Id,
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
        parent,
        widget,
        outer,
        anchor,
        side,
        photo,
        label,
        t,
        open,
    } = p;
    let (width, pivot, offset) = match side {
        Side::Left | Side::Masks | Side::Versions => (
            room::width(side, photo),
            Align2::LEFT_CENTER,
            room::offset(side, outer, anchor),
        ),
        Side::Right | Side::Detail | Side::Crop => (
            room::width(side, photo),
            Align2::RIGHT_CENTER,
            room::offset(side, outer, anchor),
        ),
        Side::Top if photo => (
            320.,
            Align2::CENTER_TOP,
            vec2(0., outer.top() + 8. - anchor.y),
        ),
        Side::Bottom if photo => (
            outer.width(),
            Align2::CENTER_BOTTOM,
            vec2(0., outer.bottom() - 8. - anchor.y),
        ),
        Side::Top => (388., Align2::CENTER_TOP, vec2(0., -23.)),
        Side::Add => (super::arc::ADD_WIDTH, Align2::CENTER_BOTTOM, vec2(0., 23.)),
        Side::Bottom => (
            super::arc::REVIEW_WIDTH,
            Align2::CENTER_BOTTOM,
            vec2(outer.center().x - anchor.x, 23.),
        ),
        _ => unreachable!("actions have no panel"),
    };
    let strip = photo && side == Side::Bottom;
    let info = photo && side == Side::Left;
    let (bounds, _) = room::bounds(ctx, outer, side, photo, s);
    let dims = widget.with(("panel dimensions", photo));
    let scope = photo && side == Side::Top;
    let previous = ctx.data(|d| d.get_temp::<Vec2>(dims));
    let width = if strip {
        strip::width(outer)
    } else {
        // Sizes saved while the other panels were wider keep only their height.
        previous
            .filter(|_| scope || photo && side == Side::Left)
            .map_or(width, |v| v.x)
    };
    let compact = photo && side == Side::Top;
    let margin = if strip { strip::MARGIN } else { 16 };
    let w = f32::min(width, bounds.width() - 2. * margin as f32).max(1.);
    let (max_h, h) = if strip {
        (strip::limit(outer), strip::inner(ctx, outer))
    } else {
        let max_h = (bounds.height() - 32.).max(1.);
        (max_h, previous.map_or(max_h, |v| v.y.min(max_h)))
    };
    if scope {
        ctx.data_mut(|d| d.insert_temp(side.id().with("scope width"), w));
    }
    let id = widget.with("panel");
    // Clicking the Import page must not raise it over a pinned panel.
    // While the panel is open the top and bottom anchors are hidden.
    if let Some(layer) = parent {
        ctx.set_sublayer(layer, egui::LayerId::new(layer.order, id));
    }
    let area = egui::Area::new(id)
        .order(egui::Order::Middle)
        .pivot(pivot)
        .fixed_pos(anchor + offset)
        .default_size(vec2(w + 32., h + 32.))
        .constrain_to(bounds)
        .sense(crate::v2_focus::SURFACE)
        .fade_in(false)
        .interactable(open);
    let keyboard = open && reveal::focused(ctx, widget);
    ctx.data_mut(|d| d.insert_temp(widget.with("had focus"), keyboard));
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
        let peeking = side == Side::Masks && {
            let key = Id::new("mask eye preview");
            if ctx.input(|i| i.pointer.primary_down()) {
                ctx.data(|d| d.get_temp::<usize>(key).is_some())
            } else {
                ctx.data_mut(|d| d.remove::<usize>(key));
                false
            }
        };
        ui.set_opacity(if peeking { 0. } else { t * t });
        let response = egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
            ui.set_width(w);
            ui.set_max_height(h);
            if strip || previous.is_some() && !scope {
                ui.set_min_height(h);
            }
            ui.spacing_mut().scroll.floating_allocated_width = 0.;
            ui.spacing_mut().scroll.bar_width = 8.;
            let header = header::Header {
                side,
                photo,
                label,
                open,
                filter: side == Side::Top && widget == side.id(),
            };
            if strip {
                strip::show(ui, &header, s, |ui| contents(side, ui));
                return;
            }
            ui.horizontal(|ui| {
                if compact {
                    ui.spacing_mut().interact_size.y = 32.;
                }
                header.show(ui, s);
            });
            ui.add_space(3.);
            if compact || (side == Side::Masks && photo) {
                contents(side, ui);
            } else {
                let available = ui.available_rect_before_wrap();
                let mut rail_area;
                let scroll_ui = if info {
                    // Give the floating scrollbar a real hit area in the
                    // frame margin. An outer-margin offset would animate its
                    // position without shrinking the interaction rectangle.
                    let mut extended = available;
                    extended.max.x += f32::from(margin) - 4.;
                    rail_area = ui.new_child(egui::UiBuilder::new().max_rect(extended));
                    let scroll = &mut rail_area.spacing_mut().scroll;
                    scroll.floating = true;
                    scroll.bar_outer_margin = 0.;
                    &mut rail_area
                } else {
                    &mut *ui
                };
                let scrolled = egui::ScrollArea::vertical()
                    .auto_shrink([false, previous.is_none()])
                    .id_salt(side)
                    .max_height(scroll_ui.available_height())
                    .show(scroll_ui, |ui| {
                        if info {
                            ui.set_width(available.width());
                        } else {
                            crate::v2::scroll_inset(ui);
                        }
                        contents(side, ui);
                        ui.add_space(5.);
                    });
                if info {
                    // The scrollbar fits in the pre-existing frame margin.
                    // Reserve only the body width in the frame's layout.
                    let rect = Rect::from_min_max(
                        available.min,
                        pos2(available.right(), scrolled.inner_rect.bottom()),
                    );
                    ui.advance_cursor_after_rect(rect);
                }
                crate::v2::settle_scroll(ctx, scrolled);
            }
        });
        let floating = side.direction() == Side::Right
            && ctx.data_mut(|d| d.get_temp::<bool>(key().with("float")).unwrap_or(false));
        if !floating && !peeking {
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
            if open && t >= 1. {
                if photo && side == Side::Left {
                    resize(
                        ui,
                        dims,
                        rect,
                        side,
                        true,
                        width,
                        previous,
                        max_h,
                        margin.into(),
                    );
                }
                resize(
                    ui,
                    dims,
                    rect,
                    side,
                    scope,
                    width,
                    previous,
                    max_h,
                    margin.into(),
                );
            }
        }
    })
    .response
    .rect
}
#[allow(clippy::too_many_arguments)]
fn resize(
    ui: &mut Ui,
    id: Id,
    rect: Rect,
    side: Side,
    scope: bool,
    minimum: f32,
    previous: Option<Vec2>,
    max_h: f32,
    margin: f32,
) {
    let horizontal = scope;
    let actual = rect.size() - Vec2::splat(2. * margin);
    // The photo strip rests on the window's edge, so only its top moves.
    let strip = id == strip::dimensions();
    let edges: &[f32] = if strip { &[-1.] } else { &[-1., 1.] };
    for &sign in edges {
        let center = rect.center()
            + if horizontal {
                vec2(sign * (rect.width() * 0.5 - 5.), 0.)
            } else {
                vec2(0., sign * (rect.height() * 0.5 - 5.))
            };
        let size = if horizontal {
            vec2(13., (rect.height() - 38.).max(12.))
        } else {
            vec2((rect.width() - 38.).max(12.), 13.)
        };
        let grip = Rect::from_center_size(center, size);
        let r = ui
            .interact(
                grip,
                id.with((horizontal, sign > 0.)),
                egui::Sense::CLICK | egui::Sense::DRAG,
            )
            .on_hover_cursor(if horizontal {
                egui::CursorIcon::ResizeHorizontal
            } else {
                egui::CursorIcon::ResizeVertical
            });
        let line = if horizontal {
            vec2(0., 12.)
        } else {
            vec2(12., 0.)
        };
        if sign > 0. || strip || r.hovered() || r.dragged() {
            ui.painter().line_segment(
                [center - line, center + line],
                Stroke::new(
                    2.,
                    ui.visuals()
                        .text_color()
                        .gamma_multiply(if r.hovered() || r.dragged() {
                            0.8
                        } else {
                            0.25
                        }),
                ),
            );
        }
        if r.clone()
            .on_hover_text("Drag to resize. Double-click to fit content.")
            .double_clicked()
        {
            ui.ctx().data_mut(|d| d.remove::<Vec2>(id));
            ui.ctx().request_repaint();
        }
        if r.dragged() {
            room::resizing(ui.ctx(), side);
            let mut next = previous.unwrap_or(actual);
            if horizontal {
                let max_width = (ui.ctx().content_rect().width() - 200.).clamp(320., 860.);
                if side == Side::Left {
                    next.x = (actual.x + sign * r.drag_delta().x).clamp(180., max_width.min(600.));
                } else {
                    next.x = (actual.x + 2. * sign * r.drag_delta().x).clamp(320., max_width);
                    next.y = max_h;
                }
            } else {
                next.x = minimum;
                let factor = if matches!(side, Side::Top | Side::Bottom | Side::Add) {
                    1.
                } else {
                    2.
                };
                let least = if strip { strip::LEAST } else { 148. };
                next.y =
                    (actual.y + factor * sign * r.drag_delta().y).clamp(max_h.min(least), max_h);
            }
            ui.ctx().data_mut(|d| d.insert_temp(id, next));
            ui.ctx().request_repaint();
        }
    }
}

impl Reveal {
    pub(super) fn close_by_click(&mut self, ctx: &Context, side: Side) {
        if side == Side::Crop {
            ctx.data_mut(|d| d.insert_temp(Id::new("finish crop panel"), true));
        }
        self.dismiss(side);
    }
}
