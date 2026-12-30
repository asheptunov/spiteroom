//! Normalized framing, input and clipped painting for any pair.
use super::*;
use egui::{vec2, Color32, Pos2, Sense};

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Interaction {
    Gallery,
    Editor,
    ReadOnly,
}

pub(super) struct View {
    pub(super) clicked: Option<usize>,
    pub(super) edited: Option<(Rect, Rect)>,
}

pub(super) fn rooms(area: Rect, shell: ComparisonShell) -> [Rect; 2] {
    let mut rooms = [area; 2];
    if shell == Split {
        let axis = usize::from(area.height() > area.width());
        let gap = 6_f32.min(area.size()[axis] * 0.25);
        rooms[0].max[axis] = area.center()[axis] - gap;
        rooms[1].min[axis] = area.center()[axis] + gap;
    }
    rooms
}

fn clips(rooms: [Rect; 2], compare: BeforeAfter, frame: Rect) -> [Rect; 2] {
    let mut clips = rooms;
    match compare.shell {
        Single => clips[usize::from(compare.display() == DisplayImage::Before)] = Rect::NOTHING,
        Wipe => {
            let divider = frame.left() + frame.width() * compare.wipe;
            clips[0].max.x = divider;
            clips[1].min.x = divider;
        }
        Split => {}
    }
    clips
}

