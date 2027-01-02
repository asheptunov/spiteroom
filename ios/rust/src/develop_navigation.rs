use super::keyboard::{self, Action, Bindings, InputContext};
use eframe::egui::{Context, Id, RawInput};

pub(super) use super::canvas_input::Direction;
use super::cull::Cull;

/// The currently available steps are derived from the visible gallery order.
#[derive(Clone, Copy, Default)]
pub(super) struct Navigation {
    pub previous: bool,
    pub next: bool,
}

/// Stable neighbors in the visible sequence. A missing current identity has
/// no neighbors, and the ends never wrap around.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Neighbors<Id> {
    previous: Option<Id>,
    next: Option<Id>,
}

impl<Id: Copy> Neighbors<Id> {
    #[cfg(test)]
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
    BrushSmaller,
    BrushLarger,
    Cull(Cull),
    Undo,
    Redo,
}

/// Mirror the Develop defaults in the desktop keymap. Route commands before
/// egui's focus pass, while retaining normal widget navigation and editing.
pub(super) fn keyboard(
    ctx: &Context,
    canvas: Option<Id>,
    raw: &mut RawInput,
    brushing: bool,
    cropping: bool,
    map: &Bindings,
) -> Vec<Command> {
    let mut commands = Vec::new();
    let allowed = !keyboard::popup_or_modal_open(ctx)
        && !ctx.text_edit_focused()
        && ctx.memory(|memory| memory.focused().is_none_or(|id| Some(id) == canvas));
    keyboard::take_actions(
        &mut raw.events,
        map,
        if cropping {
            InputContext::Crop
        } else {
            InputContext::Develop
        },
        allowed,
        |action, _repeat| {
            let command = match action {
                Action::NavigatePrevious => Command::Navigate(Direction::Previous),
                Action::NavigateNext => Command::Navigate(Direction::Next),
                Action::ToggleZoom => Command::ToggleZoom,
                Action::ZoomIn => Command::ZoomIn,
                Action::ZoomOut => Command::ZoomOut,
                Action::BrushSmaller if brushing => Command::BrushSmaller,
                Action::BrushLarger if brushing => Command::BrushLarger,
                Action::Undo if !cropping => Command::Undo,
                Action::Redo if !cropping => Command::Redo,
                _ => {
                    let Some(change) = Cull::from_action(action) else {
                        return false;
                    };
                    Command::Cull(change)
                }
            };
            commands.push(command);
            true
        },
    );
    commands
}

