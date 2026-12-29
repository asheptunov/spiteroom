//! Shared OS file drag-and-drop reading and drop-target overlay.

use std::path::PathBuf;

use egui::text::LayoutJob;
use egui::{Align, Color32, Context, FontId, Id, LayerId, Order, Rect, StrokeKind, TextFormat};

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
