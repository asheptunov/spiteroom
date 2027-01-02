//! Direct manipulation in the gallery. The grip geometry determines what
//! moves, so these are tool hit regions like the existing center handle.
use super::*;

#[path = "ui_mask_radial.rs"]
mod radial;

fn symmetric(start: &mut [f32; 2], end: &mut [f32; 2], pos: [f32; 2]) {
    for i in 0..2 {
        let center = (start[i] + end[i]) * 0.5;
        let room = (center + 0.5).min(1.5 - center).max(0.);
        let delta = (pos[i] - center).clamp(-room, room);
        start[i] = center + delta;
        end[i] = center - delta;
    }
}

fn outer_ring(distance: f32, pixels: f32) -> bool {
    distance > 1. && pixels * (1. - 1. / distance) <= 24.
}

/// Keep the axis length and midpoint fixed in display space, including on
/// non-square photos. Capture the angular offset on press to avoid jumping.
fn linear_rotation(
    a: egui::Pos2,
    b: egui::Pos2,
    pos: egui::Pos2,
    bias: Option<f32>,
) -> Option<(f32, egui::Vec2)> {
    let axis = (a - b) * 0.5;
    let cursor = pos - a.lerp(b, 0.5);
    if axis.length_sq() < 0.001 || (bias.is_none() && cursor.dot(axis).abs() <= axis.length_sq()) {
        return None;
    }
    let offset = bias.unwrap_or_else(|| axis.angle() - cursor.angle());
    let result = if cursor.length_sq() < 0.001 {
        axis
    } else {
        egui::Vec2::angled(cursor.angle() + offset) * axis.length()
    };
    Some((offset, result))
}

fn linear_handle(a: egui::Pos2, b: egui::Pos2, grab: egui::Pos2) -> Option<MaskHandle> {
    [
        (MaskHandle::LinearStart, a, 18.),
        (MaskHandle::LinearEnd, b, 18.),
        (MaskHandle::LinearMove, a.lerp(b, 0.5), 12.),
    ]
    .into_iter()
    .map(|(handle, center, radius)| (handle, center.distance(grab), radius))
    .filter(|&(_, distance, radius)| distance <= radius)
    .min_by(|a, b| a.1.total_cmp(&b.1))
    .map(|(handle, _, _)| handle)
    .or_else(|| linear_rotation(a, b, grab, None).map(|_| MaskHandle::LinearRotate))
}

