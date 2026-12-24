//! The gallery's rules for position and selection (#617) in grids whose items
//! are not photos of the session: files in Import, and collections (#628).
//! `Session` holds the same rules for photos.
use egui::{Context, Id, Modifiers, Response, Ui};
use std::{collections::HashSet, hash::Hash};

/// What a click, or a key that selects, does to the selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pick {
    Only,
    Toggle,
    Range,
    /// Add or remove another range and keep the rest.
    Run,
}

impl Pick {
    pub(crate) fn clicked(m: Modifiers) -> Self {
        match (m.command, m.shift) {
            (true, true) => Self::Run,
            (true, false) => Self::Toggle,
            (false, true) => Self::Range,
            (false, false) => Self::Only,
        }
    }

    /// What dragging on from the item that was clicked does.
    pub(crate) fn dragged(self) -> Self {
        match self {
            Self::Only | Self::Range => Self::Range,
            Self::Toggle | Self::Run => Self::Run,
        }
    }
}

/// An item and what selecting it selects.
pub(crate) type Item<'a, K, T> = (K, &'a [T]);

/// Where the keyboard is, and where the next range starts.
#[derive(Clone)]
pub(crate) struct Picks<K, T> {
    cursor: Option<K>,
    anchor: Option<Anchor<K, T>>,
}

#[derive(Clone)]
struct Anchor<K, T> {
    id: K,
    /// The selection before a run began here, and whether the run adds.
    run: Option<(Vec<T>, bool)>,
}

impl<K, T> Default for Picks<K, T> {
    fn default() -> Self {
        Self {
            cursor: None,
            anchor: None,
        }
    }
}

impl<K: Copy + PartialEq, T: Copy + Eq + Hash> Picks<K, T> {
    pub(crate) fn cursor(&self) -> Option<K> {
        self.cursor
    }

    /// Move the cursor alone. The next range starts there.
    pub(crate) fn set_cursor(&mut self, id: Option<K>) {
        self.cursor = id;
        self.anchor = None;
    }

    /// The selection after picking `to`, which becomes the cursor.
    pub(crate) fn pick(
        &mut self,
        how: Pick,
        picked: &[T],
        order: &[Item<'_, K, T>],
        to: K,
    ) -> Vec<T> {
        let at = |id: K| order.iter().position(|(x, _)| *x == id);
        let Some(b) = at(to) else {
            return picked.to_vec();
        };
        let have: HashSet<T> = picked.iter().copied().collect();
        let held = |i: usize| held(order[i].1, &have);
        let range = |a: usize| {
            order[a.min(b)..=a.max(b)]
                .iter()
                .flat_map(|(_, members)| members.iter().copied())
        };
        self.anchor.take_if(|a| at(a.id).is_none());
        let start = self.anchor.as_ref().map(|a| a.id).or(self.cursor);
        let start = start.and_then(at);
        self.cursor = Some(to);
        let run = match (how, start) {
            (Pick::Range, Some(a)) => {
                self.anchor = Some(Anchor {
                    id: order[a].0,
                    run: None,
                });
                return merge(&[], range(a), true);
            }
            (Pick::Only | Pick::Range, _) => {
                self.anchor = Some(Anchor { id: to, run: None });
                return merge(&[], range(b), true);
            }
            (Pick::Toggle, _) | (Pick::Run, None) => {
                self.anchor = Some(Anchor { id: to, run: None });
                return merge(picked, range(b), !held(b));
            }
            (Pick::Run, Some(a)) => {
                let run = match self.anchor.take() {
                    // Repeat what was last done to that item.
                    Some(anchor) => anchor
                        .run
                        .unwrap_or_else(|| (picked.to_vec(), held(a) || order[a].1.is_empty())),
                    None => (picked.to_vec(), !held(a)),
                };
                (a, run)
            }
        };
        let (a, (base, add)) = run;
        let next = merge(&base, range(a), add);
        self.anchor = Some(Anchor {
            id: order[a].0,
            run: Some((base, add)),
        });
        next
    }
}

/// An item counts as selected when everything in it is.
pub(crate) fn held<T: Eq + Hash>(members: &[T], picked: &HashSet<T>) -> bool {
    !members.is_empty() && members.iter().all(|x| picked.contains(x))
}

fn merge<T: Copy + Eq + Hash>(base: &[T], range: impl Iterator<Item = T>, add: bool) -> Vec<T> {
    if add {
        let mut seen = HashSet::new();
        let all = base.iter().copied().chain(range);
        all.filter(|x| seen.insert(*x)).collect()
    } else {
        let gone: HashSet<T> = range.collect();
        base.iter().copied().filter(|x| !gone.contains(x)).collect()
    }
}

/// Keyboard focus and the cursor are one position. This is the tile that has
/// focus, or last asked for it, and the item whose tile should take it next.
#[derive(Clone)]
pub(crate) struct Focus<K> {
    tile: Option<Id>,
    pub(crate) want: Option<K>,
}

impl<K> Default for Focus<K> {
    fn default() -> Self {
        Self {
            tile: None,
            want: None,
        }
    }
}

impl<K: PartialEq> Focus<K> {
    /// Whether the keyboard is free for grid keys: nothing is focused, or one
    /// of the tiles is.
    pub(crate) fn owns_keys(&self, ctx: &Context) -> bool {
        ctx.memory(|m| m.focused())
            .is_none_or(|id| Some(id) == self.tile)
    }

