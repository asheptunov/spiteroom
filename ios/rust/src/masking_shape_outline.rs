//! Draw analytic boundaries in the component's anchored frame.
use super::*;
use eframe::egui::{Color32, Pos2, Rect, Stroke};

pub(super) fn outline(
    geometry: &MaskGeometry,
    map: impl Fn([f32; 2]) -> Pos2,
    ui: &egui::Ui,
    area: Rect,
) {
    let painter = ui.painter().with_clip_rect(area);
    let stroke = Stroke::new(1., Color32::WHITE);
    match *geometry {
        MaskGeometry::Radial {
            center,
            radius,
            angle,
            feather,
        } => {
            let (s, c) = angle.to_radians().sin_cos();
            for (index, factor) in [1., 1. - feather].into_iter().enumerate() {
                if factor <= 0. || (index == 1 && feather == 0.) {
                    continue;
                }
                let points = (0..=64)
                    .map(|i| {
                        let (sin, cos) = (i as f32 * std::f32::consts::TAU / 64.).sin_cos();
                        let x = radius[0] * cos * factor;
                        let y = radius[1] * sin * factor;
                        map([center[0] + c * x - s * y, center[1] + s * x + c * y])
                    })
                    .collect();
                painter.add(egui::Shape::line(points, stroke));
            }
        }
        MaskGeometry::Rect { min, max, feather } => {
            for inset in [0., feather * 0.5] {
                if inset == 0. && feather == 0. {
                    let points = [min, [max[0], min[1]], max, [min[0], max[1]], min].map(&map);
                    painter.add(egui::Shape::line(points.to_vec(), stroke));
                    break;
                }
                let dx = (max[0] - min[0]) * inset;
                let dy = (max[1] - min[1]) * inset;
                let a = [min[0] + dx, min[1] + dy];
                let b = [max[0] - dx, max[1] - dy];
                let points = [a, [b[0], a[1]], b, [a[0], b[1]], a].map(&map);
                painter.add(egui::Shape::line(points.to_vec(), stroke));
            }
        }
        MaskGeometry::Linear { start, end } => {
            // The shared engine defines the ramp normal in normalized frame space.
            let d = [end[0] - start[0], end[1] - start[1]];
            let length = d[0].hypot(d[1]).max(0.0001);
            let v = [-d[1] / length * 3., d[0] / length * 3.];
            for p in [start, end] {
                painter.line_segment(
                    [
                        map([p[0] - v[0], p[1] - v[1]]),
                        map([p[0] + v[0], p[1] + v[1]]),
                    ],
                    stroke,
                );
            }
        }
        _ => {}
    }
}
