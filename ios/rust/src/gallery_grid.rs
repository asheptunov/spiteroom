use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, StrokeKind};

use super::cull::Bindings;
use super::{cull, selection::Selection};
use crate::{
    catalog_session::{self, CatalogPhoto},
    file_registry::Registry,
    gallery_thumbs::Thumbnails,
};
use rpe_catalog::{AssetId, Flag, PhotoSummary};

/// The scroll area holds its own offset under a stable ID when Develop opens.
/// Only rows in the viewport (plus egui's spare row) are laid out.
pub(super) fn show<'a>(
    ui: &mut egui::Ui,
    photos: &'a [PhotoSummary],
    registry: &Registry,
    thumbs: &mut Thumbnails<CatalogPhoto>,
    selection: &mut Selection<AssetId>,
    reset_scroll: bool,
    map: &Bindings,
) -> (
    Option<AssetId>,
    Vec<&'a PhotoSummary>,
    Vec<(AssetId, cull::Cull)>,
) {
    let spacing = 10.0;
    let width = (ui.available_width() - 12.0).max(1.0);
    let columns = ((width + spacing) / (180.0 + spacing)).floor().max(1.0) as usize;
    let cell_width = (width - spacing * (columns - 1) as f32) / columns as f32;
    let cell_height = cell_width.min(220.0) + 48.0;
    let row_count = photos.len().div_ceil(columns);
    let mut wanted = Vec::new();
    let mut prefetch = Vec::new();
    let mut opened = None;
    let mut changes = Vec::new();
    ui.spacing_mut().item_spacing = vec2(spacing, spacing);
    let mut scroll = egui::ScrollArea::vertical().id_salt("photos-grid");
    if reset_scroll {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    scroll.show_rows(ui, cell_height, row_count, |ui, rows| {
        for row in rows.clone() {
            ui.horizontal(|ui| {
                for index in row * columns..((row + 1) * columns).min(photos.len()) {
                    let photo = &photos[index];
                    let (response, visible) = cell(
                        ui,
                        photo,
                        &catalog_session::source_display_name(registry, photo),
                        thumbs,
                        selection.active().then(|| selection.contains(&photo.id)),
                        vec2(cell_width, cell_height),
                    );
                    if response.enabled() && response.has_focus() {
                        changes.extend(
                            cull::gallery_shortcuts(ui, map)
                                .into_iter()
                                .map(|change| (photo.id, change)),
                        );
                    }
                    if response.clicked() {
                        if selection.active() {
                            selection.toggle(photo.id);
                        } else {
                            opened = Some(photo.id);
                        }
                    }
                    if visible {
                        wanted.push(photo);
                    } else {
                        prefetch.push(photo);
                    }
                }
            });
        }
        if rows.start > 0 {
            for index in (rows.start - 1) * columns..rows.start * columns {
                prefetch.push(&photos[index]);
            }
        }
    });
    wanted.extend(prefetch);
    (opened, wanted, changes)
}

fn cell(
    ui: &mut egui::Ui,
    photo: &PhotoSummary,
    display_name: &str,
    thumbs: &mut Thumbnails<CatalogPhoto>,
    selected: Option<bool>,
    size: egui::Vec2,
) -> (egui::Response, bool) {
    let (_, rect) = ui.allocate_space(size);
    let response = ui.interact(rect, ui.make_persistent_id(photo.id), egui::Sense::click());
    let description = format!(
        "{}, {} stars, {}, {}",
        display_name,
        photo.rating,
        flag_name(photo.flag),
        super::cull::label_name(photo.label)
    );
    response.widget_info(|| match selected {
        Some(selected) => egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            &description,
        ),
        None => {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), &description)
        }
    });
    let visible = ui.is_rect_visible(rect);
    if visible {
        let visuals = ui.style().interact(&response);
        let painter = ui.painter();
        painter.rect(
            rect,
            10.0,
            visuals.bg_fill,
            visuals.bg_stroke,
            StrokeKind::Inside,
        );
        if selected == Some(true) {
            painter.rect_stroke(
                rect,
                10.0,
                egui::Stroke::new(3.0, ui.visuals().selection.stroke.color),
                StrokeKind::Inside,
            );
        }
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                10.0,
                egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
                StrokeKind::Inside,
            );
        }
        let image_rect = Rect::from_min_max(
            rect.min + vec2(6.0, 6.0),
            pos2(rect.right() - 6.0, rect.bottom() - 48.0),
        );
        painter.rect_filled(image_rect, 6.0, Color32::from_gray(22));
        if let Some(texture) = thumbs.texture(photo.id) {
            let aspect = texture.size_vec2();
            let scale = (image_rect.width() / aspect.x).min(image_rect.height() / aspect.y);
            let target = Rect::from_center_size(image_rect.center(), aspect * scale);
            painter.image(
                texture.id(),
                target,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else if thumbs.unavailable(photo.id) {
            painter.text(
                image_rect.center(),
                Align2::CENTER_CENTER,
                "Preview unavailable",
                egui::FontId::proportional(12.0),
                ui.visuals().weak_text_color(),
            );
        }
        let caption = Rect::from_min_max(
            pos2(rect.left() + 6.0, image_rect.bottom()),
            rect.max - vec2(6.0, 23.0),
        );
        if photo.label != rpe_catalog::ColorLabel::None {
            let color = match photo.label {
                rpe_catalog::ColorLabel::Red => Color32::LIGHT_RED,
                rpe_catalog::ColorLabel::Yellow => Color32::YELLOW,
                rpe_catalog::ColorLabel::Green => Color32::LIGHT_GREEN,
                rpe_catalog::ColorLabel::Blue => Color32::LIGHT_BLUE,
                rpe_catalog::ColorLabel::Purple => Color32::from_rgb(206, 148, 255),
                rpe_catalog::ColorLabel::None => Color32::TRANSPARENT,
            };
            let center = pos2(rect.left() + 12.0, rect.bottom() - 13.0);
            painter.circle_filled(center, 8.0, color);
            let initial = photo.label.as_str()[..1].to_ascii_uppercase();
            painter.text(
                center,
                Align2::CENTER_CENTER,
                initial,
                egui::FontId::proportional(12.0),
                Color32::BLACK,
            );
        }
        painter.text(
            pos2(rect.center().x, rect.bottom() - 13.0),
            Align2::CENTER_CENTER,
            format!("{} ★  ·  {}", photo.rating, flag_name(photo.flag)),
            egui::FontId::proportional(12.0),
            visuals.text_color(),
        );
        let painter = painter.with_clip_rect(caption);
        let mut job = egui::text::LayoutJob::simple_singleline(
            display_name.to_owned(),
            egui::FontId::proportional(12.0),
            visuals.text_color(),
        );
        job.wrap.max_width = caption.width();
        job.wrap.max_rows = 1;
        let galley = painter.layout_job(job);
        painter.galley(
            caption.center() - galley.size() * 0.5,
            galley,
            visuals.text_color(),
        );
    }
    (response.on_hover_text(description), visible)
}

