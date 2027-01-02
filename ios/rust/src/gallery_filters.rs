//! Filter state belongs to the Gallery and survives opening a photo.
use eframe::egui;
use rpe_catalog::{Catalog, ColorLabel, Filter, Flag, PhotoSummary, QuerySpec, SortKey, SortOrder};

use super::cull;
use crate::{catalog_session, file_registry::Registry};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum RatingComparison {
    #[default]
    AtLeast,
    Exactly,
    AtMost,
    Greater,
    Less,
    NotEqual,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Criteria {
    rating: Option<u8>,
    comparison: RatingComparison,
    flag: Option<Flag>,
    label: Option<ColorLabel>,
    tag: String,
    make: String,
    model: String,
    file_type: String,
    capture_date: String,
}

#[derive(Default)]
pub(super) struct Browse {
    criteria: Criteria,
    search: String,
    sort: Option<(SortKey, SortOrder)>,
    filters_open: bool,
    cache: Option<BrowseCache>,
}

struct BrowseCache {
    criteria: Criteria,
    sort: Option<(SortKey, SortOrder)>,
    photos: Vec<(PhotoSummary, String)>,
}

impl Browse {
    pub fn query(
        &mut self,
        catalog: &Catalog,
        registry: &Registry,
    ) -> rpe_catalog::Result<Vec<PhotoSummary>> {
        if self
            .cache
            .as_ref()
            .is_none_or(|cache| cache.criteria != self.criteria || cache.sort != self.sort)
        {
            self.rebuild_cache(catalog, registry)?;
        }
        let search = self.search.trim().to_lowercase();
        Ok(self
            .cache
            .as_ref()
            .unwrap()
            .photos
            .iter()
            .filter(|(_, name)| name.contains(&search))
            .map(|(photo, _)| photo.clone())
            .collect())
    }

    pub fn invalidate(&mut self) {
        self.cache = None;
    }

    fn rebuild_cache(&mut self, catalog: &Catalog, registry: &Registry) -> rpe_catalog::Result<()> {
        let c = &self.criteria;
        let spec = QuerySpec {
            filter: Filter {
                min_rating: (c.comparison == RatingComparison::AtLeast)
                    .then_some(c.rating)
                    .flatten(),
                flag: c.flag,
                label: c.label,
                tag: nonempty(&c.tag),
                make: nonempty(&c.make),
                model: nonempty(&c.model),
                ..Default::default()
            },
            sort: self.sort.filter(|(key, _)| *key != SortKey::Filename),
            page: None,
        };
        let photos = catalog.query_photo_summaries(&spec)?;
        self.cache_photos(photos, registry);
        Ok(())
    }

    fn cache_photos(&mut self, photos: Vec<PhotoSummary>, registry: &Registry) {
        let mut photos: Vec<_> = photos
            .into_iter()
            .filter(|photo| self.matches_summary(photo, registry, ""))
            .map(|photo| {
                let name = catalog_session::source_display_name(registry, &photo).to_lowercase();
                (photo, name)
            })
            .collect();
        if let Some((SortKey::Filename, direction)) = self.sort {
            photos.sort_by(|(_, a), (_, b)| match direction {
                SortOrder::Asc => a.cmp(b),
                SortOrder::Desc => b.cmp(a),
            });
        }
        self.cache = Some(BrowseCache {
            criteria: self.criteria.clone(),
            sort: self.sort,
            photos,
        });
    }

    fn matches_summary(&self, photo: &PhotoSummary, registry: &Registry, search: &str) -> bool {
        let c = &self.criteria;
        let file_type = c.file_type.trim().trim_start_matches('.');
        let rating_matches = c.rating.is_none_or(|rating| match c.comparison {
            RatingComparison::AtLeast => photo.rating >= rating,
            RatingComparison::Exactly => photo.rating == rating,
            RatingComparison::AtMost => photo.rating <= rating,
            RatingComparison::Greater => photo.rating > rating,
            RatingComparison::Less => photo.rating < rating,
            RatingComparison::NotEqual => photo.rating != rating,
        });
        let date_matches = c.capture_date.trim().is_empty()
            || photo
                .captured_at
                .as_deref()
                .is_some_and(|date| date.starts_with(c.capture_date.trim()));
        date_matches
            && rating_matches
            && (search.is_empty()
                || catalog_session::source_display_name(registry, photo)
                    .to_lowercase()
                    .contains(search))
            && (file_type.is_empty()
                || std::path::Path::new(
                    registry
                        .preferred_name(&photo.content_hash)
                        .unwrap_or(&photo.filename),
                )
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(file_type)))
    }

    pub fn is_filtered(&self) -> bool {
        self.criteria.count() > 0 || !self.search.trim().is_empty()
    }

    pub fn reset(&mut self) {
        self.criteria = Criteria::default();
        self.search.clear();
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let previous = (self.criteria.clone(), self.search.clone(), self.sort);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = 44.0;
            let width = if ui.available_width() < 460.0 {
                ui.available_width()
            } else {
                200.0
            };
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .id(egui::Id::new("gallery-search"))
                    .hint_text("Search filenames")
                    .desired_width((width - 12.0).max(44.0))
                    .min_size(egui::vec2(44.0, 44.0))
                    .margin(egui::Margin::symmetric(10, 15))
                    .vertical_align(egui::Align::Center),
            );
            let label = if self.criteria.count() == 0 {
                "Filters".into()
            } else {
                format!("Filters ({})", self.criteria.count())
            };
            if ui
                .add(
                    egui::Button::new(label)
                        .selected(self.filters_open)
                        .min_size(egui::vec2(92.0, 44.0)),
                )
                .clicked()
            {
                self.filters_open = !self.filters_open;
            }
            let (mut key, mut order) = self.sort.unwrap_or((SortKey::CaptureTime, SortOrder::Asc));
            egui::ComboBox::from_id_salt("gallery-sort")
                .selected_text(format!("Sort: {}", sort_name(key)))
                .show_ui(ui, |ui| {
                    for value in SortKey::ALL {
                        if ui
                            .selectable_value(&mut key, value, sort_name(value))
                            .clicked()
                        {
                            self.sort = sort_spec(value, order);
                        }
                    }
                });
            let direction = if order == SortOrder::Asc {
                "Ascending"
            } else {
                "Descending"
            };
            if ui.button(direction).clicked() {
                order = order.toggled();
                self.sort = sort_spec(key, order);
            }
            if self.is_filtered() && ui.button("Clear filters").clicked() {
                self.reset();
            }
        });
        if self.filters_open {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("gallery-filters")
                    .max_height((ui.available_height() * 0.5).max(90.0))
                    .show(ui, |ui| self.criteria.show(ui));
                if ui.button("Done").clicked() {
                    self.filters_open = false;
                }
            });
        }
        previous != (self.criteria.clone(), self.search.clone(), self.sort)
    }
}

