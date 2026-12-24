//! Use the same stroke for both axes and the lock on every platform.
use egui::{vec2, Rect, Response, Shape, Stroke, StrokeKind, Ui, Vec2};

pub(super) fn control(ui: &mut Ui, label: &str, lock: Option<bool>) -> Response {
    // Round in New UI, and the size of the buttons beside it in Classic UI.
    let gallery = crate::v2::enabled(ui.ctx());
    let (size, scale) = if gallery {
        (Vec2::splat(32.), 1.)
    } else {
        (vec2(24., ui.spacing().interact_size.y), 0.7)
    };
    let vec2 = |x: f32, y: f32| vec2(x, y) * scale;
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label));
    let visuals = ui.style().interact_selectable(&r, lock == Some(true));
    let p = ui.painter();
    let stroke = Stroke::new(if gallery { 1.65 } else { 1.3 }, visuals.text_color());
    p.rect(
        rect,
        if gallery {
            16.into()
        } else {
            visuals.corner_radius
        },
        visuals.weak_bg_fill,
        visuals.bg_stroke,
        StrokeKind::Inside,
    );
    let c = rect.center();
    if let Some(locked) = lock {
        p.rect_stroke(
            Rect::from_center_size(c + vec2(0., 3.), vec2(13., 9.)),
            2,
            stroke,
            StrokeKind::Middle,
        );
        let shift = if locked { 0. } else { 5. };
        let mut arc: Vec<_> = (0..=12)
            .map(|i| {
                c + vec2(shift, -4.)
                    + Vec2::angled(std::f32::consts::PI * (1. + i as f32 / 12.)) * (4. * scale)
            })
            .collect();
        arc.insert(0, c + vec2(shift - 4., -1.));
        if locked {
            arc.push(c + vec2(4., -1.));
        }
        p.add(Shape::line(arc, stroke));
    } else {
        let point = |x: f32, y: f32| {
            c + if label == "Mirror vertically" {
                vec2(y, x)
            } else {
                vec2(x, y)
            }
        };
        p.line_segment([point(-8., 0.), point(8., 0.)], stroke);
        for s in [-1., 1.] {
            p.add(Shape::line(
                vec![point(s * 4., -4.), point(s * 8., 0.), point(s * 4., 4.)],
                stroke,
            ));
        }
    }
    r.on_hover_text(label)
}
