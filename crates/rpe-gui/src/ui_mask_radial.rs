//! Radial mask rotation is rigid in the displayed photo. Saved ellipses
//! describe the same shape in the mask's existing normalized anchor space.
use super::*;
use egui::{Pos2, Rect, Vec2};

pub(super) fn gesture(
    app: &mut RpeApp,
    ui: &egui::Ui,
    img: Rect,
    pos: Pos2,
    grab: Pos2,
    down: bool,
    handle: Option<MaskHandle>,
) -> bool {
    let Some((mi, ci)) = app.active_mask_component() else {
        return false;
    };
    let geometry = &app.develop.working().masks[mi].components[ci].geometry;
    let MaskGeometry::Radial {
        center,
        radius,
        angle,
        feather,
    } = *geometry
    else {
        return false;
    };
    let screen = |point| {
        let [x, y] = app.to_display_uv(point, img.size());
        img.lerp_inside(egui::vec2(x, y))
    };
    let anchor = |point| app.to_anchor_uv(img_uv(img, point), img.size());
    let pivot = screen(center);
    match handle {
        Some(MaskHandle::RadialRotate) => {}
        None if crate::v2::enabled(ui.ctx())
            && super::outer_ring(
                radial_ellipse_distance(anchor(grab), center, radius, angle),
                grab.distance(pivot),
            ) => {}
        _ => return false,
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
    crop_rotate::paint_rotate_cursor(ui.painter(), pivot, pos);
    if !down {
        return true;
    }

    let retained = app
        .mask_edit()
        .and_then(|edit| edit.review.radial_tip((mi, ci), geometry));
    let start = app
        .mask_edit()
        .and_then(|edit| edit.review.radial_rotation)
        .unwrap_or_else(|| {
            let stem = rotate_uv([0., -(radius[1] + RADIAL_ROTATE_GAP)], angle);
            RadialRotation {
                pointer_angle: (grab - pivot).angle(),
                initial_stem: screen(
                    retained.unwrap_or([center[0] + stem[0], center[1] + stem[1]]),
                ) - pivot,
                radius,
                angle,
            }
        });
    if pos.distance_sq(pivot) < 1.0 {
        return true;
    }

    let rotation = (pos - pivot).angle() - start.pointer_angle;
    let (next_radius, next_angle) = if rotation == 0. {
        (start.radius, start.angle)
    } else {
        let turn = egui::emath::Rot2::from_angle(rotation);
        let axis = |offset| {
            let [x, y] = rotate_uv(offset, start.angle);
            let end = screen([center[0] + x, center[1] + y]);
            let [x, y] = anchor(pivot + turn * (end - pivot));
            egui::vec2(x - center[0], y - center[1])
        };
        principal_axes(axis([start.radius[0], 0.]), axis([0., start.radius[1]]))
    };
    let tip = anchor(pivot + egui::emath::Rot2::from_angle(rotation) * start.initial_stem);
    if let Some(edit) = app.mask_edit_mut() {
        edit.handle_drag = Some(MaskHandle::RadialRotate);
        edit.review.radial_rotation = Some(start);
        edit.review.remember_radial_tip(
            (mi, ci),
            MaskGeometry::Radial {
                center,
                radius: next_radius,
                angle: next_angle,
                feather,
            },
            tip,
        );
    }
    if (radius, angle) != (next_radius, next_angle) {
        if let MaskGeometry::Radial { radius, angle, .. } =
            &mut app.develop.working_mut().masks[mi].components[ci].geometry
        {
            *radius = next_radius;
            *angle = next_angle;
        }
        app.finish_mask_geometry_edit();
    }
    true
}

/// Converting the rotated screen axes back to normalized UV can skew them.
/// The ellipse's squared radii and axes are the eigenpairs of the symmetric
/// matrix formed by the outer products of those two transformed vectors.
fn principal_axes(x: Vec2, y: Vec2) -> ([f32; 2], f32) {
    let xx = x.x * x.x + y.x * y.x;
    let yy = x.y * x.y + y.y * y.y;
    let xy = x.x * x.y + y.x * y.y;
    let spread = (xx - yy).hypot(2. * xy);
    let major = (0.5 * (xx + yy + spread)).sqrt();
    let minor = (x.x * y.y - x.y * y.x).abs() / major.max(f32::MIN_POSITIVE);
    let major_angle = 0.5 * (2. * xy).atan2(xx - yy);
    let major_axis = Vec2::angled(major_angle);
    let minor_axis = egui::vec2(-major_axis.y, major_axis.x);
    // Choose the axis closest to the original Y grip's direction so its
    // label and sign stay consistent when one radius crosses the other.
    let (radii, y_axis) = if y.dot(major_axis).abs() > y.dot(minor_axis).abs() {
        ([minor, major], major_axis)
    } else {
        ([major, minor], minor_axis)
    };
    let y_axis = if y.dot(y_axis) < 0. { -y_axis } else { y_axis };
    let angle = y_axis.angle().to_degrees() - 90.;
    (radii, crop_rotate::angle_delta(0., angle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smoke_helpers::app_with_photos;
    use egui::{pos2, vec2, Event, PointerButton};

    #[test]
    fn skewed_axes_are_reencoded_as_the_same_ellipse() {
        let x = vec2(0.2, 0.4);
        let y = vec2(-0.1, 0.2);
        let (radius, angle) = principal_axes(x, y);
        for step in 0..16 {
            let t = std::f32::consts::TAU * step as f32 / 16.;
            let p = x * t.cos() + y * t.sin();
            assert!(
                (radial_ellipse_distance([p.x, p.y], [0., 0.], radius, angle) - 1.).abs() < 0.001
            );
        }
    }

    #[test]
    fn a_radial_drag_rotates_the_outline_and_coverage_on_a_wide_photo() {
        let img = Rect::from_min_size(pos2(30., 30.), vec2(300., 150.));
        let area = img.expand(20.);
        let pivot = img.center();
        // Classic exposes a named handle and the New UI also lets you grab
        // the outer ring. Both should rotate the same ellipse on screen.
        for (gallery, from, to) in [
            (false, pivot - vec2(0., 57.), pivot + vec2(57., 0.)),
            (true, pivot + vec2(105., 0.), pivot + vec2(0., 105.)),
        ] {
            let (mut app, _) = app_with_photos(1);
            app.enter_mask_mode();
            app.add_geometry_mask(default_radial_geometry());
            let mut h = egui_kittest::Harness::new_ui_state(
                move |ui, app: &mut RpeApp| {
                    let ctx = ui.ctx().clone();
                    ctx.data_mut(|data| data.insert_temp(egui::Id::new("gallery"), gallery));
                    app.mask_interact_and_paint(ui, &ctx, img, area, None);
                },
                app,
            );
            let press = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            h.event(Event::PointerMoved(from));
            h.step();
            h.event(press(from, true));
            h.step();
            assert_eq!(
                h.state().develop.working().masks[0].components[0].geometry,
                default_radial_geometry(),
                "grabbing should keep the original ellipse"
            );
            h.event(Event::PointerMoved(to));
            h.step();
            h.event(press(to, false));
            h.step();

            let app = h.state();
            let edit = app.develop.working();
            let mask = &edit.masks[0];
            let MaskGeometry::Radial {
                center,
                radius,
                angle,
                feather,
            } = mask.components[0].geometry
            else {
                panic!("expected a radial mask");
            };
            assert_eq!(center, [0.5, 0.5]);
            assert_eq!(feather, 0.5);
            // The 90° turn puts the original 90 pt horizontal radius
            // vertically and the original 45 pt vertical radius horizontally.
            assert!(
                (radial_ellipse_distance([0.65, 0.5], center, radius, angle) - 1.).abs() < 0.001
            );
            assert!(
                (radial_ellipse_distance([0.5, 1.1], center, radius, angle) - 1.).abs() < 0.001
            );
            assert!(app.mask_edit().unwrap().handle_drag.is_none());

            let coverage = rpe_core::coverage_for_edit(mask, 300, 150, (300, 150), edit);
            assert!(coverage[75 * 300 + 210] < 0.01);
            assert!(coverage[135 * 300 + 150] > 0.5);
        }
    }
    #[test]
    fn radial_rotate_stem_tracks_the_pointer_at_constant_screen_angle() {
        let img = Rect::from_min_size(pos2(30., 30.), vec2(300., 150.));
        let pivot = img.center();
        let guide = vec2(0., -57.);
        let (mut app, _) = app_with_photos(1);
        app.enter_mask_mode();
        app.add_geometry_mask(default_radial_geometry());
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, app: &mut RpeApp| {
                let ctx = ui.ctx().clone();
                crate::v2::enable(&ctx, true);
                app.mask_interact_and_paint(ui, &ctx, img, img.expand(80.), None);
            },
            app,
        );
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let assert_stem = |h: &egui_kittest::Harness<'_, RpeApp>, expected: Pos2| {
            let stem = h
                .output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::LineSegment { points, .. } if points[0].distance(pivot) < 0.01 => {
                        Some(points[1])
                    }
                    _ => None,
                })
                .expect("radial rotation stem");
            assert!(
                stem.distance(expected) < 0.05,
                "stem {stem:?}, expected {expected:?}"
            );
        };
        let from = pivot + guide;
        h.event(Event::PointerMoved(from));
        h.step();
        h.event(button(from, true));
        h.step();
        for degrees in (5..=360).step_by(5) {
            let expected =
                pivot + egui::emath::Rot2::from_angle((degrees as f32).to_radians()) * guide;
            h.event(Event::PointerMoved(expected));
            h.step();
            assert_stem(&h, expected);
            if degrees == 35 {
                let geometry = h.state().develop.working().masks[0].components[0]
                    .geometry
                    .clone();
                h.event(button(expected, false));
                h.step();
                assert_stem(&h, expected);
                assert!(h.state().mask_edit().unwrap().handle_drag.is_none());
                h.event(button(expected, true));
                h.step();
                assert_stem(&h, expected);
                assert!(matches!(
                    h.state().mask_edit().unwrap().handle_drag,
                    Some(MaskHandle::RadialRotate)
                ));
                assert_eq!(
                    h.state().develop.working().masks[0].components[0].geometry,
                    geometry
                );
            }
        }
    }
}
