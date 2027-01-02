//! Frozen review order, independent of live gallery filters.
use super::cull::{self, Cull};
use super::keyboard::{self, Action as Command, Bindings, InputContext};
use egui::{Context, Event, Id, Key, RawInput};
use rpe_catalog::{AssetId, Catalog};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Mark(Cull),
    Step(bool),
    Undo,
}

fn keyboard_events(
    events: &mut Vec<Event>,
    navigation_allowed: bool,
    map: &Bindings,
) -> Option<Action> {
    // Only one review decision per frame; suppress repeats for edits and undo.
    let mut result = None;
    keyboard::take_actions(
        events,
        map,
        InputContext::Develop,
        true,
        |action, repeat| {
            if result.is_some() {
                return false;
            }
            result = match action {
                Command::Undo if !repeat => Some(Action::Undo),
                Command::NavigatePrevious if navigation_allowed => Some(Action::Step(false)),
                Command::NavigateNext if navigation_allowed => Some(Action::Step(true)),
                _ if !repeat => Cull::from_action(action).map(Action::Mark),
                _ => None,
            };
            result.is_some()
        },
    );
    result
}

pub struct Review {
    ids: Vec<AssetId>,
    index: usize,
    pub advance: bool,
    undo: Vec<(usize, Cull)>,
    canvas: Option<Id>,
    pending: Option<Action>,
    held_keys: HashSet<Key>,
}

impl Review {
    pub fn new(ids: Vec<AssetId>) -> Option<Self> {
        (!ids.is_empty()).then_some(Self {
            ids,
            index: 0,
            advance: false,
            undo: Vec::new(),
            canvas: None,
            pending: None,
            held_keys: HashSet::new(),
        })
    }

    pub fn raw_input(&mut self, ctx: &Context, raw: &mut RawInput, map: &Bindings) {
        self.pending = None;
        if !raw.focused {
            self.held_keys.clear();
            return;
        }
        // egui-winit leaves repeat false until egui's input pass. Review
        // consumes app commands before that pass, so track key ownership here.
        // UIKit callbacks that synthesize whole press/release pairs cannot
        // reveal physical holds; this covers streams with real release events.
        for event in &mut raw.events {
            match event {
                Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    ..
                } => {
                    *repeat |= !self.held_keys.insert(*key);
                }
                Event::Key {
                    key,
                    pressed: false,
                    ..
                } => {
                    self.held_keys.remove(key);
                }
                Event::WindowFocused(false) => self.held_keys.clear(),
                _ => {}
            }
        }
        if !keyboard::popup_or_modal_open(ctx) && !ctx.text_edit_focused() {
            let navigation_allowed =
                ctx.memory(|memory| memory.focused().is_none_or(|id| Some(id) == self.canvas));
            self.pending = keyboard_events(&mut raw.events, navigation_allowed, map);
        }
    }

    pub fn canvas(&mut self, id: Id) {
        self.canvas = Some(id);
    }

    pub fn take_keyboard(&mut self) -> Option<Action> {
        self.pending.take()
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
