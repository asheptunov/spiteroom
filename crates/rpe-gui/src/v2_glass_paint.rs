use super::*;
use egui::{Color32, Shape, Stroke, StrokeKind};

fn falloff(distance: f32, radius: f32) -> f32 {
    let x = (1. - distance / radius).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

// Trace the actual rounded edge so light is confined to the material.
pub(crate) fn rim(out: &mut Vec<Shape>, rect: Rect, pointer: Pos2, alpha: f32) {
    rounded_rim(out, rect, pointer, alpha, 22.);
}
pub(crate) fn rounded_rim(out: &mut Vec<Shape>, rect: Rect, pointer: Pos2, alpha: f32, r: f32) {
    let radius = (rect.height().min(rect.width()) * 0.5 - 0.5).clamp(0., r);
    if radius < 1. || rect.distance_to_pos(pointer) > 170. {
        return;
    }
    let mut path = Vec::new();
    let centers = rect.shrink(radius);
    let mut prev: Option<Pos2> = None;
    for (i, c) in [
        centers.right_bottom(),
        centers.left_bottom(),
        centers.left_top(),
        centers.right_top(),
        centers.right_bottom(),
    ]
    .into_iter()
    .enumerate()
    {
        for step in 0..=7 {
            let angle = (i as f32 + step as f32 / 7.) * std::f32::consts::FRAC_PI_2;
            let point = c + Vec2::angled(angle) * radius;
            if let Some(start) = prev {
                let n = (point.distance(start) / 14.).ceil().max(1.) as usize;
                for k in 0..n {
                    let a = start.lerp(point, k as f32 / n as f32);
                    path.push(a);
                }
            }
            if i == 4 {
                out.push(Shape::closed_line(
                    path,
                    egui::epaint::PathStroke::new_uv(1.35, move |_, p| {
                        Color32::from_white_alpha(145)
                            .gamma_multiply(alpha * falloff(pointer.distance(p), 170.))
                    }),
                ));
                return;
            }
            prev = Some(point);
        }
    }
}

// Evaluate proximity at the stationary hit target, never at the displaced lens.
fn magnet(offset: Vec2, motion: bool) -> (Vec2, f32) {
    if !motion {
        return (Vec2::ZERO, 1.);
    }
    let pull = falloff(offset.length(), 118.);
    (offset * (0.10 * pull), 1. + 0.23 * pull)
}

pub(super) fn lens(ui: &Ui, c: Pos2, side: Side, mode: Mode, alpha: f32, focus: bool, label: &str) {
    let pointer = ui
        .ctx()
        .pointer_hover_pos()
        .unwrap_or(c + vec2(-270., -280.));
    let strength = if focus {
        1.
    } else {
        falloff(c.distance(pointer), 270.)
    };
    let (shift, scale) = magnet(pointer - c, crate::v2::motion(ui.ctx()));
    let o = crate::v2::lenses::options(ui.ctx());
    let scale = o.size as f32 / 45. * (1. + (scale - 1.) * o.growth as f32 / 23.);
    let c = c + shift * (o.pull as f32 / 100.);
    let light = (pointer - c + vec2(-6., -16.)).normalized();
    let p = ui.painter();
    let intensity = alpha * (0.42 + 0.58 * strength);
    let white = |a| Color32::from_white_alpha(a).gamma_multiply(intensity);
    let ink = Color32::from_gray(if crate::v2::light(ui.ctx()) { 35 } else { 245 })
        .gamma_multiply(alpha * (0.62 + 0.38 * strength));
    let radius = 22.5 * scale;
    for (spread, a) in [(5., 10), (2., 22)] {
        p.circle_filled(
            c - light * (1. + strength * 2.),
            radius + spread,
            Color32::from_black_alpha(a).gamma_multiply(intensity),
        );
    }
    if let Some(bg) = frost::backdrop(
        ui.ctx(),
        Rect::from_center_size(c, Vec2::splat(radius * 2.)),
        radius.ceil() as u8,
        alpha,
    ) {
        p.add(bg);
        p.circle_filled(
            c,
            radius,
            crate::v2::glass_color(ui.ctx(), 154).gamma_multiply(alpha),
        );
    } else if frost::enabled(ui.ctx()) {
        // A comparison or loading frame may have no sampleable preview.
        // Keep sharp overlays below the lens until the texture is ready.
        p.circle_filled(
            c,
            radius,
            crate::v2::glass_color(ui.ctx(), 245).gamma_multiply(alpha),
        );
    }
    p.circle_filled(c, radius, white(21));
    p.circle_stroke(c, radius, Stroke::new(1., white(60)));
    for (width, amount) in [(2.0, 29), (1.1, 105)] {
        let arc =
            |i: i32| c + Vec2::angled(light.angle() + i as f32 * 0.081) * (radius - width * 0.35);
        let peak = arc(0);
        let tint = white(amount);
        p.add(Shape::line(
            (-17..=17).map(arc).collect(),
            egui::epaint::PathStroke::new_uv(width, move |_, pt| {
                tint.gamma_multiply(falloff(pt.distance(peak), radius * 1.28))
            }),
        ));
    }
    if focus {
        p.circle_stroke(c, radius + 3., Stroke::new(1.6, ink));
        let galley = p.layout_no_wrap(label.into(), egui::FontId::proportional(14.), ink);
        let size = galley.size() + vec2(18., 10.);
        let dx = 41. + size.x / 2.;
        let dy = 41. + size.y / 2.;
        let offset = match side.direction() {
            Side::Left => vec2(dx, 0.),
            Side::Right => vec2(-dx, 0.),
            Side::Top => vec2(0., dy),
            _ => vec2(0., -dy),
        };
        let rect = Rect::from_center_size(c + offset, size);
        p.rect_filled(
            rect,
            14,
            crate::v2::glass_color(ui.ctx(), 235).gamma_multiply(alpha),
        );
        p.galley(rect.min + vec2(9., 5.), galley, ink);
    }
    let global = side == Side::Crop && label.contains("Whole image");
    if global {
        // The outer frame distinguishes whole-image crop from local sliders.
        p.circle_stroke(c, radius - 4., Stroke::new(1., ink.gamma_multiply(0.65)));
    }
    if mode == Mode::Import && side == Side::Bottom {
        p.add(Shape::line(
            vec![
                c + vec2(-8., 0.) * scale,
                c + vec2(-2., 6.) * scale,
                c + vec2(9., -6.) * scale,
            ],
            Stroke::new(2. * scale, ink),
        ));
    } else {
        icon(p, c, side, mode == Mode::Photo, ink, scale);
    }
}

fn icon(p: &egui::Painter, c: Pos2, side: Side, photo: bool, ink: Color32, scale: f32) {
    let s = Stroke::new(1.8 * scale, ink);
    let at = |x, y| c + vec2(x, y) * (1.15 * scale);
    let line = |a, b| p.line_segment([a, b], s);
    let box_at = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_center_size(at(x, y), vec2(w, h) * scale),
            2,
            s,
            StrokeKind::Middle,
        )
    };
    match (side, photo) {
        (Side::Left, false) => {
            for x in [-5., 5.] {
                for y in [-5., 5.] {
                    box_at(x, y, 6.5, 6.5);
                }
            }
        }
        (Side::Left, true) => {
            box_at(0., -2., 16., 12.);
            p.add(Shape::line(
                vec![
                    at(-7., 2.),
                    at(-3., -2.),
                    at(1., 1.),
                    at(4., -1.),
                    at(7., 2.),
                ],
                s,
            ));
            line(at(-6., 7.), at(6., 7.));
        }
        (Side::Masks, _) => {
            p.circle_stroke(c, 9.5 * scale, s);
            line(at(0., -8.), at(0., 8.));
            line(at(3., -7.), at(3., 7.));
            line(at(6., -5.), at(6., 5.));
        }
        (Side::Versions, _) => {
            let arc = (0..=26).map(|i| c + Vec2::angled(-3.05 + i as f32 * 0.21) * (9.5 * scale));
            p.add(Shape::line(arc.collect(), s));
            p.add(Shape::line(
                vec![at(-9., -6.), at(-8., 0.), at(-3., -1.)],
                s,
            ));
            p.add(Shape::line(vec![at(0., -4.), c, at(3., 2.)], s));
        }
        (Side::Crop, _) => {
            p.add(Shape::line(vec![at(-5., -9.), at(-5., 5.), at(9., 5.)], s));
            p.add(Shape::line(vec![at(-9., -5.), at(5., -5.), at(5., 9.)], s));
        }
        (Side::Detail, _) => {
            p.add(Shape::closed_line(
                vec![at(0., -9.), at(9., 7.), at(-9., 7.)],
                s,
            ));
            line(at(0., -8.), at(0., 7.));
            line(at(0., 2.), at(3.5, -1.5));
            line(at(0., 7.), at(5.5, 1.5));
        }
        (Side::Undo | Side::Redo, _) => {
            let dir = if side == Side::Undo { 1. } else { -1. };
            let point = |x: f32, y| at(x * dir, y);
            p.add(Shape::line(
                vec![point(-3., -8.), point(-9., -2.), point(-3., 4.)],
                s,
            ));
            let mut path = vec![point(-9., -2.)];
            for i in 0..=10 {
                let angle = (i as f32 / 10. - 1.) * std::f32::consts::FRAC_PI_2;
                path.push(point(2. + 6. * angle.cos(), 4. + 6. * angle.sin()));
            }
            path.push(point(8., 7.));
            p.add(Shape::line(path, s));
        }
        (Side::Add, _) => {
            line(at(-7., 0.), at(7., 0.));
            line(at(0., -7.), at(0., 7.));
        }
        (Side::Next, false) => {
            let red = Stroke::new(
                1.8 * scale,
                Color32::from_rgb(245, 101, 95).gamma_multiply(ink.a() as f32 / 255.),
            );
            p.line_segment([at(-8., -6.), at(8., -6.)], red);
            p.line_segment([at(-3., -9.), at(3., -9.)], red);
            p.add(Shape::line(
                vec![at(-6., -4.), at(-5., 8.), at(5., 8.), at(6., -4.)],
                red,
            ));
        }
        (Side::Previous | Side::Next, _) => {
            let x = if side == Side::Previous { 3.5 } else { -3.5 };
            p.add(Shape::line(vec![at(x, -7.), at(-x, 0.), at(x, 7.)], s));
        }
        (Side::Top, true) => {
            for (x, h) in [(-8., 5.), (-4., 12.), (0., 8.), (4., 16.), (8., 6.)] {
                line(at(x, 7.), at(x, 7. - h));
            }
        }
        (Side::Top, false) => {
            p.add(Shape::closed_line(
                vec![
                    at(-9., -7.),
                    at(9., -7.),
                    at(2., 1.),
                    at(2., 7.),
                    at(-2., 9.),
                    at(-2., 1.),
                ],
                s,
            ));
        }
        (Side::Right, _) => {
            for (x, y) in [(3., -6.), (-4., 0.), (2., 6.)] {
                line(at(-9., y), at(x - 2., y));
                line(at(x + 2., y), at(9., y));
                p.circle_stroke(at(x, y), 2. * scale, s);
            }
        }
        (Side::Bottom, true) => {
            let points = (0..10)
                .map(|i| {
                    c + Vec2::angled(std::f32::consts::PI * (i as f32 / 5. - 0.5))
                        * scale
                        * if i % 2 == 0 { 10. } else { 5. }
                })
                .collect();
            p.add(Shape::closed_line(points, s));
        }
        (Side::Bottom, false) => {
            p.add(Shape::closed_line(
                vec![at(-5., -8.), at(8., 0.), at(-5., 8.)],
                s,
            ));
        }
    }
}

#[test]
fn lens_magnet_is_local_and_respects_reduced_motion() {
    assert_eq!(magnet(Vec2::ZERO, true), (Vec2::ZERO, 1.23));
    let near = vec2(32., 0.);
    let (shift, scale) = magnet(near, true);
    assert!((0.0..4.0).contains(&shift.x));
    assert_eq!(shift.y, 0.);
    assert!(scale > magnet(vec2(64., 0.), true).1 && scale < 1.23);
    assert_eq!(magnet(vec2(120., 0.), true), (Vec2::ZERO, 1.));
    assert_eq!(magnet(near, false), (Vec2::ZERO, 1.));
}
