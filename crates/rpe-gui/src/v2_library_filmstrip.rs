//! The strip of photos along the bottom of the editor.
use super::*;
use egui::{vec2, Align2, Color32, FontId, Rect};
use tiles::tile;

/// Height of the only line below a photo in the strip.
pub(super) const NAME: f32 = 23.;

/// One line, with the marks a photo has at its right end.
pub(super) fn caption(
    ui: &egui::Ui,
    rect: Rect,
    title: &str,
    (rating, flag, label): (u8, Flag, ColorLabel),
) {
    let paint = ui.painter_at(rect);
    let font = FontId::proportional(13.);
    let gray = |v: u8| {
        Color32::from_gray(if crate::v2::light(ui.ctx()) {
            255 - v
        } else {
            v
        })
    };
    let y = rect.bottom() - NAME * 0.5;
    let mut right = rect.right() - 7.;
    if label != ColorLabel::None {
        let radius = if crate::v2::colorblind(ui.ctx()) {
            8.
        } else {
            4.
        };
        let at = egui::pos2(right - radius, y);
        crate::thumb_names::label_dot(ui, &paint, at, label);
        right -= 2. * radius + 4.;
    }
    let mut marks = flag_glyph(flag).trim().to_owned();
    if rating > 0 {
        marks.push_str(&format!("{rating}★"));
    }
    if !marks.is_empty() {
        let at = egui::pos2(right, y);
        let drawn = paint.text(at, Align2::RIGHT_CENTER, marks, font.clone(), gray(187));
        right = drawn.left() - 4.;
    }
    let left = rect.left() + 7.;
    let mut job = egui::text::LayoutJob::simple_singleline(title.to_owned(), font, gray(236));
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(1.));
    let name = paint.layout_job(job);
    let at = egui::pos2(left, y - name.size().y * 0.5);
    paint.galley(at, name, Color32::WHITE);
}

pub(crate) fn filmstrip(app: &mut RpeApp, ui: &mut egui::Ui) {
    sweep::begin(app, ui);
    app.thumbs.pump(ui.ctx());
    let ids = app.review.order(app);
    app.review.grid.strip_pass = Some(ui.ctx().cumulative_pass_nr());
    let mut scroll = sweep::scroll_across(ui).id_salt("v2-nearby");
    // Leave the scroll bar its own line below the names.
    let h = (ui.available_height() - 9.).max(60.);
    let cell = vec2((h - NAME - 4.) * 1.5 + 8., h);
    let gap = ui.spacing().item_spacing.x;
    let step = cell.x + gap;
    let width = ui.available_width();
    let active = app.session.cursor().or(app.session.active_id());
    let anchor = ui.id().with("strip-active");
    app.review.grid.page = (width / step).floor().max(1.) as usize;
    if app.review.sweep.is_none() && ui.data(|d| d.get_temp::<AssetId>(anchor)) != active {
        if let Some((index, &id)) = ids.iter().enumerate().find(|(_, id)| Some(**id) == active) {
            let center = index as f32 * step + cell.x * 0.5;
            scroll = scroll.horizontal_scroll_offset((center - width * 0.5).max(0.));
            ui.data_mut(|d| d.insert_temp(anchor, id));
        }
    }
    scroll.show_viewport(ui, |ui, viewport| {
        let origin = ui.max_rect().min;
        ui.set_min_size(vec2((ids.len() as f32 * step - gap).max(0.), h));
        let start = (viewport.left() / step).floor().max(0.) as usize;
        let end = ((viewport.right() / step).ceil().max(0.) as usize).min(ids.len());
        for (i, &id) in ids.iter().enumerate().take(end).skip(start) {
            let rect = Rect::from_min_size(origin + vec2(i as f32 * step, 0.), cell);
            let place = egui::UiBuilder::new().id_salt(id).max_rect(rect);
            ui.scope_builder(place, |ui| {
                let key = egui::Id::new(("strip tile", id));
                let response = tile(app, ui, id, cell, (key, None));
                cursor::sync_focus(app, ui, &response, id);
                if sweep::activate(
                    app,
                    ui,
                    &response,
                    sweep::Entry::Photo(id),
                    sweep::Items::Strip(&ids),
                ) {
                    // A click leaves Space and the arrows to the photo.
                    response.surrender_focus();
                    crate::cull_toast::action(ui.ctx(), || "Switch photo".into());
                    cursor::clicked(app, ui, id, &ids, false);
                }
            });
        }
    });
    // For the nearest survivor if a photo is removed while one is open.
    app.review.grid.shown = vec![(String::new(), ids)];
}
