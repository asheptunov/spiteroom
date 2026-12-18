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

pub(super) fn lens(
    ui: &Ui,
    c: Pos2,
    side: Side,
    photo: bool,
    alpha: f32,
    focus: bool,
    label: &str,
) {
    let pointer = ui
        .ctx()
        .pointer_hover_pos()
        .unwrap_or(c + vec2(-270., -280.));
    let strength = if focus {
        1.
    } else {
        falloff(c.distance(pointer), 270.)
    };
    let light = (pointer - c + vec2(-6., -16.)).normalized();
    let p = ui.painter();
    let intensity = alpha * (0.42 + 0.58 * strength);
    let white = |a| Color32::from_white_alpha(a).gamma_multiply(intensity);
    let ink = Color32::from_gray(if crate::v2::light(ui.ctx()) { 35 } else { 245 })
        .gamma_multiply(alpha * (0.62 + 0.38 * strength));
    let radius = 24.5 + 1.5 * strength;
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
        26,
        intensity,
    ) {
        p.add(bg);
        p.circle_filled(
            c,
            radius,
            crate::v2::glass_color(ui.ctx(), 154).gamma_multiply(alpha),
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
        p.text(
            c + vec2(0., 29.),
            egui::Align2::CENTER_TOP,
            label,
            egui::FontId::proportional(14.),
            ink,
        );
    }
    icon(p, c, side, photo, ink, label);
}

fn icon(p: &egui::Painter, c: Pos2, side: Side, photo: bool, ink: Color32, label: &str) {
    let s = Stroke::new(1.8, ink);
    let at = |x, y| c + vec2(x, y) * 1.15;
    let line = |a, b| p.line_segment([a, b], s);
    let box_at = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_center_size(at(x, y), vec2(w, h)),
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
            if label != "Masks" {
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
            }
            line(at(-6., 7.), at(6., 7.));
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
                p.circle_stroke(at(x, y), 2., s);
            }
        }
        (Side::Bottom, true) => {
            let points = (0..10)
                .map(|i| {
                    c + Vec2::angled(std::f32::consts::PI * (i as f32 / 5. - 0.5))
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