impl Criteria {
    fn count(&self) -> usize {
        usize::from(self.rating.is_some())
            + usize::from(self.flag.is_some())
            + usize::from(self.label.is_some())
            + [
                &self.tag,
                &self.make,
                &self.model,
                &self.file_type,
                &self.capture_date,
            ]
            .iter()
            .filter(|value| !value.trim().is_empty())
            .count()
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().interact_size.y = 44.0;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("filter-rating")
                .selected_text(
                    self.rating
                        .map_or("Rating: Any".into(), |n| format!("Rating: {n} ★")),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.rating, None, "Any rating");
                    for n in 0..=5 {
                        ui.selectable_value(&mut self.rating, Some(n), format!("{n} stars"));
                    }
                });
            egui::ComboBox::from_id_salt("rating-comparison")
                .selected_text(comparison_name(self.comparison))
                .show_ui(ui, |ui| {
                    for value in [
                        RatingComparison::AtLeast,
                        RatingComparison::Exactly,
                        RatingComparison::AtMost,
                        RatingComparison::Greater,
                        RatingComparison::Less,
                        RatingComparison::NotEqual,
                    ] {
                        ui.selectable_value(&mut self.comparison, value, comparison_name(value));
                    }
                });
            egui::ComboBox::from_id_salt("filter-flag")
                .selected_text(format!("Flag: {}", self.flag.map_or("Any", flag_name)))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.flag, None, "Any flag");
                    for value in [Flag::Pick, Flag::Reject, Flag::Unflagged] {
                        ui.selectable_value(&mut self.flag, Some(value), flag_name(value));
                    }
                });
            egui::ComboBox::from_id_salt("filter-label")
                .selected_text(format!(
                    "Label: {}",
                    self.label.map_or("Any", cull::label_name)
                ))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.label, None, "Any label");
                    for value in [
                        ColorLabel::None,
                        ColorLabel::Red,
                        ColorLabel::Yellow,
                        ColorLabel::Green,
                        ColorLabel::Blue,
                        ColorLabel::Purple,
                    ] {
                        ui.selectable_value(&mut self.label, Some(value), cull::label_name(value));
                    }
                });
        });
        ui.horizontal_wrapped(|ui| {
            field(ui, &mut self.tag, "Tag");
            field(ui, &mut self.make, "Camera make");
            field(ui, &mut self.model, "Camera model");
            field(ui, &mut self.file_type, "File type (e.g. DNG)");
            field(
                ui,
                &mut self.capture_date,
                "Date (YYYY, YYYY-MM or YYYY-MM-DD)",
            );
        });
    }
}

