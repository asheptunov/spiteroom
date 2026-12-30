//! Shared OS file drag-and-drop reading and drop-target overlay.

use std::path::PathBuf;

use egui::text::LayoutJob;
use egui::{
    Align, Color32, Context, FontId, Id, LayerId, Order, Painter, Rect, Shape, Stroke, StrokeKind,
    TextFormat,
};

use crate::v2;

pub(crate) struct FileDrop {
    pub hovering: bool,
    pub paths: Vec<PathBuf>,
}

/// Read the current frame's OS-hovered and OS-dropped file paths.
pub(crate) fn read(ctx: &Context) -> FileDrop {
    ctx.input(|i| FileDrop {
        hovering: !i.raw.hovered_files.is_empty(),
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
    painter.rect_filled(rect, radius, Color32::from_black_alpha(174));
    painter.rect_stroke(rect, radius, (2., Color32::WHITE), StrokeKind::Inside);
    let mut job = LayoutJob::single_section(
        message.to_owned(),
        TextFormat::simple(FontId::proportional(19.), Color32::WHITE),
    );
    job.halign = Align::Center;
    job.wrap.max_width = (rect.width() - 32.).max(80.);
    let galley = painter.layout_job(job);
    let pos = egui::pos2(rect.center().x, rect.center().y - galley.size().y / 2.);
    painter.galley(pos, galley, Color32::WHITE);
}

/// Paint a rounded dashed outline around a drop-zone box.
pub(crate) fn dashed_rect(painter: &Painter, rect: Rect, radius: f32, stroke: Stroke) {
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
    painter.extend(Shape::dashed_line(&pts, stroke, 6., 4.));
}
