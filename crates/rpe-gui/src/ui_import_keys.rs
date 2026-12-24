use super::*;
pub(super) fn keyboard(
    h: &mut Highlights,
    ov: &mut ImportOverlay,
    (cols, page): (usize, usize),
    cmd: crate::keymap::grid::GridAction,
) -> Option<usize> {
    use crate::keymap::grid::{step, GridAction, Step};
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
        GridAction::Move { to, extend, keep } => {
            let target = step(cursor, ov.rows.len(), cols, page, to);
            let forward = match to {
                Step::By { dx, dy } => dx + dy > 0,
                Step::Page(d) => d > 0,
                Step::Home => true,
                Step::End => false,
            };
            let i = if cursor.is_none() && to != Step::End {
                first
            } else if forward {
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
            h.cursor = Some(i);
            h.drag = None;
            if keep && !extend {
                return Some(i);
            }
            if !extend {
                h.anchor = Some(i);
            }
            let a = *h.anchor.get_or_insert(at);
            if !keep {
                h.ids.clear();
            }
            h.ids.extend(
                eligible
                    .into_iter()
                    .filter(|n| (a.min(i)..=a.max(i)).contains(n)),
            );
            return Some(i);
        }
    }
    Some(at)
}