fn field(ui: &mut egui::Ui, value: &mut String, label: &str) {
    ui.vertical(|ui| {
        let description = ui.label(label);
        ui.add(
            egui::TextEdit::singleline(value)
                .id_salt(label)
                .desired_width(150.0)
                .min_size(egui::vec2(44.0, 44.0))
                .margin(egui::Margin::symmetric(10, 15))
                .vertical_align(egui::Align::Center),
        )
        .labelled_by(description.id);
    });
}

fn nonempty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn comparison_name(value: RatingComparison) -> &'static str {
    match value {
        RatingComparison::AtLeast => "At least",
        RatingComparison::Exactly => "Exactly",
        RatingComparison::AtMost => "At most",
        RatingComparison::Greater => "More than",
        RatingComparison::Less => "Less than",
        RatingComparison::NotEqual => "Not equal to",
    }
}

fn flag_name(flag: Flag) -> &'static str {
    match flag {
        Flag::Pick => "Pick",
        Flag::Reject => "Reject",
        Flag::Unflagged => "No flag",
    }
}

// Preserve the catalog's initial capture-time order, including unknown dates,
// when the user returns to its default sort choice.
fn sort_spec(key: SortKey, order: SortOrder) -> Option<(SortKey, SortOrder)> {
    (key != SortKey::CaptureTime || order != SortOrder::Asc).then_some((key, order))
}

