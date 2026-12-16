//! Lay out only rows intersecting the matte, even when grouping by tag.
use super::*;
use egui::{vec2, Align2, Color32, FontId, Rect, ScrollArea, Stroke, StrokeKind};

pub(super) struct Collection {
    pub(super) filter: ImportFilter,
    cover: AssetId,
    name: String,
    count: usize,
}

pub(super) fn collections(visible: &[&Asset], imports: &[ImportInfo]) -> Vec<Collection> {
    let mut positions = std::collections::HashMap::new();
    let names: std::collections::HashMap<_, _> = imports.iter().map(|i| (i.id, i)).collect();
    let mut groups: Vec<Collection> = Vec::new();
    for a in visible {
        let i = *positions.entry(a.import_id).or_insert_with(|| {
            let filter = a
                .import_id
                .map_or(ImportFilter::Untracked, ImportFilter::Known);
            let name = a
                .import_id
                .and_then(|id| names.get(&id))
                .map(|info| import_name(info))
                .unwrap_or_else(|| "Earlier photos".into());
            groups.push(Collection {
                filter,
                cover: a.id,
                name,
                count: 0,
            });
            groups.len() - 1
        });
        groups[i].count += 1;
    }
    groups
}

fn size(ui: &egui::Ui) -> (usize, egui::Vec2) {
    let width = (ui.available_width() - 12.).max(1.);
    let cols = (width / 194.).floor().max(1.) as usize;
    let cell = (width - ui.spacing().item_spacing.x * (cols - 1) as f32) / cols as f32;
    (cols, vec2(cell, cell * 0.68 + 48.))
}

pub(super) fn overviews(app: &mut RpeApp, ui: &mut egui::Ui, groups: &[Collection]) {
    let (cols, cell) = size(ui);
    ScrollArea::vertical().id_salt("v2-imports").show_rows(
        ui,
        cell.y,
        groups.len().div_ceil(cols),
        |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    for group in groups.iter().skip(row * cols).take(cols) {
                        let subtitle = format!("{} photos", group.count);
                        if tile(app, ui, group.cover, cell, Some((&group.name, &subtitle)))
                            .clicked()
                        {
                            app.set_library_filter(Some(LibraryFilter::Import(group.filter)));
                        }
                    }
                });
            }
        },
    );
}

enum Row<'a> {
    Header(&'a str, usize),
    Tiles(&'a [AssetId]),
}

pub(super) fn gallery(app: &mut RpeApp, ui: &mut egui::Ui, sections: &[(String, Vec<AssetId>)]) {
    let (cols, cell) = size(ui);
    let mut rows = Vec::new();
    let mut offsets = Vec::new();
    let gap = ui.spacing().item_spacing.y;
    let mut y = 0.;
    for (key, ids) in sections {
        if app.browse.grouping().0.is_some() {
            offsets.push(y);
            rows.push(Row::Header(key, ids.len()));
            y += 40. + gap;
            if app.browse.is_collapsed(key) {
                continue;
            }
        }
        for chunk in ids.chunks(cols) {
            offsets.push(y);
            rows.push(Row::Tiles(chunk));
            y += cell.y + gap;
        }
    }
    offsets.push(y);
    ScrollArea::vertical()
        .id_salt("v2-gallery")
        .show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            ui.set_min_height(y);
            let start = offsets
                .partition_point(|&at| at <= viewport.top())
                .saturating_sub(1);
            let end = offsets
                .partition_point(|&at| at < viewport.bottom())
                .min(rows.len());
            for i in start..end {
                let rect = Rect::from_min_size(
                    origin + vec2(0., offsets[i]),
                    vec2(ui.available_width(), offsets[i + 1] - offsets[i] - gap),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(i)
                        .max_rect(rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| match rows[i] {
                        Row::Header(key, count) => {
                            let caret = if app.browse.is_collapsed(key) {
                                "▶"
                            } else {
                                "▼"
                            };
                            if ui
                                .selectable_label(
                                    false,
                                    format!("{caret}    {key}     ·     {count}"),
                                )
                                .clicked()
                            {
                                app.browse.toggle_collapsed(key);
                            }
                        }
                        Row::Tiles(ids) => {
                            for &id in ids {
                                let response = tile(app, ui, id, cell, None);
                                if response.clicked() || response.double_clicked() {
                                    app.on_thumb_click(
                                        ui,
                                        id,
                                        &dedup_section_order(sections),
                                        response.double_clicked(),
                                    );
                                }
                            }
                        }
                    },
                );
            }
        });
}

