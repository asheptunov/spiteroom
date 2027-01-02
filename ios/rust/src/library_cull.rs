use eframe::egui;
use rpe_catalog::{Catalog, ColorLabel, Flag, PhotoSummary};

pub(super) const WIDTH: f32 = 78.0;

pub(super) fn show(
    ui: &mut egui::Ui,
    catalog: &Catalog,
    asset: &PhotoSummary,
) -> rpe_catalog::Result<bool> {
    let mut rating = asset.rating;
    let mut flag = asset.flag;
    let mut label = asset.label;
    ui.push_id(asset.id, |ui| {
        ui.spacing_mut().interact_size.y = 44.0;
        egui::ComboBox::from_id_salt("rating")
            .width(WIDTH)
            .selected_text(format!("{} ★", rating))
            .show_ui(ui, |ui| {
                for value in 0..=5 {
                    ui.selectable_value(&mut rating, value, format!("{value} stars"));
                }
            })
            .response
            .on_hover_text("Star rating");
        egui::ComboBox::from_id_salt("flag")
            .width(WIDTH)
            .selected_text(match flag {
                Flag::Unflagged => "No flag",
                Flag::Pick => "Pick",
                Flag::Reject => "Reject",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut flag, Flag::Unflagged, "No flag");
                ui.selectable_value(&mut flag, Flag::Pick, "Pick");
                ui.selectable_value(&mut flag, Flag::Reject, "Reject");
            })
            .response
            .on_hover_text("Photo flag");
        egui::ComboBox::from_id_salt("label")
            .width(WIDTH)
            .selected_text(label_name(label))
            .show_ui(ui, |ui| {
                for value in [
                    ColorLabel::None,
                    ColorLabel::Red,
                    ColorLabel::Yellow,
                    ColorLabel::Green,
                    ColorLabel::Blue,
                    ColorLabel::Purple,
                ] {
                    ui.selectable_value(&mut label, value, label_name(value));
                }
            })
            .response
            .on_hover_text("Color label");
    });
    if rating != asset.rating {
        catalog.set_rating(asset.id, rating)?;
    }
    if flag != asset.flag {
        catalog.set_flag(asset.id, flag)?;
    }
    if label != asset.label {
        catalog.set_label(asset.id, label)?;
    }
    Ok(rating != asset.rating || flag != asset.flag || label != asset.label)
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