fn sort_name(key: SortKey) -> &'static str {
    match key {
        SortKey::CaptureTime => "Capture time",
        SortKey::ImportTime => "Import time",
        SortKey::Rating => "Rating",
        SortKey::Filename => "Filename",
        SortKey::Iso => "ISO",
        SortKey::FocalLength => "Focal length",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_type_date_and_rating_are_combined_and_reset_independently_of_sort() {
        let registry = Registry::default();
        let mut photo = PhotoSummary {
            id: 1,
            filename: "Sunset.CR3".into(),
            frame_index: 2,
            content_hash: "hash".into(),
            captured_at: Some("2026-11-01T11:00:00".into()),
            rating: 3,
            flag: Flag::Pick,
            label: ColorLabel::Red,
        };
        let mut browse = Browse {
            criteria: Criteria {
                rating: Some(3),
                comparison: RatingComparison::Exactly,
                file_type: ".cr3".into(),
                capture_date: "2026-11".into(),
                ..Default::default()
            },
            search: "SUNSET#2".into(),
            sort: Some((SortKey::Rating, SortOrder::Desc)),
            ..Default::default()
        };
        assert!(browse.matches_summary(&photo, &registry, "cr3#2"));
        assert!(!browse.matches_summary(&photo, &registry, "other"));
        photo.rating = 4;
        assert!(!browse.matches_summary(&photo, &registry, "sunset"));
        browse.criteria.comparison = RatingComparison::AtLeast;
        assert!(browse.matches_summary(&photo, &registry, "sunset"));
        photo.captured_at = None;
        assert!(!browse.matches_summary(&photo, &registry, "sunset"));
        assert!(browse.is_filtered());
        browse.reset();
        assert!(!browse.is_filtered());
        assert!(browse.matches_summary(&photo, &registry, ""));
        assert_eq!(browse.sort, Some((SortKey::Rating, SortOrder::Desc)));
    }

    #[test]
    fn rebound_roll_names_control_sort_search_and_extension() {
        use crate::file_registry::{Grant, PhotoSource};
        let dir = tempfile::tempdir().unwrap();
        let registry_path = dir.path().join("Library.json");
        let grant = std::sync::Arc::new(Grant {
            name: "Files".into(),
            bookmark: vec![1],
            folder: true,
            managed: false,
        });
        let source = |name: &str| PhotoSource {
            grant: grant.clone(),
            relative: name.into(),
            hash: "roll".into(),
        };
        let registry = Registry::default()
            .prepare(&registry_path, vec![source("Zebra.CR3")])
            .unwrap();
        let registry = registry
            .prepare(&registry_path, vec![source("Apple.DNG")])
            .unwrap();
        let photo = PhotoSummary {
            id: 1,
            filename: "Zebra.CR3".into(),
            frame_index: 2,
            content_hash: "roll".into(),
            captured_at: None,
            rating: 0,
            flag: Flag::Unflagged,
            label: ColorLabel::None,
        };
        let middle = PhotoSummary {
            id: 2,
            filename: "Middle.DNG".into(),
            content_hash: "middle".into(),
            frame_index: 0,
            ..photo.clone()
        };
        let mut browse = Browse {
            sort: Some((SortKey::Filename, SortOrder::Asc)),
            criteria: Criteria {
                file_type: "DNG".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(browse.matches_summary(&photo, &registry, "apple.dng#2"));
        assert!(!browse.matches_summary(&photo, &registry, "zebra"));
        browse.cache_photos(vec![middle, photo], &registry);
        assert_eq!(
            browse
                .cache
                .as_ref()
                .unwrap()
                .photos
                .iter()
                .map(|(p, _)| p.id)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        let ctx = egui::Context::default();
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(input.clone(), |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| browse.show(ui));
        });
        ctx.memory_mut(|memory| memory.request_focus(egui::Id::new("gallery-search")));
        input.events.push(egui::Event::Text("apple".into()));
        let _ = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| browse.show(ui));
        });
        assert_eq!(browse.search, "apple");
        let catalog = Catalog::open_in_memory().unwrap();
        assert_eq!(
            browse.query(&catalog, &registry).unwrap().len(),
            1,
            "search reuses projected rows"
        );
    }

    #[test]
    fn keyboard_search_updates_the_query_and_preserves_focus() {
        let ctx = egui::Context::default();
        let mut browse = Browse::default();
        let run = |input, browse: &mut Browse| {
            let _ = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| browse.show(ui));
            });
        };
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 800.0),
            )),
            ..Default::default()
        };
        run(input.clone(), &mut browse);
        let id = egui::Id::new("gallery-search");
        ctx.memory_mut(|memory| memory.request_focus(id));
        input.events.push(egui::Event::Text("sunset".into()));
        run(input, &mut browse);
        assert_eq!(browse.search, "sunset");
        assert!(ctx.memory(|memory| memory.has_focus(id)));
    }

    #[test]
    fn drawing_controls_without_input_does_not_invalidate_query() {
        let ctx = egui::Context::default();
        let mut browse = Browse {
            filters_open: true,
            ..Default::default()
        };
        for width in [320.0, 768.0, 1194.0] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 800.0),
                )),
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    assert!(!browse.show(ui));
                });
            });
        }
    }
}
