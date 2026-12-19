//! Direct manipulation in the gallery. The grip geometry determines what
//! moves, so these are tool hit regions like the existing center handle.
use super::*;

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

pub(super) fn gesture(
    app: &mut RpeApp,
    ui: &egui::Ui,
    resp: &egui::Response,
    img: egui::Rect,
) -> bool {
    let Some((mi, ci)) = app.active_mask_component() else {
        return false;
    };
    let Some(edit) = app.mask_edit() else {
        return false;
    };
    let down = resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    let Some(pos) = resp
        .interact_pointer_pos()
        .filter(|_| down)
        .or_else(|| resp.hover_pos())
    else {
        return false;
    };
    if edit.body_drag.is_some() {
        return false;
    }
    let geo = &app.develop.working().masks[mi].components[ci].geometry;
    let screen = |p| {
        let [x, y] = app.to_display_uv(p, img.size());
        img.lerp_inside(egui::vec2(x, y))
    };
    let uv = app.to_anchor_uv(img_uv(img, pos), img.size());
    let handle = edit.handle_drag.or_else(|| {
        mask_handles(geo)
            .into_iter()
            .map(|(h, p)| (h, screen(p).distance(pos)))
            .filter(|(_, d)| *d <= 12.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(h, _)| h)
    });
    let mut offset = None;
    let mut rotated = None;
    let selected = match (geo, handle) {
        (
            MaskGeometry::Linear { .. },
            Some(h @ (MaskHandle::LinearStart | MaskHandle::LinearEnd)),
        ) => {
            ui.ctx().set_cursor_icon(if down {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
            h
        }
        (MaskGeometry::Linear { start, end }, None | Some(MaskHandle::LinearRotate)) => {
            let a = screen(*start);
            let b = screen(*end);
            let center = a.lerp(b, 0.5);
            let Some((bias, half)) = linear_rotation(a, b, pos, edit.review.rotation) else {
                return false;
            };
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            crop_rotate::paint_rotate_cursor(ui.painter(), center, pos);
            let anchor = |p| app.to_anchor_uv(img_uv(img, p), img.size());
            rotated = Some((anchor(center + half), anchor(center - half)));
            offset = Some((bias, 0.));
            MaskHandle::LinearRotate
        }
        (
            MaskGeometry::Radial {
                center,
                radius,
                angle,
                ..
            },
            None | Some(MaskHandle::RadialRotate),
        ) => {
            let c = screen(*center);
            if handle.is_none()
                && !outer_ring(
                    radial_ellipse_distance(uv, *center, *radius, *angle),
                    pos.distance(c),
                )
            {
                return false;
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            crop_rotate::paint_rotate_cursor(ui.painter(), c, pos);
            let pointer = (uv[0] - center[0]).atan2(center[1] - uv[1]).to_degrees();
            let bias = edit.review.rotation.unwrap_or(*angle - pointer);
            offset = Some((bias, pointer + bias));
            MaskHandle::RadialRotate
        }
        _ => return false,
    };
    if !down {
        return true;
    }
    if let Some(edit) = app.mask_edit_mut() {
        edit.handle_drag = Some(selected);
        edit.review.rotation = offset.map(|(bias, _)| bias);
    }
    let geometry = &mut app.develop.working_mut().masks[mi].components[ci].geometry;
    match geometry {
        MaskGeometry::Linear { start, end } => {
            if let Some((a, b)) = rotated {
                *start = a;
                *end = b;
            } else if selected == MaskHandle::LinearStart {
                symmetric(start, end, uv)
            } else {
                symmetric(end, start, uv)
            }
        }
        MaskGeometry::Radial { angle, .. } => {
            if let Some((_, next)) = offset {
                *angle = crop_rotate::angle_delta(0., next);
            }
        }
        _ => return false,
    }
    app.finish_mask_geometry_edit();
    true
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
