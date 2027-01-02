//! Catalog-backed photo details are available even if the original is offline.
use super::cull::{self, label_name, Cull};
use eframe::egui::{self, Ui};
use rpe_catalog::{Asset, AssetId, Catalog, ColorLabel, CullState, Flag};
use rpe_core::{
    metadata::ImageMetadata,
    metadata_display::{coordinates, fmt_bytes, place, rows},
};
use std::rc::Rc;

#[path = "../../../shared/ui/photo_location_map.rs"]
mod map;

#[derive(Default)]
pub(super) struct InfoDialog {
    photo: Option<PhotoInfo>,
    open: bool,
    error: Option<String>,
    organize: bool,
}

struct PhotoInfo {
    catalog: Rc<Catalog>,
    id: AssetId,
    filename: String,
    file_size: u64,
    metadata: ImageMetadata,
    cull: CullState,
    tag_input: String,
}

impl InfoDialog {
    pub fn new(catalog: Rc<Catalog>, asset: &Asset, filename: String) -> Self {
        Self {
            photo: Some(PhotoInfo {
                catalog,
                id: asset.id,
                filename,
                file_size: asset.file_size,
                metadata: asset.metadata.clone(),
                cull: asset.cull.clone(),
                tag_input: String::new(),
            }),
            ..Self::default()
        }
    }

    pub fn available(&self) -> bool {
        self.photo.is_some()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn apply_cull(&mut self, change: Cull) -> rpe_catalog::Result<()> {
        if let Some(photo) = &mut self.photo {
            photo.apply(match change {
                Cull::Rating(stars) => Change::Rating(stars),
                Cull::Flag(flag) => Change::Flag(flag),
                Cull::Label(label) => Change::Label(label),
            })?;
        }
        Ok(())
    }

    pub fn open(&mut self) {
        self.open = self.available();
        self.organize = false;
    }

    /// Returns whether the catalog changed so the caller can refresh filters.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        if !self.open {
            return false;
        }
        let Some(photo) = &mut self.photo else {
            self.open = false;
            return false;
        };
        let mut changed = false;
        let mut close = false;
        let modal = super::tablet::dialog("photo-info", ctx).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 72.0).clamp(180.0, 440.0));
            let preferred_height = if self.organize { 480.0 } else { 760.0 };
            ui.set_height((ctx.content_rect().height() - 80.0).clamp(200.0, preferred_height));
            ui.horizontal(|ui| {
                ui.heading("Photo info");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                });
            });
            ui.horizontal(|ui| {
                if ui.selectable_label(!self.organize, "Details").clicked() {
                    self.organize = false;
                }
                if ui
                    .selectable_label(self.organize, "Rating & tags")
                    .clicked()
                {
                    self.organize = true;
                }
            });
            ui.label(&photo.filename);
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(if self.organize { "organize" } else { "details" })
                .max_height(ui.available_height())
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if !self.organize {
                        details(ui, &photo.metadata, photo.file_size);
                        return;
                    }
                    if let Some(change) = photo.controls(ui) {
                        match photo.apply(change) {
                            Ok(()) => {
                                self.error = None;
                                changed = true;
                            }
                            Err(error) => self.error = Some(error.to_string()),
                        }
                    }
                    if let Some(error) = &self.error {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    }
                });
        });
        if close || modal.should_close() {
            self.open = false;
        }
        changed
    }
}

#[derive(Clone)]
enum Change {
    Rating(u8),
    Flag(Flag),
    Label(ColorLabel),
    Tag(String, bool),
}

