use egui::{Painter, Pos2, Shape, Stroke, Vec2};

pub(super) fn settings(painter: &Painter, center: Pos2, scale: f32, stroke: Stroke) {
    let teeth = (0..32)
        .map(|n| {
            let angle = (n as f32 - 0.5) * std::f32::consts::TAU / 32.;
            let radius = if n % 4 < 2 { 8. } else { 6.2 };
            center + Vec2::angled(angle) * (radius * scale)
        })
        .collect();
    painter.add(Shape::closed_line(teeth, stroke));
    painter.circle_stroke(center, 2.6 * scale, stroke);
}
