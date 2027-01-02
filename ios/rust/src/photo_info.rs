//! Catalog-backed photo details are available even if the original is offline.
use eframe::egui::{self, Ui};
use rpe_catalog::{Asset, AssetId, Catalog, ColorLabel, CullState, Flag};
use rpe_core::{
    metadata::ImageMetadata,
    metadata_display::{coordinates, place, rows},
};
use std::rc::Rc;

#[path = "../../../shared/ui/photo_location_map.rs"]
mod map;

#[derive(Default)]
pub(super) struct InfoDialog {
    photo: Option<PhotoInfo>,
    open: bool,
    error: Option<String>,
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

    pub fn open(&mut self) {
        self.open = self.available();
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
            ui.horizontal(|ui| {
                ui.heading("Photo info");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                });
            });
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 152.0).max(90.0))
                .show(ui, |ui| {
                    ui.label(&photo.filename);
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
                    ui.separator();
                    details(ui, &photo.metadata, photo.file_size);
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
            ui.horizontal_wrapped(|ui| {
                for stars in 0..=5 {
                    let text = if stars == 0 {
                        "Clear".into()
                    } else {
                        format!("{stars}★")
                    };
                    if ui
                        .selectable_label(self.cull.rating == stars, text)
                        .clicked()
                    {
                        change = Some(Change::Rating(stars));
                    }
                }
            });
        });
        row_control(ui, "Flag", |ui| {
            for (flag, label) in [
                (Flag::Unflagged, "None"),
                (Flag::Pick, "Pick"),
                (Flag::Reject, "Reject"),
            ] {
                if ui.selectable_label(self.cull.flag == flag, label).clicked() {
                    change = Some(Change::Flag(flag));
                }
            }
        });
        row_control(ui, "Label", |ui| {
            egui::ComboBox::from_id_salt("photo-info-color")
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
            row_control(ui, tag, |ui| {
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
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.tag_input)
                    .desired_width(width)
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
                self.catalog.set_rating(self.id, stars)?;
                self.cull.rating = stars;
            }
            Change::Flag(flag) => {
                self.catalog.set_flag(self.id, flag)?;
                self.cull.flag = flag;
            }
            Change::Label(label) => {
                self.catalog.set_label(self.id, label)?;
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

fn label_name(label: ColorLabel) -> &'static str {
    match label {
        ColorLabel::None => "No label",
        ColorLabel::Red => "Red",
        ColorLabel::Yellow => "Yellow",
        ColorLabel::Green => "Green",
        ColorLabel::Blue => "Blue",
        ColorLabel::Purple => "Purple",
    }
}

fn row_control(ui: &mut Ui, name: &str, content: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let label = ui.add_sized([84.0, 44.0], egui::Label::new(name).wrap());
        let _ = label;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), content);
    });
}

fn detail_row(ui: &mut Ui, name: &str, value: &str) {
    ui.horizontal_top(|ui| {
        let label = ui.add_sized([100.0, 22.0], egui::Label::new(name).wrap());
        ui.add(egui::Label::new(value).wrap().selectable(true))
            .labelled_by(label.id);
    });
}

fn details(ui: &mut Ui, metadata: &ImageMetadata, file_size: u64) {
    detail_row(ui, "File size", &format!("{file_size} bytes"));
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
        map::show(ui, location, &text, !ui.visuals().dark_mode);
    }
}