fn flag_name(flag: Flag) -> &'static str {
    match flag {
        Flag::Unflagged => "No flag",
        Flag::Pick => "Pick",
        Flag::Reject => "Reject",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rpe_catalog::ColorLabel;

    fn photo(id: AssetId) -> PhotoSummary {
        PhotoSummary {
            id,
            filename: format!("photo-{id}.ARW"),
            captured_at: None,
            content_hash: format!("hash-{id}"),
            frame_index: 0,
            rating: 0,
            flag: Flag::Unflagged,
            label: ColorLabel::None,
        }
    }

    fn input() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        }
    }

    #[test]
    fn virtual_grid_requests_only_the_viewport_in_a_large_catalog() {
        let ctx = egui::Context::default();
        let photos = (0..500).map(photo).collect::<Vec<_>>();
        let registry = Registry::default();
        let mut thumbs = Thumbnails::new(std::sync::Arc::new(|_, _, _| None));
        let mut selection = Selection::default();
        let _ = ctx.run_ui(input(), |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                let (_, wanted, _) = show(
                    ui,
                    &photos,
                    &registry,
                    &mut thumbs,
                    &mut selection,
                    false,
                    &Bindings::default(),
                );
                assert!(!wanted.is_empty());
                assert!(wanted.len() < 32, "requested {} thumbnails", wanted.len());
            });
        });
    }

    #[test]
    fn focused_photo_cell_activates_on_keyboard_space() {
        let ctx = egui::Context::default();
        let photo = photo(10);
        let mut thumbs = Thumbnails::new(std::sync::Arc::new(|_, _, _| None));
        let _ = ctx.run_ui(input(), |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                let (response, _) = cell(
                    ui,
                    &photo,
                    "Photo",
                    &mut thumbs,
                    Some(false),
                    vec2(180., 220.),
                );
                response.request_focus();
            });
        });
        let mut keys = input();
        keys.events.push(egui::Event::Key {
            key: egui::Key::Space,
            physical_key: Some(egui::Key::Space),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = ctx.run_ui(keys, |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                let (response, _) = cell(
                    ui,
                    &photo,
                    "Photo",
                    &mut thumbs,
                    Some(false),
                    vec2(180., 220.),
                );
                assert!(response.has_focus());
                assert!(response.clicked());
            });
        });
    }
}