    pub(crate) fn on_tile(&self, ctx: &Context) -> bool {
        self.tile.is_some() && ctx.memory(|m| m.focused()) == self.tile
    }

    pub(crate) fn take(&mut self, response: &Response) {
        self.tile = Some(response.id);
        response.request_focus();
    }

    /// Call for each tile drawn. True when Tab or a screen reader moved focus
    /// here, so the cursor should follow.
    pub(crate) fn sync(&mut self, ui: &Ui, response: &Response, id: K) -> bool {
        if ui.input(|i| i.pointer.any_pressed()) {
            self.want = None;
        }
        let mut arrived = false;
        // `has_focus` says no while the window is in the background.
        let focused = |response: &Response| ui.memory(|m| m.has_focus(response.id));
        if self.want.as_ref() == Some(&id) {
            self.want = None;
            self.take(response);
        } else if focused(response) && self.tile != Some(response.id) {
            self.tile = Some(response.id);
            arrived = true;
        }
        if focused(response) {
            crate::v2_focus::outlined(ui.ctx(), response.id);
            let filter = egui::EventFilter {
                tab: false,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
        }
        arrived
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: [Item<'static, char, u8>; 5] = [
        ('a', &[1, 2]),
        ('b', &[3]),
        ('c', &[]),
        ('d', &[4, 5]),
        ('e', &[6]),
    ];

    struct Grid(Picks<char, u8>, Vec<u8>);
    impl Grid {
        fn new() -> Self {
            Self(Picks::default(), vec![])
        }
        fn pick(&mut self, how: Pick, to: char) -> &[u8] {
            self.1 = self.0.pick(how, &self.1, &ITEMS, to);
            &self.1
        }
    }

    #[test]
    fn moving_keeps_the_selection_and_starts_the_next_range() {
        let mut g = Grid::new();
        assert_eq!(g.pick(Pick::Only, 'a'), [1, 2]);
        g.0.set_cursor(Some('d'));
        assert_eq!(g.1, [1, 2]);
        assert_eq!(g.pick(Pick::Range, 'e'), [4, 5, 6]);
        assert_eq!(g.pick(Pick::Range, 'b'), [3, 4, 5]);
        assert_eq!(g.0.cursor(), Some('b'));
    }

    #[test]
    fn a_run_adds_or_removes_and_gives_back_what_it_passed() {
        let mut g = Grid::new();
        g.pick(Pick::Only, 'a');
        g.0.set_cursor(Some('b'));
        assert_eq!(g.pick(Pick::Run, 'e'), [1, 2, 3, 4, 5, 6]);
        assert_eq!(g.pick(Pick::Run, 'd'), [1, 2, 3, 4, 5]);
        g.0.set_cursor(Some('d'));
        assert_eq!(g.pick(Pick::Run, 'b'), [1, 2]);
        // Straight after a toggle it repeats what that did.
        assert_eq!(g.pick(Pick::Toggle, 'a'), [] as [u8; 0]);
        g.pick(Pick::Toggle, 'e');
        assert_eq!(g.pick(Pick::Run, 'd'), [6, 4, 5]);
        g.pick(Pick::Toggle, 'e');
        assert_eq!(g.pick(Pick::Run, 'd'), [] as [u8; 0]);
    }

    #[test]
    fn an_item_with_nothing_in_it_only_moves_the_cursor() {
        let mut g = Grid::new();
        assert!(g.pick(Pick::Toggle, 'c').is_empty());
        assert_eq!(g.0.cursor(), Some('c'));
        assert_eq!(g.pick(Pick::Run, 'd'), [4, 5]);
    }

    #[test]
    fn a_start_or_target_that_is_gone_is_harmless() {
        let mut g = Grid::new();
        assert_eq!(g.pick(Pick::Range, 'b'), [3]);
        g.0.set_cursor(Some('z'));
        assert_eq!(g.pick(Pick::Run, 'e'), [3, 6]);
        g.0.set_cursor(Some('z'));
        assert_eq!(g.pick(Pick::Range, 'd'), [4, 5]);
        assert_eq!(g.pick(Pick::Only, 'z'), [4, 5]);
    }

    #[test]
    fn a_partly_selected_item_is_completed_first() {
        let mut g = Grid::new();
        g.1 = vec![4];
        assert_eq!(g.pick(Pick::Toggle, 'd'), [4, 5]);
        assert_eq!(g.pick(Pick::Toggle, 'd'), [] as [u8; 0]);
    }
}
