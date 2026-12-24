//! Lay out only rows intersecting the matte, even when grouping by tag.
use super::*;
use crate::edited_thumb::Tile;
use crate::thumbs::presence::GONE;
use egui::{vec2, Align2, Color32, FontId, Rect};

pub(super) struct Collection {
    pub(super) filter: albums::Key,
    pub(super) ids: Vec<AssetId>,
    pub(super) name: String,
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
                filter: albums::Key::Import(filter),
                ids: Vec::new(),
                name,
            });
            groups.len() - 1
        });
        groups[i].ids.push(a.id);
    }
    groups
}

fn size(ui: &egui::Ui) -> (usize, egui::Vec2) {
    let width = (ui.available_width() - 12.).max(1.);
    let cols = (width / grid_keys::size(ui.ctx(), false)).floor().max(1.) as usize;
    let cell = (width - ui.spacing().item_spacing.x * (cols - 1) as f32) / cols as f32;
    (cols, vec2(cell, cell * 0.68 + 62.))
}

pub(super) fn overviews(app: &mut RpeApp, ui: &mut egui::Ui, groups: &[Collection]) {
    let (cols, cell) = size(ui);
    let pad = padding(ui);
    let outer = ui.clip_rect();
    let stride = cell.y + ui.spacing().item_spacing.y;
    let rows = groups.len().div_ceil(cols);
    sweep::scroll(ui)
        .id_salt("v2-imports")
        .show_viewport(ui, |ui, viewport| {
            ui.set_min_height(pad * 2. + stride * rows as f32);
            let first = ((viewport.top() - pad) / stride).floor() as usize;
            let last = ((viewport.bottom() - pad) / stride).ceil() as usize;
            ui.add_space(pad + first as f32 * stride);
            for row in first..last.min(rows) {
                ui.horizontal(|ui| {
                    for group in groups.iter().skip(row * cols).take(cols) {
                        let subtitle = format!("{} photos", group.ids.len());
                        if group.ids.is_empty() {
                            let r = ui.add_sized(
                                cell,
                                egui::Button::new(format!("{}\nNo photos", group.name)),
                            );
                            if r.clicked() && select::opens(ui, &r, r.id.value() as i64, true) {
                                albums::open(app, group);
                            }
                            r.context_menu(|ui| {
                                if ui.button("Rename collection…").clicked() {
                                    app.review.add = Some(albums::Dialog::Name(
                                        Some(group.filter),
                                        group.name.clone(),
                                        vec![],
                                    ));
                                    ui.close();
                                }
                            });
                            continue;
                        }
                        let response = ui
                            .push_id(("collection", &group.name, group.ids[0]), |ui| {
                                let key = ui.id().with("collection tile");
                                tile(
                                    app,
                                    ui,
                                    group.ids[0],
                                    cell,
                                    (key, Some((&group.name, &subtitle))),
                                )
                            })
                            .inner;
                        select::collection(app, ui, groups, group, &response);
                    }
                });
            }
            super::fade_edges(ui, outer, pad, stride * rows as f32);
        });
}

