//! Frozen review order, independent of live gallery filters.
use super::cull::{self, Cull};
use eframe::egui::{InputState, Key};
use rpe_catalog::{AssetId, Catalog, ColorLabel, Flag};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Mark(Cull),
    Step(bool),
    Undo,
}

pub fn keyboard(input: &InputState, navigation_allowed: bool) -> Option<Action> {
    for event in &input.events {
        let eframe::egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            repeat,
            ..
        } = event
        else {
            continue;
        };
        if modifiers.command && !modifiers.shift && !modifiers.alt && *key == Key::Z && !repeat {
            return Some(Action::Undo);
        }
        if modifiers.any() {
            continue;
        }
        if navigation_allowed {
            match key {
                Key::ArrowLeft => return Some(Action::Step(false)),
                Key::ArrowRight => return Some(Action::Step(true)),
                _ => {}
            }
        }
        if *repeat {
            continue;
        }
        let mark = match key {
            Key::P => Cull::Flag(Flag::Pick),
            Key::X => Cull::Flag(Flag::Reject),
            Key::U => Cull::Flag(Flag::Unflagged),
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
            _ => continue,
        };
        return Some(Action::Mark(mark));
    }
    None
}

pub struct Review {
    ids: Vec<AssetId>,
    index: usize,
    pub advance: bool,
    undo: Vec<(usize, Cull)>,
}

impl Review {
    pub fn new(ids: Vec<AssetId>) -> Option<Self> {
        (!ids.is_empty()).then_some(Self {
            ids,
            index: 0,
            advance: false,
            undo: Vec::new(),
        })
    }

    pub fn current(&self) -> AssetId {
        self.ids[self.index]
    }
    pub fn position(&self) -> (usize, usize) {
        (self.index + 1, self.ids.len())
    }
    pub fn can_step(&self, forward: bool) -> bool {
        if forward {
            self.index + 1 < self.ids.len()
        } else {
            self.index > 0
        }
    }
    pub fn step(&mut self, forward: bool) {
        if self.can_step(forward) {
            if forward {
                self.index += 1;
            } else {
                self.index -= 1;
            }
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn apply(&mut self, catalog: &Catalog, action: Action) -> Result<(), String> {
        match action {
            Action::Mark(mark) => self.mark(catalog, mark),
            Action::Undo => self.undo(catalog),
            Action::Step(forward) => {
                self.step(forward);
                Ok(())
            }
        }
    }

    pub fn mark(&mut self, catalog: &Catalog, change: Cull) -> Result<(), String> {
        let id = self.current();
        let photo = catalog
            .get(id)
            .map_err(|e| e.to_string())?
            .ok_or("Photo is unavailable.")?;
        let previous = match change {
            Cull::Rating(_) => Cull::Rating(photo.cull.rating),
            Cull::Flag(_) => Cull::Flag(photo.cull.flag),
            Cull::Label(_) => Cull::Label(photo.cull.label),
        };
        cull::apply_one(catalog, id, change).map_err(|e| e.to_string())?;
        if change != previous {
            self.undo.push((self.index, previous));
        }
        // Match desktop review confirmations. Repeating a nonzero rating or
        // color does not advance; confirming a flag or clearing a field does.
        let confirmed = matches!(
            change,
            Cull::Flag(_) | Cull::Rating(0) | Cull::Label(rpe_catalog::ColorLabel::None)
        );
        if self.advance && (change != previous || confirmed) {
            self.step(true);
        }
        Ok(())
    }

    pub fn undo(&mut self, catalog: &Catalog) -> Result<(), String> {
        if let Some(&(index, previous)) = self.undo.last() {
            cull::apply_one(catalog, self.ids[index], previous).map_err(|e| e.to_string())?;
            self.index = index;
            self.undo.pop();
        }
        Ok(())
    }
}
