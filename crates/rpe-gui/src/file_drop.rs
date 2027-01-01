//! Shared OS file drag-and-drop reading and drop-target overlay.

use std::path::PathBuf;

use egui::text::LayoutJob;
use egui::{
    Align, Color32, Context, FontId, Id, LayerId, Order, Painter, Rect, Shape, Stroke, StrokeKind,
    TextFormat,
};

use crate::v2;

pub(crate) struct FileDrop {
    pub paths: Vec<PathBuf>,
}

/// Read the current frame's OS-hovered and OS-dropped file paths.
pub(crate) fn read(ctx: &Context) -> FileDrop {
    ctx.input(|i| FileDrop {
        paths: i
            .raw
            .dropped_files
            .iter()
            .filter_map(|file| file.path.clone())
            .collect(),
    })
}

/// Paint the translucent drop-target scrim over `rect`.
pub(crate) fn paint_overlay(ctx: &Context, id: Id, rect: Rect, rounding: u8, message: &str) {
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, id));
    let radius = v2::rounding(ctx, rounding);
    painter.rect_filled(rect, radius, Color32::from_black_alpha(86));
    dashed_rect(
        &painter,
        rect.shrink(1.),
        f32::from(radius.nw),
        Stroke::new(
            2.,
            if v2::light(ctx) {
                Color32::BLACK
            } else {
                Color32::WHITE
            },
        ),
    );
    let mut job = LayoutJob::single_section(
        message.to_owned(),
        TextFormat::simple(FontId::proportional(19.), Color32::WHITE),
    );
    job.halign = Align::Center;
    job.wrap.max_width = (rect.width() - 32.).max(80.);
    let galley = painter.layout_job(job);
    let pos = egui::pos2(rect.center().x, rect.center().y - galley.size().y / 2.);
    let label = Rect::from_min_size(
        egui::pos2(pos.x - galley.size().x / 2., pos.y),
        galley.size(),
    );
    painter.rect_filled(
        label.expand2(egui::vec2(8., 4.)),
        radius,
        Color32::from_black_alpha(225),
    );
    painter.galley(pos, galley, Color32::WHITE);
}

/// Paint a rounded dashed outline around a drop-zone box.
fn dashed_rect(painter: &Painter, rect: Rect, radius: f32, stroke: Stroke) {
    let r = radius
        .min(rect.width() / 2.)
        .min(rect.height() / 2.)
        .max(0.);
    let mut pts = Vec::with_capacity(33);
    let corners = [
        (
            egui::pos2(rect.right() - r, rect.top() + r),
            -std::f32::consts::FRAC_PI_2,
        ),
        (egui::pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (
            egui::pos2(rect.left() + r, rect.bottom() - r),
            std::f32::consts::FRAC_PI_2,
        ),
        (
            egui::pos2(rect.left() + r, rect.top() + r),
            std::f32::consts::PI,
        ),
    ];
    for (center, start) in corners {
        for step in 0..=6 {
            let angle = start + (step as f32 / 6.0) * std::f32::consts::FRAC_PI_2;
            pts.push(center + egui::vec2(angle.cos(), angle.sin()) * r);
        }
    }
    if let Some(&first) = pts.first() {
        pts.push(first);
    }
    painter.extend(Shape::dashed_line(&pts, stroke, 2., 4.));
}

// Keep the keyboard outline on the same region as the drop affordance.
pub(crate) fn paint_focus(ui: &egui::Ui, rect: Rect, radius: egui::CornerRadius) {
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(2., crate::v2_focus::ring_color(ui.ctx())),
        StrokeKind::Inside,
    );
}

pub(crate) fn import_hover(ctx: &Context) -> bool {
    // Native drag metadata may omit the type, including for folders. The
    // scanner validates these drops after release without blocking the UI.
    ctx.input(|input| {
        input.raw.hovered_files.iter().any(|file| {
            file.mime.is_empty()
                || file.mime == "inode/directory"
                || file.path.as_deref().is_some_and(rpe_core::is_supported)
        })
    })
}

pub(crate) fn image_hover(ctx: &Context) -> bool {
    ctx.input(|input| {
        input.raw.hovered_files.iter().any(|file| {
            file.path.as_deref().map_or_else(
                || file.mime.is_empty() || matches!(file.mime.as_str(), "image/jpeg" | "image/png"),
                |path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| {
                            ["jpeg", "jpg", "png"]
                                .iter()
                                .any(|format| ext.eq_ignore_ascii_case(format))
                        })
                },
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_drag_preview_only_accepts_compatible_or_unknown_types() {
        for (path, mime, expected) in [
            (None, None, false),
            (None, Some(""), true),
            (None, Some("image/png"), true),
            (None, Some("text/plain"), false),
            (Some("sample.JPG"), Some(""), true),
            (Some("sample.txt"), Some(""), false),
        ] {
            let input = egui::RawInput {
                hovered_files: mime
                    .into_iter()
                    .map(|mime| egui::HoveredFile {
                        path: path.map(PathBuf::from),
                        mime: mime.into(),
                    })
                    .collect(),
                ..Default::default()
            };
            let _ = Context::default().run_ui(input, |ui| {
                assert_eq!(image_hover(ui.ctx()), expected);
            });
        }
    }
}
