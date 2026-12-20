//! Shared soft shadow around the stationary print and its rotated crop preview.
use egui::{vec2, Color32, Mesh, Pos2, Rect, Ui, Vec2};

pub(super) fn paint(ui: &Ui, rect: Rect, angle: f32, pivot: Pos2) {
    if !rect.is_positive() || (angle == 0. && rect.contains_rect(ui.clip_rect())) {
        return;
    }
    let ctx = ui.ctx();
    let amount = crate::v2::lenses::options(ctx).image_motion;
    let mut skew = vec2(0., 0.18);
    if amount > 0 && crate::v2::motion(ctx) {
        let bounds = ctx.content_rect();
        let dir = ctx.pointer_hover_pos().map_or(Vec2::ZERO, |p| {
            (bounds.center() - p) / bounds.size().max(Vec2::splat(1.))
        });
        let animate =
            |axis, v| ctx.animate_value_with_time(egui::Id::new(("shadow offset", axis)), v, 0.16);
        let drift = vec2(animate(0, dir.x), animate(1, dir.y));
        skew += drift * (amount as f32 * 0.014);
    }
    // Limit displacement to keep each ring outside the previous one.
    let mesh = falloff(
        rect,
        angle,
        pivot,
        skew / (skew.length() / 0.84).max(1.),
        crate::v2::light(ctx),
    );
    ui.painter().add(egui::Shape::mesh(mesh));
}

fn falloff(rect: Rect, angle: f32, pivot: Pos2, skew: Vec2, light: bool) -> Mesh {
    use std::f32::consts::FRAC_PI_2;
    let mut mesh = Mesh::default();
    let rot = egui::emath::Rot2::from_angle(angle);
    let corners = [
        rect.right_bottom(),
        rect.left_bottom(),
        rect.left_top(),
        rect.right_top(),
    ];
    const STEPS: u32 = 8;
    const COUNT: u32 = 4 * (STEPS + 1);
    // Circular arcs around each corner avoid the diagonal spikes produced
    // by expanding square corners. All displacement vanishes at contact.
    let mut rim = Vec::with_capacity(COUNT as usize);
    for (i, p) in corners.into_iter().enumerate() {
        let base = pivot + rot * (p - pivot);
        for j in 0..=STEPS {
            let normal = Vec2::angled(angle + (i as f32 + j as f32 / STEPS as f32) * FRAC_PI_2);
            rim.push((base, normal + skew));
        }
    }
    for (d, a) in [
        (0., 154),
        (1., 127),
        (3., 91),
        (6., 62),
        (10., 40),
        (15., 24),
        (22., 11),
        (30., 4),
        (40., 0),
    ] {
        let start = mesh.vertices.len() as u32;
        let color = Color32::from_black_alpha(if light { (a as f32 * 0.55) as u8 } else { a });
        for &(base, dir) in &rim {
            mesh.colored_vertex(base + dir * d, color);
        }
        if start > 0 {
            for i in 0..COUNT {
                let a = start + i;
                let b = start + (i + 1) % COUNT;
                mesh.indices
                    .extend([a - COUNT, b - COUNT, a, a, b - COUNT, b]);
            }
        }
    }
    mesh
}

#[test]
fn rotation_and_motion_keep_shadow_attached() {
    let r = Rect::from_min_size(Pos2::ZERO, vec2(180., 120.));
    let angle = 0.55;
    let a = falloff(r, angle, r.center(), Vec2::ZERO, false);
    let b = falloff(r, angle, r.center(), vec2(0.35, 0.15), false);
    assert_eq!(a.vertices[0].pos, b.vertices[0].pos);
    assert_ne!(
        a.vertices.last().unwrap().pos,
        b.vertices.last().unwrap().pos
    );
    let corner = a.vertices[0].pos;
    for vertex in a.vertices.iter().rev().skip(27).take(9) {
        assert!((vertex.pos.distance(corner) - 40.).abs() < 0.01);
    }
}
