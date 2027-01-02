//! Batch culling uses the same catalog mutations as desktop.
use eframe::egui;
use rpe_catalog::{AssetId, Catalog, ColorLabel, Flag};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cull {
    Rating(u8),
    Flag(Flag),
    Label(ColorLabel),
}

/// The desktop defaults used by both the editor and gallery.
pub fn shortcut(key: egui::Key) -> Option<Cull> {
    use egui::Key;
    Some(match key {
        Key::Num0 => Cull::Rating(0),
        Key::Num1 => Cull::Rating(1),
        Key::Num2 => Cull::Rating(2),
        Key::Num3 => Cull::Rating(3),
        Key::Num4 => Cull::Rating(4),
        Key::Num5 => Cull::Rating(5),
        Key::Num6 => Cull::Label(ColorLabel::Red),
        Key::Num7 => Cull::Label(ColorLabel::Yellow),
        Key::Num8 => Cull::Label(ColorLabel::Green),
        Key::Num9 => Cull::Label(ColorLabel::Blue),
        Key::P => Cull::Flag(Flag::Pick),
        Key::X => Cull::Flag(Flag::Reject),
        Key::U => Cull::Flag(Flag::Unflagged),
        _ => return None,
    })
}

pub fn text_shortcut(text: &str) -> Option<(egui::Key, Cull)> {
    if text.chars().count() != 1 {
        return None;
    }
    egui::Key::from_name(text).and_then(|key| shortcut(key).map(|change| (key, change)))
}

/// Cull shortcuts on a focused gallery tile. Keep the accompanying text
/// event from applying the same key twice on platforms that emit both.
pub fn gallery_shortcuts(ui: &egui::Ui) -> Vec<Cull> {
    let mut changes = Vec::new();
    let mut consumed = std::collections::HashSet::new();
    ui.input_mut(|input| {
        input.events.retain(|event| {
            match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.any() => {
                    if let Some(change) = shortcut(*key) {
                        changes.push(change);
                        consumed.insert(*key);
                        return false;
                    }
                }
                egui::Event::Text(text) => {
                    if let Some((key, change)) = text_shortcut(text) {
                        if !consumed.contains(&key) {
                            changes.push(change);
                        }
                        return false;
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: false,
                    ..
                } if consumed.remove(key) => return false,
                _ => {}
            }
            true
        });
    });
    changes
}

pub fn controls(ui: &mut egui::Ui, count: usize) -> Option<Cull> {
    let mut change = None;
    ui.add_enabled_ui(count > 0, |ui| {
        ui.spacing_mut().interact_size.y = 44.0;
        ui.menu_button("Label", |ui| {
            for label in [
                ColorLabel::None,
                ColorLabel::Red,
                ColorLabel::Yellow,
                ColorLabel::Green,
                ColorLabel::Blue,
                ColorLabel::Purple,
            ] {
                if ui.button(label_name(label)).clicked() {
                    change = Some(Cull::Label(label));
                    ui.close();
                }
            }
        });
        ui.menu_button("Flag", |ui| {
            for (flag, label) in [
                (Flag::Pick, "Pick"),
                (Flag::Reject, "Reject"),
                (Flag::Unflagged, "No flag"),
            ] {
                if ui.button(label).clicked() {
                    change = Some(Cull::Flag(flag));
                    ui.close();
                }
            }
        });
        ui.menu_button("Rating", |ui| {
            for rating in 0..=5 {
                if ui.button(format!("{rating} ★")).clicked() {
                    change = Some(Cull::Rating(rating));
                    ui.close();
                }
            }
        });
    });
    change
}

pub fn apply(
    catalog: &Catalog,
    ids: impl IntoIterator<Item = AssetId>,
    change: Cull,
) -> rpe_catalog::Result<()> {
    for id in ids {
        apply_one(catalog, id, change)?;
    }
    Ok(())
}

pub fn apply_one(catalog: &Catalog, id: AssetId, change: Cull) -> rpe_catalog::Result<()> {
    match change {
        Cull::Rating(rating) => catalog.set_rating(id, rating),
        Cull::Flag(flag) => catalog.set_flag(id, flag),
        Cull::Label(label) => catalog.set_label(id, label),
    }
}

pub fn label_name(label: ColorLabel) -> &'static str {
    match label {
        ColorLabel::None => "No label",
        ColorLabel::Red => "Red",
        ColorLabel::Yellow => "Yellow",
        ColorLabel::Green => "Green",
        ColorLabel::Blue => "Blue",
        ColorLabel::Purple => "Purple",
    }
}
