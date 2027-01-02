//! Standard focused-grid navigation, shared by Gallery, Photos and Import.
//! Like arrows in a text field these are widget gestures, scoped to the grid.
//! Select all follows the configured app binding.
/// The configured actions and what an agent asked for.
pub(crate) use crate::agent_requests::commands::actions as asked;
use crate::keymap::{Action, InputContext, Keymap};
use egui::{Context, Key};
/// The configured actions, minus keys that a focused button or slider owns.
pub(crate) fn unowned(map: &Keymap, context: InputContext, ctx: &Context) -> Vec<Action> {
    let focused = ctx.memory(|m| m.focused().is_some());
    ctx.input(|i| {
        map.actions_for(context, i.modifiers, |key| {
            let owned = focused
                && !i.modifiers.command
                && !i.modifiers.alt
                && matches!(
                    key,
                    Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::ArrowUp
                        | Key::ArrowDown
                        | Key::Space
                        | Key::Enter
                );
            !owned && i.key_pressed(key)
        })
    })
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Step {
    By { dx: isize, dy: isize },
    Home,
    End,
    Page(isize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum GridAction {
    /// `extend` is Shift. `keep` is Ctrl (Cmd on macOS), which with Shift adds
    /// or removes a run and leaves the rest of the selection as it is.
    Move {
        to: Step,
        extend: bool,
        keep: bool,
    },
    Toggle,
    Activate,
    All,
}

const MOVES: [(Key, Step); 8] = [
    (Key::ArrowLeft, Step::By { dx: -1, dy: 0 }),
    (Key::ArrowRight, Step::By { dx: 1, dy: 0 }),
    (Key::ArrowUp, Step::By { dx: 0, dy: -1 }),
    (Key::ArrowDown, Step::By { dx: 0, dy: 1 }),
    (Key::Home, Step::Home),
    (Key::End, Step::End),
    (Key::PageUp, Step::Page(-1)),
    (Key::PageDown, Step::Page(1)),
];

pub(crate) fn read(ctx: &Context, map: &Keymap) -> Option<GridAction> {
    if ctx.text_edit_focused() || ctx.any_popup_open() || egui::Popup::is_any_open(ctx) {
        return None;
    }
    ctx.input(|i| {
        let m = i.modifiers;
        // Ctrl on macOS belongs to the system.
        if m.alt || (m.ctrl && !m.command) || (m.mac_cmd && !m.command) {
            return None;
        }
        if m.command
            && map
                .actions(InputContext::App, i)
                .contains(&Action::SelectAll)
        {
            return Some(GridAction::All);
        }
        if let Some(&(_, to)) = MOVES.iter().find(|(key, _)| i.key_pressed(*key)) {
            return Some(GridAction::Move {
                to,
                extend: m.shift,
                keep: m.command,
            });
        }
        if i.key_pressed(Key::Space) {
            Some(GridAction::Toggle)
        } else if i.key_pressed(Key::Enter) && !m.command {
            Some(GridAction::Activate)
        } else {
            None
        }
    })
}

/// Take the grid's keys out of the frame, so a focused tile does not also
/// treat Space or Enter as a click, nor an arrow as moving focus.
pub(crate) fn consume(ctx: &Context) {
    ctx.input_mut(|i| {
        i.events.retain(|event| {
            !matches!(event, egui::Event::Key { key, pressed: true, .. }
                if matches!(key, Key::Space | Key::Enter)
                    || MOVES.iter().any(|(k, _)| k == key))
        });
    });
    ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
}

/// Where a move lands in a grid of equal rows. No cursor starts at the top.
pub(crate) fn step(
    index: Option<usize>,
    count: usize,
    columns: usize,
    page: usize,
    to: Step,
) -> usize {
    let last = count.saturating_sub(1);
    let by = |i: usize, delta: isize| i.saturating_add_signed(delta).min(last);
    match (index, to) {
        (_, Step::End) => last,
        (None, _) | (_, Step::Home) => 0,
        (Some(i), Step::By { dx, dy }) => by(i, dx + dy * columns as isize),
        (Some(i), Step::Page(d)) => by(i, d * (page * columns) as isize),
    }
}

#[test]
fn navigation_clamps_ends_and_incomplete_rows() {
    let down = Step::By { dx: 0, dy: 1 };
    let up = Step::By { dx: 0, dy: -1 };
    assert_eq!(step(None, 8, 3, 2, down), 0);
    assert_eq!(step(Some(5), 8, 3, 2, down), 7);
    assert_eq!(step(Some(1), 8, 3, 2, up), 0);
    assert_eq!(step(Some(1), 40, 3, 2, Step::Page(1)), 7);
    assert_eq!(step(Some(1), 40, 3, 2, Step::End), 39);
    assert_eq!(step(None, 0, 3, 2, Step::End), 0);
}
