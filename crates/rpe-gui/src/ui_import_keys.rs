//! The gallery's keys in the Import grid (#628). They highlight photos, and
//! Enter checks or unchecks. Only checks decide what is imported.
use super::*;
use crate::keymap::grid::{step, GridAction, Step};

/// Returns the photo the keyboard is now on.
pub(super) fn keyboard(
    h: &mut Highlights,
    ov: &mut ImportOverlay,
    layout: &groups::Layout,
    (cols, page): (usize, usize),
    cmd: GridAction,
) -> Option<usize> {
    let indices: Vec<_> = layout
        .order
        .iter()
        .enumerate()
        .filter_map(|(pos, &i)| (!ov.rows[i].0.already_imported).then_some(pos))
        .collect();
    let order: Vec<_> = indices.iter().map(|&p| layout.order[p]).collect();
    let first = *order.first()?;
    let cursor = h.picks.cursor().filter(|i| order.contains(i));
    let at = cursor.unwrap_or(first);
    match cmd {
        GridAction::All => {
            h.ids = order;
            h.picks.set_cursor(Some(at));
            return None;
        }
        GridAction::Toggle => h.pick(Pick::Toggle, &order, at),
        GridAction::Activate => {
            // The same as a click on the checkbox there.
            h.toggle(ov, at);
            if cursor.is_none() {
                h.picks.set_cursor(Some(at));
            }
        }
        GridAction::Move { to, extend, keep } => {
            let pos = cursor.and_then(|id| layout.order.iter().position(|&v| v == id));
            let aim = step(pos, layout.order.len(), cols, page, to);
            let i = layout.order[land(&indices, pos, aim, to)];
            h.drag = None;
            match (extend, keep) {
                (false, _) => h.picks.set_cursor(Some(i)),
                (true, false) => h.pick(Pick::Range, &order, i),
                (true, true) => h.pick(Pick::Run, &order, i),
            }
            return Some(i);
        }
    }
    Some(at)
}

/// The nearest photo that can be imported, onwards from where a move aims.
fn land(order: &[usize], cursor: Option<usize>, target: usize, to: Step) -> usize {
    let (first, last) = (order[0], order[order.len() - 1]);
    let forward = match to {
        Step::By { dx, dy } => dx + dy > 0,
        Step::Page(d) => d > 0,
        Step::Home => true,
        Step::End => false,
    };
    if cursor.is_none() && to != Step::End {
        first
    } else if forward {
        let next = order.iter().copied().find(|&n| n >= target);
        next.unwrap_or(last)
    } else {
        let next = order.iter().rev().copied().find(|&n| n <= target);
        next.unwrap_or(first)
    }
}
