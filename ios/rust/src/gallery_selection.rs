//! Explicit multi-selection mode. Photo identities survive a grid reorder.
use std::{collections::HashSet, hash::Hash};

pub struct Selection<Id> {
    active: bool,
    selected: HashSet<Id>,
}

impl<Id: Eq + Hash> Default for Selection<Id> {
    fn default() -> Self {
        Self {
            active: false,
            selected: HashSet::new(),
        }
    }
}

impl<Id: Eq + Hash> Selection<Id> {
    pub fn active(&self) -> bool {
        self.active
    }

    pub fn enter(&mut self) {
        self.active = true;
    }

    pub fn done(&mut self) {
        self.active = false;
        self.selected.clear();
    }

    pub fn toggle(&mut self, id: Id) {
        if self.active && !self.selected.remove(&id) {
            self.selected.insert(id);
        }
    }

    pub fn contains(&self, id: &Id) -> bool {
        self.selected.contains(id)
    }

    pub fn retain(&mut self, visible: impl FnMut(&Id) -> bool) {
        self.selected.retain(visible);
    }

    pub fn ids(&self) -> impl Iterator<Item = &Id> {
        self.selected.iter()
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_selection_mode_is_toggleable_and_done_clears() {
        let mut selection = Selection::default();
        selection.toggle(10);
        assert_eq!(selection.len(), 0);
        selection.enter();
        selection.toggle(10);
        selection.toggle(20);
        assert!(selection.contains(&10));
        assert!(selection.contains(&20));
        selection.toggle(10);
        assert_eq!(selection.len(), 1);
        assert!(!selection.contains(&10));
        selection.done();
        assert!(!selection.active());
        assert_eq!(selection.len(), 0);
    }
}
