use super::*;
pub(super) fn keyboard(
    h: &mut Highlights,
    ov: &mut ImportOverlay,
    cols: usize,
    cmd: crate::keymap::grid::GridAction,
) -> Option<usize> {
    use crate::keymap::grid::{step, GridAction};
    let eligible: Vec<_> = ov
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, (c, _))| (!c.already_imported).then_some(i))
        .collect();
    let first = *eligible.first()?;
    let cursor = h.cursor.filter(|i| eligible.contains(i));
    let at = cursor.unwrap_or(first);
    match cmd {
        GridAction::All => {
            h.ids = eligible.into_iter().collect();
            h.anchor = Some(first);
            h.cursor = Some(at);
            return None;
        }
        GridAction::Toggle => {
            if !h.ids.remove(&at) {
                h.ids.insert(at);
            }
            h.anchor = Some(at);
            h.cursor = Some(at);
        }
        GridAction::Activate => {
            h.toggle(
                ov,
                if h.ids.contains(&at) {
                    at
                } else {
                    h.ids.first().copied().unwrap_or(at)
                },
            );
        }
        GridAction::Move { dx, dy, extend } => {
            let target = step(cursor, ov.rows.len(), cols, dx, dy);
            let i = if cursor.is_none() {
                first
            } else if dx + dy > 0 {
                eligible
                    .iter()
                    .copied()
                    .find(|&n| n >= target)
                    .unwrap_or(*eligible.last()?)
            } else {
                eligible
                    .iter()
                    .copied()
                    .rev()
                    .find(|&n| n <= target)
                    .unwrap_or(first)
            };
            if !extend {
                h.anchor = Some(i);
            }
            let a = *h.anchor.get_or_insert(at);
            h.ids = eligible
                .into_iter()
                .filter(|n| (a.min(i)..=a.max(i)).contains(n))
                .collect();
            h.cursor = Some(i);
            h.drag = None;
            return Some(i);
        }
    }
    Some(at)
}