pub(super) fn gesture(
    app: &mut RpeApp,
    ui: &egui::Ui,
    resp: &egui::Response,
    img: egui::Rect,
) -> Option<MaskHandle> {
    let (mi, ci) = app.active_mask_component()?;
    let edit = app.mask_edit()?;
    let down = resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    let pos = resp
        .interact_pointer_pos()
        .filter(|_| down)
        .or_else(|| resp.hover_pos())?;
    if edit.body_drag.is_some() {
        return None;
    }
    let geo = &app.develop.working().masks[mi].components[ci].geometry;
    let screen = |p| {
        let [x, y] = app.to_display_uv(p, img.size());
        img.lerp_inside(egui::vec2(x, y))
    };
    let grab = if down {
        ui.input(|i| i.pointer.press_origin()).unwrap_or(pos)
    } else {
        pos
    };
    if matches!(geo, MaskGeometry::Radial { .. }) {
        let handle = edit.handle_drag.or_else(|| {
            mask_handles(geo)
                .into_iter()
                .map(|(h, p)| {
                    let point = if h == MaskHandle::RadialRotate {
                        edit.review.radial_tip((mi, ci), geo).unwrap_or(p)
                    } else {
                        p
                    };
                    (h, screen(point).distance(grab))
                })
                .filter(|(_, d)| *d <= 12.)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(h, _)| h)
        });
        return radial::gesture(app, ui, img, pos, grab, down, handle)
            .then_some(MaskHandle::RadialRotate);
    }
    if !crate::v2::enabled(ui.ctx()) {
        return None;
    }
    let MaskGeometry::Linear { start, end } = *geo else {
        return None;
    };
    let (a, b) = (screen(start), screen(end));
    let center = a.lerp(b, 0.5);
    let selected = edit.handle_drag.or_else(|| linear_handle(a, b, grab))?;
    let anchor = |p| app.to_anchor_uv(img_uv(img, p), img.size());
    let mut next = (start, end);
    let moved = edit.handle_drag.is_some() || pos != grab;
    let mut rotation = None;
    let mut grab_offset = None;
    if selected == MaskHandle::LinearRotate {
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        crop_rotate::paint_rotate_cursor(ui.painter(), center, pos);
        if down {
            let bias = edit
                .review
                .rotation
                .or_else(|| linear_rotation(a, b, grab, None).map(|(bias, _)| bias));
            if let Some((bias, half)) = linear_rotation(a, b, pos, bias) {
                rotation = Some(bias);
                if moved {
                    next = (anchor(center + half), anchor(center - half));
                }
            }
        }
    } else {
        ui.ctx().set_cursor_icon(if down {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
        if down {
            let origin = match selected {
                MaskHandle::LinearStart => a,
                MaskHandle::LinearEnd => b,
                _ => center,
            };
            let offset = edit.review.linear_grab_offset.unwrap_or(origin - grab);
            let uv = anchor(pos + offset);
            grab_offset = Some(offset);
            if selected == MaskHandle::LinearMove {
                if let Some(edit) = app.mask_edit_mut() {
                    edit.handle_drag = Some(selected);
                    edit.review.linear_grab_offset = grab_offset;
                }
                if moved {
                    app.drag_mask_handle(selected, uv);
                }
                return Some(selected);
            }
            if moved {
                if selected == MaskHandle::LinearStart {
                    symmetric(&mut next.0, &mut next.1, uv);
                } else {
                    symmetric(&mut next.1, &mut next.0, uv);
                }
            }
        }
    }
    if down {
        if let Some(edit) = app.mask_edit_mut() {
            edit.handle_drag = Some(selected);
            edit.review.rotation = rotation;
            edit.review.linear_grab_offset = grab_offset;
        }
        if next != (start, end) {
            app.develop.working_mut().masks[mi].components[ci].geometry = MaskGeometry::Linear {
                start: next.0,
                end: next.1,
            };
            app.finish_mask_geometry_edit();
        }
    }
    Some(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gradient_rotation_uses_both_outer_regions_and_preserves_span() {
        use egui::{pos2, vec2};
        let a = pos2(100., 0.);
        let b = pos2(100., 100.);
        assert!(linear_rotation(a, b, pos2(500., 80.), None).is_none());
        assert!(linear_rotation(a, b, pos2(10., 101.), None).is_some());
        let (bias, half) = linear_rotation(a, b, pos2(160., -10.), None).unwrap();
        assert!((half - vec2(0., -50.)).length() < 0.001);
        let (_, turned) = linear_rotation(a, b, pos2(160., 110.), Some(bias)).unwrap();
        assert!((turned - vec2(50., 0.)).length() < 0.001);
    }
    #[test]
    fn resizing_keeps_the_center_fixed_on_either_side() {
        let mut start = [0.5, 0.35];
        let mut end = [0.5, 0.65];
        symmetric(&mut start, &mut end, [0.2, 0.25]);
        assert_eq!(end, [0.8, 0.75]);
        symmetric(&mut end, &mut start, [0.25, 0.6]);
        assert!((start[0] - 0.75).abs() < 1e-6 && (start[1] - 0.4).abs() < 1e-6);
    }
    #[test]
    fn ring_width_is_constant_in_screen_space() {
        assert!(!outer_ring(0.98, 200.));
        assert!(outer_ring(1.1, 220.));
        assert!(!outer_ring(1.1, 440.));
    }
}