impl PhotoInfo {
    fn controls(&mut self, ui: &mut Ui) -> Option<Change> {
        let mut change = None;
        row_control(ui, "Rating", |ui| {
            for stars in 0..=5 {
                let text = if stars == 0 {
                    "Clear".into()
                } else {
                    format!("{stars}★")
                };
                if ui
                    .add_sized(
                        [44.0, 44.0],
                        egui::Button::selectable(self.cull.rating == stars, text),
                    )
                    .clicked()
                {
                    change = Some(Change::Rating(stars));
                }
            }
        });
        row_control(ui, "Flag", |ui| {
            for (flag, label) in [
                (Flag::Unflagged, "None"),
                (Flag::Pick, "Pick"),
                (Flag::Reject, "Reject"),
            ] {
                if ui
                    .add_sized(
                        [60.0, 44.0],
                        egui::Button::selectable(self.cull.flag == flag, label),
                    )
                    .clicked()
                {
                    change = Some(Change::Flag(flag));
                }
            }
        });
        row_control(ui, "Label", |ui| {
            egui::ComboBox::from_id_salt("photo-info-color")
                .width(ui.available_width().min(170.0))
                .height(300.0)
                .selected_text(label_name(self.cull.label))
                .show_ui(ui, |ui| {
                    for label in [
                        ColorLabel::None,
                        ColorLabel::Red,
                        ColorLabel::Yellow,
                        ColorLabel::Green,
                        ColorLabel::Blue,
                        ColorLabel::Purple,
                    ] {
                        if ui
                            .selectable_label(self.cull.label == label, label_name(label))
                            .clicked()
                        {
                            change = Some(Change::Label(label));
                        }
                    }
                });
        });
        ui.label("Tags");
        if self.cull.tags.is_empty() {
            ui.weak("No tags");
        }
        for tag in &self.cull.tags {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 90.0).max(40.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(width, 44.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(width);
                        ui.add(egui::Label::new(tag).truncate()).on_hover_text(tag);
                    },
                );
                if ui
                    .button("Remove")
                    .on_hover_text(format!("Remove {tag} from this photo"))
                    .clicked()
                {
                    change = Some(Change::Tag(tag.clone(), false));
                }
            });
        }
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 72.0).max(40.0);
            let field = ui.add_sized(
                [width, 44.0],
                egui::TextEdit::singleline(&mut self.tag_input)
                    .desired_width(width)
                    .vertical_align(egui::Align::Center)
                    .margin(egui::Margin::symmetric(8, 4))
                    .hint_text("Tag name"),
            );
            let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if (ui
                .add_enabled(!self.tag_input.trim().is_empty(), egui::Button::new("Add"))
                .clicked()
                || enter)
                && !self.tag_input.trim().is_empty()
            {
                change = Some(Change::Tag(self.tag_input.clone(), true));
            }
        });
        change
    }

    fn apply(&mut self, change: Change) -> rpe_catalog::Result<()> {
        match change {
            Change::Rating(stars) => {
                cull::apply_one(&self.catalog, self.id, Cull::Rating(stars))?;
                self.cull.rating = stars;
            }
            Change::Flag(flag) => {
                cull::apply_one(&self.catalog, self.id, Cull::Flag(flag))?;
                self.cull.flag = flag;
            }
            Change::Label(label) => {
                cull::apply_one(&self.catalog, self.id, Cull::Label(label))?;
                self.cull.label = label;
            }
            Change::Tag(tag, add) => {
                rpe_catalog::batch::tags(&self.catalog, &[self.id], &tag, add)?;
                self.cull.tags = self.catalog.tags_for(self.id)?;
                if add {
                    self.tag_input.clear();
                }
            }
        }
        Ok(())
    }
}

fn row_control(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(84.0, 44.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(84.0);
                ui.add(egui::Label::new(name).wrap());
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 44.0),
            egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true),
            content,
        );
    });
}

fn detail_row(ui: &mut Ui, name: &str, value: &str) {
    ui.horizontal_top(|ui| {
        let label = ui
            .allocate_ui_with_layout(
                egui::vec2(100.0, 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(100.0);
                    ui.add(egui::Label::new(name).wrap())
                },
            )
            .inner;
        ui.add(egui::Label::new(value).wrap().selectable(true))
            .labelled_by(label.id);
    });
}

fn details(ui: &mut Ui, metadata: &ImageMetadata, file_size: u64) {
    let size = if file_size < 1_000 {
        format!("{file_size} bytes")
    } else if file_size < 1_000_000 {
        format!("{:.1} KB", file_size as f64 / 1_000.0)
    } else {
        fmt_bytes(file_size)
    };
    detail_row(ui, "File size", &size);
    let recorded = rows(metadata);
    let location = place(metadata);
    if recorded.is_empty() && location.is_none() {
        ui.weak("This file has no recorded photo details.");
    }
    for (name, value) in recorded {
        detail_row(ui, name, &value);
    }
    if let Some(location) = location {
        let text = coordinates(location);
        detail_row(ui, "Location", &text);
        let light = !ui.visuals().dark_mode;
        map::show(ui, location, &text, light);
        ui.label("OpenStreetMap will receive these GPS coordinates when you open the map in your browser.");
        if ui.button("Open in OpenStreetMap").clicked() {
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab(map::openstreetmap_url(location)));
        }
    }
}

#[cfg(test)]
#[path = "photo_info_tests.rs"]
mod tests;