pub(super) fn step_sequence<Id: Eq + Copy>(
    ids: &[Id],
    current: Id,
    directions: impl IntoIterator<Item = Direction>,
) -> Option<Id> {
    let initial = ids.iter().position(|id| *id == current)?;
    let mut index = initial;
    for direction in directions {
        index = match direction {
            Direction::Previous => index.saturating_sub(1),
            Direction::Next => (index + 1).min(ids.len() - 1),
        };
    }
    (index != initial).then(|| ids[index])
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Key, Modifiers};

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
        assert_eq!(
            keyboard(
                &context,
                Some(canvas),
                &mut raw,
                false,
                false,
                &Bindings::default()
            ),
            vec![]
        );
        assert_eq!(raw.events, vec![event]);
        context.memory_mut(|memory| memory.request_focus(canvas));
        assert_eq!(
            keyboard(
                &context,
                Some(canvas),
                &mut raw,
                false,
                false,
                &Bindings::default()
            ),
            vec![Command::Navigate(Direction::Next)]
        );
        assert!(raw.events.is_empty());
    }
    #[test]
    fn develop_raw_shortcuts_wait_for_persistent_popup_to_close() {
        let ctx = Context::default();
        let canvas = Id::new("canvas");
        ctx.memory_mut(|memory| memory.request_focus(canvas));
        let map = Bindings::default();
        let event = egui::Event::Key {
            key: Key::ArrowRight,
            physical_key: Some(Key::ArrowRight),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let popup = Id::new("develop-popup");
        egui::Popup::open_id(&ctx, popup);
        assert!(!ctx.any_popup_open());
        let mut raw = RawInput {
            events: vec![event.clone()],
            ..Default::default()
        };
        assert!(keyboard(&ctx, Some(canvas), &mut raw, false, false, &map).is_empty());
        assert_eq!(raw.events, vec![event]);
        egui::Popup::close_id(&ctx, popup);
        assert_eq!(
            keyboard(&ctx, Some(canvas), &mut raw, false, false, &map),
            vec![Command::Navigate(Direction::Next)]
        );
    }

    #[test]
    fn brush_character_keys_are_scoped_to_the_canvas_and_brush_tool() {
        let context = Context::default();
        let canvas = Id::new("canvas");
        context.memory_mut(|memory| memory.request_focus(canvas));
        let mut raw = RawInput {
            events: vec![egui::Event::Text("[".into()), egui::Event::Text("]".into())],
            ..Default::default()
        };
        assert!(keyboard(
            &context,
            Some(canvas),
            &mut raw,
            false,
            false,
            &Bindings::default()
        )
        .is_empty());
        assert_eq!(
            keyboard(
                &context,
                Some(canvas),
                &mut raw,
                true,
                false,
                &Bindings::default()
            ),
            vec![Command::BrushSmaller, Command::BrushLarger]
        );
        assert!(raw.events.is_empty());
        raw.events.push(egui::Event::Text("[".into()));
        context.memory_mut(|memory| memory.request_focus(Id::new("field")));
        assert!(keyboard(
            &context,
            Some(canvas),
            &mut raw,
            true,
            false,
            &Bindings::default()
        )
        .is_empty());
        assert_eq!(raw.events.len(), 1);
    }

    #[test]
    fn metadata_shortcuts_consume_keys_and_text_once_only_with_canvas_focus() {
        use rpe_catalog::{ColorLabel, Flag};
        let context = Context::default();
        let canvas = Id::new("canvas");
        let key = egui::Event::Key {
            key: Key::Num4,
            physical_key: Some(Key::Num4),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let events = vec![
            key,
            egui::Event::Text("4".into()),
            egui::Event::Text("p".into()),
            egui::Event::Text("6".into()),
        ];
        let mut raw = RawInput {
            events: events.clone(),
            ..Default::default()
        };
        context.memory_mut(|memory| memory.request_focus(Id::new("field")));
        assert!(keyboard(
            &context,
            Some(canvas),
            &mut raw,
            false,
            false,
            &Bindings::default()
        )
        .is_empty());
        assert_eq!(raw.events, events);
        context.memory_mut(|memory| memory.request_focus(canvas));
        assert_eq!(
            keyboard(
                &context,
                Some(canvas),
                &mut raw,
                false,
                false,
                &Bindings::default()
            ),
            [
                Command::Cull(Cull::Rating(4)),
                Command::Cull(Cull::Flag(Flag::Pick)),
                Command::Cull(Cull::Label(ColorLabel::Red))
            ]
        );
        assert!(raw.events.is_empty());
    }

    #[test]
    fn batches_preserve_repeats_and_stop_after_focus_changes() {
        let context = Context::default();
        let canvas = Id::new("canvas");
        context.memory_mut(|memory| memory.request_focus(canvas));
        let key = |key| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut raw = RawInput {
            events: vec![
                key(Key::ArrowRight),
                key(Key::ArrowRight),
                key(Key::Tab),
                key(Key::ArrowLeft),
            ],
            ..Default::default()
        };
        assert_eq!(
            keyboard(
                &context,
                Some(canvas),
                &mut raw,
                false,
                false,
                &Bindings::default()
            ),
            vec![Command::Navigate(Direction::Next); 2]
        );
        assert_eq!(raw.events, vec![key(Key::Tab), key(Key::ArrowLeft)]);
        assert_eq!(
            step_sequence(&[1, 2, 3, 4], 1, [Direction::Next, Direction::Next]),
            Some(3)
        );
        assert_eq!(
            step_sequence(&[1, 2, 3], 3, [Direction::Next, Direction::Previous]),
            Some(2)
        );
        let pointer = egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        };
        raw.events = vec![pointer.clone(), key(Key::ArrowRight)];
        assert!(keyboard(
            &context,
            Some(canvas),
            &mut raw,
            false,
            false,
            &Bindings::default()
        )
        .is_empty());
        assert_eq!(raw.events, vec![pointer, key(Key::ArrowRight)]);
    }
}