pub(super) enum Row<'a> {
    Header(&'a str, usize),
    Tiles(&'a [AssetId]),
}

pub(super) fn gallery(app: &mut RpeApp, ui: &mut egui::Ui, sections: &[(String, Vec<AssetId>)]) {
    let (cols, cell) = size(ui);
    let mut rows = Vec::new();
    let mut offsets = Vec::new();
    let gap = ui.spacing().item_spacing.y;
    let pad = padding(ui);
    let outer = ui.clip_rect();
    let mut y = pad;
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
    app.review.grid.page = (ui.available_height() / (cell.y + gap)).floor().max(1.) as usize;
    let reveal = grid_keys::gallery(app, ui, &rows, cols);
    sweep::scroll(ui)
        .id_salt("v2-gallery")
        .show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            ui.set_min_height(y + pad);
            if let Some(idx) = reveal {
                ui.scroll_to_rect(
                    Rect::from_min_size(
                        origin + vec2(0., offsets[idx] - pad),
                        vec2(1., cell.y + 2. * pad),
                    ),
                    None,
                );
            }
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
                                "+"
                            } else {
                                "−"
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
                            // Named by photo, so keyboard focus stays with it
                            // as rows move. Only tag groups repeat a photo.
                            let row = i * usize::from(app.browse.grouping().0.is_some());
                            for &id in ids {
                                let key = egui::Id::new(("photo tile", row, id));
                                let response = tile(app, ui, id, cell, (key, None));
                                cursor::sync_focus(app, ui, &response, id);
                                if sweep::activate(
                                    app,
                                    ui,
                                    &response,
                                    id,
                                    sweep::Items::Gallery(sections),
                                ) {
                                    let open = select::opens(ui, &response, id, false);
                                    crate::cull_toast::action(ui.ctx(), || {
                                        if open { "Open photo" } else { "Select photo" }.into()
                                    });
                                    app.on_thumb_click(
                                        ui,
                                        id,
                                        &dedup_section_order(sections),
                                        open,
                                    );
                                    // Focus follows the click, as it does the keys.
                                    app.review.grid.focus = Some(response.id);
                                    response.request_focus();
                                }
                            }
                        }
                    },
                );
            }
            super::fade_edges(ui, outer, pad, y - pad);
        });
}