fn tile(
    app: &mut RpeApp,
    ui: &mut egui::Ui,
    id: AssetId,
    size: egui::Vec2,
    collection: Option<(&str, &str)>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let Some(a) = app.asset(id) else {
        return response;
    };
    let name = a.display_name();
    let label = a.cull.label;
    let tint = thumb_tint(a.cull.flag);
    let edited = if a.is_edited() { "  ·  Edited" } else { "" };
    let version = version_count_indicator(a.versions.version_count).unwrap_or_default();
    let summary = format!(
        "{}  {}  {version}{edited}",
        stars(a.cull.rating),
        flag_glyph(a.cull.flag)
    );
    let (title, caption) = collection.unwrap_or((&name, &summary));
    let selected = collection.is_none() && app.session.is_selected(id);
    let key = ThumbKey::Asset(id, a.path.clone());
    let (tex, pending) = app.thumbs.lookup(key, true);
    let paint = ui.painter_at(rect);
    if selected || response.hovered() || response.has_focus() {
        paint.rect_filled(
            rect,
            8,
            Color32::from_white_alpha(if selected { 23 } else { 10 }),
        );
    }
    if selected || response.has_focus() {
        paint.rect_stroke(
            rect,
            8,
            Stroke::new(
                1.5,
                if response.has_focus() {
                    Color32::WHITE
                } else {
                    Color32::from_gray(160)
                },
            ),
            StrokeKind::Inside,
        );
    }
    let image = Rect::from_min_max(rect.min + vec2(7., 7.), rect.max - vec2(7., 44.));
    if let Some(tex) = tex {
        let fitted =
            Rect::from_center_size(image.center(), fit_size(tex.size_vec2(), image.size()));
        paint.image(
            tex.id(),
            fitted,
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            tint.unwrap_or(Color32::WHITE),
        );
    } else {
        paint.rect_filled(image, 4, Color32::from_black_alpha(33));
        paint.text(
            image.center(),
            Align2::CENTER_CENTER,
            if pending { "…" } else { "No preview" },
            FontId::proportional(12.),
            Color32::LIGHT_GRAY,
        );
    }
    let font = FontId::proportional(13.);
    let text = paint.layout(
        title.to_owned(),
        font,
        Color32::from_gray(224),
        f32::INFINITY,
    );
    let text = if text.size().x > size.x - 22. {
        paint.layout_no_wrap(
            truncate(title, ((size.x - 22.) / 9.) as usize),
            FontId::proportional(13.),
            Color32::from_gray(224),
        )
    } else {
        text
    };
    paint.galley(rect.left_bottom() + vec2(11., -40.), text, Color32::WHITE);
    paint.text(
        rect.left_bottom() + vec2(11., -6.),
        Align2::LEFT_BOTTOM,
        caption,
        FontId::proportional(12.),
        Color32::from_gray(173),
    );
    if collection.is_none() && label != ColorLabel::None {
        paint.circle_filled(rect.right_bottom() - vec2(16., 13.), 4., label_color(label));
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Button,
            ui.is_enabled(),
            selected,
            format!("{title} {caption}"),
        )
    });
    if collection.is_none() {
        response.context_menu(|ui| app.thumb_context_menu(ui, id));
    }
    response.on_hover_text(title)
}

pub(super) fn filmstrip(app: &mut RpeApp, ui: &mut egui::Ui) {
    app.thumbs.pump(ui.ctx());
    let ids = app.review.order(app);
    let mut scroll = ScrollArea::vertical()
        .id_salt("v2-nearby")
        .max_height(ui.available_height().min(610.));
    let h = 162.;
    let active = app.session.active_id();
    let anchor = ui.id().with("strip-active");
    if ui.data(|d| d.get_temp::<AssetId>(anchor)) != active {
        if let Some((index, &id)) = ids.iter().enumerate().find(|(_, id)| Some(**id) == active) {
            let center = (index as f32 + 0.5) * (h + ui.spacing().item_spacing.y);
            scroll = scroll
                .vertical_scroll_offset((center - ui.available_height().min(610.) * 0.5).max(0.));
            ui.data_mut(|d| d.insert_temp(anchor, id));
        }
    }
    scroll.show_rows(ui, h, ids.len(), |ui, range| {
        for &id in &ids[range] {
            let cell = vec2(ui.available_width().max(36.), h);
            if tile(app, ui, id, cell, None).clicked() {
                app.on_thumb_click(ui, id, &ids, false);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smoke_helpers::{app_with_photos, thumb_gate_harness};

    #[test]
    fn v2_gallery_requests_only_visible_rows() {
        let (app, _) = app_with_photos(300);
        let mut harness = thumb_gate_harness(app, Module::Library, grid);
        harness.step();
        assert!((1..=40).contains(&harness.state().thumbs.requested_keys()));
    }

    #[test]
    fn v2_filmstrip_tracks_the_current_photo_without_queueing_the_whole_library() {
        let (mut app, ids) = app_with_photos(300);
        app.session.select_single(ids[232]);
        let mut harness = thumb_gate_harness(app, Module::Develop, filmstrip);
        harness.step();
        let app = harness.state();
        assert!((1..=8).contains(&app.thumbs.requested_keys()));
        let key = ThumbKey::Asset(ids[232], app.asset(ids[232]).unwrap().path.clone());
        assert!(app.thumbs.is_requested(&key));
        harness.state_mut().session.select_single(ids[281]);
        harness.step();
        let app = harness.state();
        let next = ThumbKey::Asset(ids[281], app.asset(ids[281]).unwrap().path.clone());
        assert!(app.thumbs.is_requested(&next));
    }
}