pub(super) fn show(
    ui: &mut Ui,
    sides: &[Side; 2],
    compare: &mut BeforeAfter,
    zoom: &mut zoom::PreviewZoom,
    keymap: &Keymap,
    interaction: Interaction,
    reverse: bool,
) -> View {
    let open = interaction == Interaction::Gallery;
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    let rooms = rooms(area, compare.shell);
    let mut sizes = sides.each_ref().map(|s| s.full.max(Vec2::splat(1.)));
    if compare.shell == Wipe {
        sizes[0] = sizes[1];
    }
    let ppp = ui.ctx().pixels_per_point();
    let rects = zoom::linked(zoom, rooms, sizes, ppp);
    let active = rects[1].intersect(rooms[1]);
    let popup = popup_owns_gesture(ui.ctx());
    let mut view = View {
        clicked: None,
        edited: None,
    };
    let mut focus = None;
    let mut divider = false;
    if !popup && compare.shell == Wipe && active.is_positive() {
        let x = active.left() + active.width() * compare.wipe;
        let handle =
            Rect::from_center_size(egui::pos2(x, active.center().y), vec2(28., active.height()));
        let r = ui.interact(handle, ui.id().with("wipe divider"), Sense::DRAG);
        divider = r.dragged() || r.hovered();
        if r.dragged() {
            if let Some(p) = r.interact_pointer_pos() {
                compare.wipe = ((p.x - active.left()) / active.width()).clamp(0., 1.);
            }
        }
        r.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    }
    let shown = clips(rooms, *compare, active);
    for i in 0..2 {
        let clip = shown[i];
        if !clip.is_positive() || popup {
            continue;
        }
        let rect = rects[i];
        let bounds = clip.intersect(rect);
        let target = if compare.shell == Wipe {
            bounds.shrink2(vec2(14., 0.))
        } else {
            clip
        };
        if !target.is_positive() {
            continue;
        }
        let sense = if open || compare.shell == Single {
            Sense::click_and_drag()
        } else {
            Sense::CLICK | Sense::DRAG
        };
        let response = ui.interact(target, ui.id().with(("pair", i)), sense);
        if open || compare.shell == Single {
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    if compare.shell == Single {
                        format!("Show {}", sides[1 - i].label)
                    } else {
                        format!("Open {}", sides[i].label)
                    },
                )
            });
        }
        if response.has_focus() {
            focus = Some(target);
        }
        if response.contains_pointer() {
            let anchor = ui
                .ctx()
                .pointer_hover_pos()
                .map(|p| rects[1].min + (p - rect.min) / rect.size() * rects[1].size());
            let factor = ui.input(|i| i.zoom_delta());
            if factor != 1. {
                zoom.zoom_by(factor, anchor);
            }
            let delta = scroll_gesture::read(ui.ctx(), keymap).pan;
            if delta != Vec2::ZERO {
                let pan = if reverse { -delta } else { delta };
                zoom.pan(pan / rect.size() * rects[1].size());
                ui.ctx().request_repaint();
            }
        }
        if response.dragged() {
            zoom.pan(response.drag_delta() / rect.size() * rects[1].size());
        }
        if response.clicked() {
            if compare.shell == Single {
                compare.toggled_before ^= true;
                ui.ctx().request_repaint();
            } else if open {
                view.clicked = Some(i);
            } else {
                let anchor = response
                    .interact_pointer_pos()
                    .map(|p| rects[1].min + (p - rect.min) / rect.size() * rects[1].size());
                zoom.toggle(anchor);
            }
        }
        if !divider {
            response.on_hover_cursor(if zoom.is_fit() {
                egui::CursorIcon::PointingHand
            } else {
                egui::CursorIcon::Grab
            });
        }
    }
    let rects = zoom::linked(zoom, rooms, sizes, ppp);
    let active = rects[1].intersect(rooms[1]);
    let shown = clips(rooms, *compare, active);
    if interaction == Interaction::Editor {
        ui.ctx()
            .data_mut(|d| d.insert_temp(Id::new("gallery current photo"), rects[1]));
        if compare.shell == Split {
            crate::v2_glass::frost::split(ui.ctx(), rects[0], rects[1]);
        }
    }
    for i in 0..2 {
        if shown[i].is_positive() {
            paint(
                ui,
                &sides[i],
                rects[i],
                shown[i],
                compare.shell == Wipe && i == 1,
            );
            if i == 1 && sides[i].texture.is_some() && sides[i].error.is_none() {
                view.edited = Some((rects[i], shown[i]));
            }
        }
    }
    if compare.shell == Wipe && active.is_positive() {
        let x = active.left() + active.width() * compare.wipe;
        let p = ui.painter_at(area);
        let line = [Pos2::new(x, active.top()), Pos2::new(x, active.bottom())];
        p.line_segment(line, (3., Color32::from_black_alpha(140)));
        p.line_segment(line, (1.5, Color32::WHITE));
        let handle = Pos2::new(x, active.center().y);
        p.circle(
            handle,
            9.,
            Color32::from_black_alpha(170),
            (2., Color32::WHITE),
        );
    }
    if let Some(target) = focus {
        ui.painter().rect_stroke(
            target,
            4,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    view
}

fn paint(ui: &mut Ui, side: &Side, rect: Rect, clip: Rect, right: bool) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(clip), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(clip));
        if let (Some(texture), None) = (&side.texture, &side.error) {
            framing::shadow(ui, rect);
            egui::Image::new(texture).paint_at(ui, rect);
        } else {
            ui.centered_and_justified(|ui| {
                ui.add(egui::Label::new(side.error.as_deref().unwrap_or("Loading…")).wrap())
            });
        }
        let top = if right {
            clip.right_top() - vec2(8., -8.)
        } else {
            clip.left_top() + vec2(8., 8.)
        };
        let anchor = if right {
            egui::Align2::RIGHT_TOP
        } else {
            egui::Align2::LEFT_TOP
        };
        let width = (clip.width() - 16.).clamp(1., 360.);
        let max = anchor.anchor_size(top, vec2(width, 28.));
        ui.scope_builder(egui::UiBuilder::new().max_rect(max), |ui| {
            if right {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    badge(ui, &side.label)
                });
            } else {
                badge(ui, &side.label);
            }
        });
    });
}

fn badge(ui: &mut Ui, label: &str) {
    egui::Frame::new()
        .fill(Color32::from_black_alpha(187))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(label).color(Color32::WHITE))
                    .truncate()
                    .selectable(false),
            );
        });
}