fn tile(
    app: &mut RpeApp,
    ui: &mut egui::Ui,
    id: AssetId,
    size: egui::Vec2,
    (key, collection): (egui::Id, Option<(&str, &str)>),
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let response = ui.interact(rect, key, egui::Sense::click());
    let Some(a) = app.asset(id) else {
        return response;
    };
    let name = a.display_name();
    let label = a.cull.label;
    let (rating, flag) = (a.cull.rating, a.cull.flag);
    let tint = thumb_tint(a.cull.flag);
    let (edited, versions) = (a.is_edited(), a.versions.version_count);
    let edited_mark = if edited { "  ·  Edited" } else { "" };
    let version = version_count_indicator(a.versions.version_count).unwrap_or_default();
    let summary = format!(
        "{}  {}  {version}{edited_mark}",
        stars(a.cull.rating),
        flag_glyph(a.cull.flag)
    );
    let (title, caption) = collection.unwrap_or((&name, &summary));
    let selected = app.session.is_selected(id);
    let (title, caption) = (title.to_owned(), caption.to_owned());
    let (tex, missing) = match crate::edited_thumb::tile(ui, app, id, true) {
        Tile::Image(tex) => (Some(tex), None),
        Tile::Loading => (None, Some("…")),
        Tile::Unavailable { edited: true } => (None, Some(crate::edited_thumb::UNAVAILABLE)),
        Tile::Unavailable { edited: false } => (None, Some("No preview")),
    };
    let gone = crate::edited_thumb::gone(ui, app, id, true);
    let missing = missing.map(|text| if gone { GONE } else { text });
    let unavailable = missing == Some(crate::edited_thumb::UNAVAILABLE);
    let paint = ui.painter_at(rect);
    let light = crate::v2::light(ui.ctx());
    let animate = crate::v2::motion(ui.ctx());
    let key = ui.id().with(("tile", id));
    let blend = |name: &str, on: bool| {
        if animate {
            ui.ctx().animate_bool_with_time(key.with(name), on, 0.14)
        } else {
            f32::from(on)
        }
    };
    let hover = blend("hover", response.hovered());
    let selection = blend("selected", selected);
    // Collections have no cursor of their own, only keyboard focus.
    let at_cursor = collection.is_none() && app.session.cursor() == Some(id);
    cursor::marks(
        ui,
        rect,
        selection,
        hover,
        at_cursor || response.has_focus(),
    );

    let image = Rect::from_min_max(rect.min + vec2(7., 7.), rect.max - vec2(7., 57.));
    if let Some(tex) = tex {
        let fitted = Rect::from_center_size(
            image.center(),
            fit_size(tex.size_vec2(), image.size()) * (1. + hover * 0.025 - selection * 0.016),
        );
        if app.session.module() == Module::Library {
            v2_glass::tile(ui, tex.id(), fitted);
        }
        paint.image(
            tex.id(),
            fitted,
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            tint.unwrap_or(Color32::WHITE),
        );
        if gone {
            crate::thumbs::presence::badge(ui, fitted);
        }
    } else {
        paint.rect_filled(image, 4, Color32::from_black_alpha(33));
        paint.text(
            image.center(),
            Align2::CENTER_CENTER,
            missing.unwrap_or_default(),
            FontId::proportional(14.),
            if light {
                Color32::DARK_GRAY
            } else {
                Color32::LIGHT_GRAY
            },
        );
    }
    for (line, font_size, offset, color, reserve) in
        [(&title, 16., 52., 236, 22.), (&caption, 14., 28., 187, 34.)]
    {
        let mut job = egui::text::LayoutJob::simple_singleline(
            line.to_owned(),
            FontId::proportional(font_size),
            Color32::from_gray(if light { 255 - color } else { color }),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((size.x - reserve).max(1.));
        paint.galley(
            rect.left_bottom() + vec2(11., -offset),
            paint.layout_job(job),
            Color32::WHITE,
        );
    }
    if collection.is_none() && label != ColorLabel::None {
        let at = rect.right_bottom() - vec2(16., 18.);
        crate::thumb_names::label_dot(ui, &paint, at, label);
    }
    // The caption shows stars and flags as symbols. Say them in words.
    let words = if collection.is_some() {
        format!("{title} {caption}")
    } else {
        let mut words = crate::thumb_names::describe(&title, label, rating, flag);
        if versions > 1 {
            words.push_str(&format!(", {versions} versions"));
        }
        if edited {
            words.push_str(", edited");
        }
        if unavailable {
            words.push_str(&format!(", {}", crate::edited_thumb::UNAVAILABLE));
        }
        if gone {
            words.push_str(", file not found");
        }
        words
    };
    crate::thumb_names::speak(&response, &words, selected);
    if collection.is_none() {
        response.context_menu(|ui| app.thumb_context_menu(ui, id));
    }
    response.on_hover_text(title)
}

pub(crate) fn filmstrip(app: &mut RpeApp, ui: &mut egui::Ui) {
    sweep::begin(app, ui);
    app.thumbs.pump(ui.ctx());
    let ids = app.review.order(app);
    app.review.grid.strip_pass = Some(ui.ctx().cumulative_pass_nr());
    let mut scroll = sweep::scroll(ui)
        .id_salt("v2-nearby")
        .max_height(ui.available_height());
    let h = (ui.available_width() * 0.43 + 54.).clamp(120., 320.);
    let active = app.session.cursor().or(app.session.active_id());
    let anchor = ui.id().with("strip-active");
    app.review.grid.page = (ui.available_height() / h).floor().max(1.) as usize;
    if app.review.sweep.is_none() && ui.data(|d| d.get_temp::<AssetId>(anchor)) != active {
        if let Some((index, &id)) = ids.iter().enumerate().find(|(_, id)| Some(**id) == active) {
            let center = (index as f32 + 0.5) * (h + ui.spacing().item_spacing.y);
            scroll = scroll.vertical_scroll_offset((center - ui.available_height() * 0.5).max(0.));
            ui.data_mut(|d| d.insert_temp(anchor, id));
        }
    }
    scroll.show_rows(ui, h, ids.len(), |ui, range| {
        for &id in &ids[range] {
            let cell = vec2(ui.available_width().max(36.), h);
            let key = egui::Id::new(("strip tile", id));
            let response = tile(app, ui, id, cell, (key, None));
            cursor::sync_focus(app, ui, &response, id);
            if sweep::activate(app, ui, &response, id, sweep::Items::Strip(&ids)) {
                // A click leaves Space and the arrows to the photo.
                response.surrender_focus();
                crate::cull_toast::action(ui.ctx(), || "Switch photo".into());
                app.on_thumb_click(ui, id, &ids, false);
            }
        }
    });
    // For the nearest survivor if a photo is removed while one is open.
    app.review.grid.shown = vec![(String::new(), ids)];
}

fn padding(ui: &egui::Ui) -> f32 {
    ui.data(|d| {
        d.get_temp(egui::Id::new("gallery padding"))
            .unwrap_or_default()
    })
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
