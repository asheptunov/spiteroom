use eframe::egui::{self, Context, Id, Key, RawInput};

pub(super) use super::canvas_input::Direction;

/// The currently available steps are derived from the visible gallery order.
#[derive(Clone, Copy, Default)]
pub(super) struct Navigation {
    pub previous: bool,
    pub next: bool,
}

impl Navigation {
    pub fn allows(self, direction: Direction) -> bool {
        match direction {
            Direction::Previous => self.previous,
            Direction::Next => self.next,
        }
    }
}

/// Stable neighbors in the visible sequence. A missing current identity has
/// no neighbors, and the ends never wrap around.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Neighbors<Id> {
    previous: Option<Id>,
    next: Option<Id>,
}

impl<Id: Copy> Neighbors<Id> {
    pub fn get(&self, direction: Direction) -> Option<Id> {
        match direction {
            Direction::Previous => self.previous,
            Direction::Next => self.next,
        }
    }

    pub fn availability(&self) -> Navigation {
        Navigation {
            previous: self.previous.is_some(),
            next: self.next.is_some(),
        }
    }
}

pub(super) fn neighbors<Id: Eq + Copy>(
    ids: impl IntoIterator<Item = Id>,
    current: Id,
) -> Neighbors<Id> {
    let mut previous = None;
    let mut ids = ids.into_iter();
    while let Some(id) = ids.next() {
        if id == current {
            return Neighbors {
                previous,
                next: ids.next(),
            };
        }
        previous = Some(id);
    }
    Neighbors {
        previous: None,
        next: None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Navigate(Direction),
    ToggleZoom,
    ZoomIn,
    ZoomOut,
}

/// Mirror the Develop defaults in the desktop keymap. Route commands before
/// egui's focus pass, while retaining normal widget navigation and editing.
pub(super) fn keyboard(ctx: &Context, canvas: Option<Id>, raw: &mut RawInput) -> Option<Command> {
    if canvas
        .is_some_and(|canvas| ctx.memory(|memory| memory.focused().is_some_and(|id| id != canvas)))
    {
        return None;
    }
    let (key, command) = raw.events.iter().find_map(|event| {
        let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = *event
        else {
            return None;
        };
        let command = if !modifiers.any() {
            match key {
                Key::ArrowLeft => Command::Navigate(Direction::Previous),
                Key::ArrowRight => Command::Navigate(Direction::Next),
                Key::Space => Command::ToggleZoom,
                _ => return None,
            }
        } else if modifiers.command && !modifiers.alt {
            match key {
                Key::Equals | Key::Plus => Command::ZoomIn,
                Key::Minus => Command::ZoomOut,
                _ => return None,
            }
        } else {
            return None;
        };
        Some((key, command))
    })?;
    raw.events.retain(|event| {
        !matches!(event, egui::Event::Key { key: event_key, .. } if *event_key == key)
            && !matches!(event, egui::Event::Text(text) if key == Key::Space && text == " ")
    });
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Modifiers;

    #[test]
    fn current_visible_ids_define_adjacent_steps_and_stop_at_ends() {
        let ids = [7, 2, 5];
        assert_eq!(neighbors(ids, 7).get(Direction::Previous), None);
        assert_eq!(neighbors(ids, 7).get(Direction::Next), Some(2));
        assert_eq!(neighbors(ids, 2).get(Direction::Previous), Some(7));
        assert_eq!(neighbors(ids, 2).get(Direction::Next), Some(5));
        assert_eq!(neighbors(ids, 5).get(Direction::Next), None);
        assert_eq!(neighbors(ids, 8).get(Direction::Previous), None);
        assert_eq!(neighbors([], 8).get(Direction::Next), None);
    }

    #[test]
    fn canvas_commands_are_consumed_before_focus_but_text_fields_keep_arrows() {
        let context = Context::default();
        let canvas = Id::new("photo");
        let field = Id::new("exposure");
        let event = egui::Event::Key {
            key: Key::ArrowRight,
            physical_key: Some(Key::ArrowRight),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut raw = RawInput {
            events: vec![event.clone()],
            ..Default::default()
        };
        context.memory_mut(|memory| memory.request_focus(field));
        assert_eq!(keyboard(&context, Some(canvas), &mut raw), None);
        assert_eq!(raw.events, vec![event]);
        context.memory_mut(|memory| memory.request_focus(canvas));
        assert_eq!(
            keyboard(&context, Some(canvas), &mut raw),
            Some(Command::Navigate(Direction::Next))
        );
        assert!(raw.events.is_empty());
    }
}
