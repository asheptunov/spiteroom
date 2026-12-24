//! Standard focused-grid navigation, shared by Gallery and Import. Like
//! arrows in a text field these are widget gestures, scoped to the grid.
//! Select all follows the configured app binding.
use super::{Action, InputContext, Keymap};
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
pub(crate) enum GridAction {
    Move { dx: isize, dy: isize, extend: bool },
    Toggle,
    Activate,
    All,
}

pub(crate) fn read(ctx: &Context, map: &Keymap) -> Option<GridAction> {
    if ctx.text_edit_focused() || ctx.any_popup_open() || egui::Popup::is_any_open(ctx) {
        return None;
    }
    ctx.input(|i| {
        if i.modifiers.command || i.modifiers.alt || i.modifiers.ctrl || i.modifiers.mac_cmd {
            return map
                .actions(InputContext::App, i)
                .contains(&Action::SelectAll)
                .then_some(GridAction::All);
        }
        for (key, dx, dy) in [
            (Key::ArrowLeft, -1, 0),
            (Key::ArrowRight, 1, 0),
            (Key::ArrowUp, 0, -1),
            (Key::ArrowDown, 0, 1),
        ] {
            if i.key_pressed(key) {
                return Some(GridAction::Move {
                    dx,
                    dy,
                    extend: i.modifiers.shift,
                });
            }
        }
        if i.key_pressed(Key::Space) {
            Some(GridAction::Toggle)
        } else if i.key_pressed(Key::Enter) {
            Some(GridAction::Activate)
        } else {
            None
        }
    })
}

pub(crate) fn step(
    index: Option<usize>,
    count: usize,
    columns: usize,
    dx: isize,
    dy: isize,
) -> usize {
    index.map_or(0, |i| {
        i.saturating_add_signed(dx + dy * columns as isize)
            .min(count.saturating_sub(1))
    })
}
#[test]
fn navigation_clamps_ends_and_incomplete_rows() {
    assert_eq!(step(None, 8, 3, 1, 0), 0);
    assert_eq!(step(Some(5), 8, 3, 0, 1), 7);
    assert_eq!(step(Some(1), 8, 3, 0, -1), 0);
}
