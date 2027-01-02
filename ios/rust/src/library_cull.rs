//! Batch culling uses the same catalog mutations as desktop.
use eframe::egui;
use rpe_catalog::{AssetId, Catalog, ColorLabel, Flag};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cull {
    Rating(u8),
    Flag(Flag),
    Label(ColorLabel),
}

pub(crate) use super::keyboard::Bindings;
use super::keyboard::{self, Action, InputContext};

impl Cull {
    pub fn from_action(action: Action) -> Option<Self> {
        Some(match action {
            Action::Rate(rating) => Cull::Rating(rating),
            Action::Flag(flag) => Cull::Flag(flag),
            Action::Label(label) => Cull::Label(label),
            _ => return None,
        })
    }
}

/// Cull shortcuts on a focused gallery tile.
pub fn gallery_shortcuts(ui: &egui::Ui, map: &Bindings) -> Vec<Cull> {
    if keyboard::popup_or_modal_open(ui.ctx()) || ui.ctx().text_edit_focused() {
        return Vec::new();
    }
    let mut changes = Vec::new();
    ui.input_mut(|input| {
        keyboard::take_actions(
            &mut input.events,
            map,
            InputContext::Develop,
            true,
            |action, _| {
                if let Some(change) = Cull::from_action(action) {
                    changes.push(change);
                    true
                } else {
                    false
                }
            },
        );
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

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn gallery_mark_shortcuts_respect_open_popup() {
        let ctx = egui::Context::default();
        let map = Bindings::default();
        let key = egui::Event::Key {
            key: egui::Key::P,
            physical_key: Some(egui::Key::P),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = ctx.run_ui(
            egui::RawInput {
                events: vec![key.clone()],
                ..Default::default()
            },
            |ui| {
                egui::Popup::open_id(ui.ctx(), egui::Id::new("gallery-menu"));
                assert!(gallery_shortcuts(ui, &map).is_empty());
                assert_eq!(ui.input(|input| input.events.clone()), vec![key.clone()]);
            },
        );
    }
}
