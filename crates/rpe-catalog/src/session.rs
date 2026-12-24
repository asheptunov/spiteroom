//! Headless application/session state. This models the "stages of the
//! interface" (modules like Library and Develop) and the current selection,
//! entirely decoupled from any view. A GUI — or the CLI — drives this and reads
//! back state; it owns no rendering or widget concerns.

use std::collections::HashSet;

use rpe_core::DevelopSettings;

use crate::error::Result;
use crate::model::{Asset, AssetId};
use crate::store::Catalog;

/// The interface "modules" — analogous to Lightroom's Library/Develop. More
/// (Map, Print, Export…) can be added without touching the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Module {
    /// Browse, cull, organize the catalog.
    #[default]
    Library,
    /// Adjust develop settings for the active photo.
    Develop,
}

/// A working session over a catalog: which module is active, what's selected,
/// and which asset is the focus of single-image operations.
pub struct Session {
    pub catalog: Catalog,
    module: Module,
    selection: Vec<AssetId>,
    active: Option<AssetId>,
    /// The pivot for Shift+click range selection — the last asset that started
    /// a fresh selection (plain click, toggle-in, or range endpoint anchor).
    anchor: Option<Anchor>,
    /// Where the keyboard is in a list of photos. Independent of the
    /// selection, so it survives deselecting (#602).
    cursor: Option<AssetId>,
}

struct Anchor {
    id: AssetId,
    /// The selection before a Cmd/Ctrl+Shift range began here, and whether the
    /// range adds to it or takes away.
    run: Option<(Vec<AssetId>, bool)>,
}

impl Anchor {
    fn at(id: AssetId) -> Self {
        Self { id, run: None }
    }
}

impl Session {
    pub fn new(catalog: Catalog) -> Self {
        Session {
            catalog,
            module: Module::default(),
            selection: Vec::new(),
            active: None,
            anchor: None,
            cursor: None,
        }
    }

    pub fn module(&self) -> Module {
        self.module
    }

    /// Switch modules. Entering Develop with a selection but no active photo
    /// promotes the first selected asset to active. Opening and leaving a
    /// photo put the cursor on the photo last shown.
    pub fn enter_module(&mut self, module: Module) {
        let changed = self.module != module;
        self.module = module;
        if module == Module::Develop && self.active.is_none() {
            self.active = self.selection.first().copied();
        }
        if changed {
            self.cursor = self.active.or(self.cursor);
            if module == Module::Library && self.active.is_some_and(|id| !self.is_selected(id)) {
                self.active = self.selection.first().copied();
            }
        }
    }

    pub fn cursor(&self) -> Option<AssetId> {
        self.cursor
    }

    /// Move the cursor alone. The selection is left as it is, and the next
    /// range starts at the cursor.
    pub fn set_cursor(&mut self, id: Option<AssetId>) {
        self.cursor = id;
        self.anchor = None;
    }

    /// Change the photo single-image operations focus on, without touching the
    /// selection or the cursor.
    pub fn set_primary(&mut self, id: Option<AssetId>) {
        self.active = id;
    }

    pub fn selection(&self) -> &[AssetId] {
        &self.selection
    }

    /// Is `id` part of the current multi-selection? Drives grid/filmstrip
    /// highlight and which assets batch cull actions apply to.
    pub fn is_selected(&self, id: AssetId) -> bool {
        self.selection.contains(&id)
    }

    /// How many assets are currently selected.
    pub fn selection_len(&self) -> usize {
        self.selection.len()
    }

    /// Replace the current selection. The cursor stays where it is when it is
    /// part of it, else moves to the first item, and that photo becomes active.
    /// The first item anchors the next range. Selecting nothing keeps the
    /// cursor.
    pub fn select(&mut self, ids: impl IntoIterator<Item = AssetId>) {
        self.selection = ids.into_iter().collect();
        self.active = self
            .cursor
            .filter(|id| self.selection.contains(id))
            .or_else(|| self.selection.first().copied());
        self.anchor = self.selection.first().copied().map(Anchor::at);
        self.cursor = self.active.or(self.cursor);
    }

    /// Plain click: the selection becomes exactly `[id]`, which is both the
    /// active (primary) photo and the anchor for a subsequent Shift+click.
    pub fn select_single(&mut self, id: AssetId) {
        self.selection = vec![id];
        self.active = Some(id);
        self.anchor = Some(Anchor::at(id));
        self.cursor = Some(id);
    }

    /// Cmd/Ctrl+click: toggle `id` in the selection. Adding it makes it the
    /// active photo and the new anchor; removing the active photo moves active
    /// to the last remaining selected asset (or clears it when none remain).
    pub fn toggle_selected(&mut self, id: AssetId) {
        if let Some(pos) = self.selection.iter().position(|&x| x == id) {
            self.selection.remove(pos);
            if self.active == Some(id) {
                self.active = self.selection.last().copied();
            }
        } else {
            self.selection.push(id);
            self.active = Some(id);
        }
        self.anchor = Some(Anchor::at(id));
        self.cursor = Some(id);
    }

    /// Shift+click: select the inclusive range between the anchor and `id`
    /// using the caller-supplied visible order. An anchor that is missing or
    /// hidden gives way to the cursor. Falls back to a single-select when
    /// neither endpoint pair is visible.
    /// `id` becomes active; the anchor is preserved so repeated Shift+clicks
    /// grow or shrink the range from the same pivot.
    pub fn select_range(&mut self, ordered: &[AssetId], id: AssetId) {
        let position = |x: AssetId| ordered.iter().position(|&o| o == x);
        let from = [self.anchor.as_ref().map(|a| a.id), self.cursor, self.active]
            .into_iter()
            .flatten()
            .find_map(|x| Some((x, position(x)?)));
        let (Some((anchor, a)), Some(b)) = (from, position(id)) else {
            self.select_single(id);
            return;
        };
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.selection = ordered[lo..=hi].to_vec();
        self.active = Some(id);
        self.anchor = Some(Anchor::at(anchor));
        self.cursor = Some(id);
    }

    /// Cmd/Ctrl+Shift: add another range to the selection, or take one out of
    /// it. A range that continues from an anchor does what was last done to
    /// that photo. One that starts at the cursor flips the photo there.
    /// Repeated calls from the same anchor grow or shrink the same range.
    pub fn extend_range(&mut self, ordered: &[AssetId], id: AssetId) {
        let position = |x: AssetId| ordered.iter().position(|&o| o == x);
        let anchor = self.anchor.take().filter(|a| position(a.id).is_some());
        let anchor = anchor.or_else(|| {
            let id = self.cursor.filter(|&x| position(x).is_some())?;
            let run = Some((self.selection.clone(), !self.is_selected(id)));
            Some(Anchor { id, run })
        });
        let (Some(anchor), Some(b)) = (anchor, position(id)) else {
            self.toggle_selected(id);
            return;
        };
        let a = position(anchor.id).unwrap_or(b);
        let range = &ordered[a.min(b)..=a.max(b)];
        let (base, add) = anchor
            .run
            .unwrap_or_else(|| (self.selection.clone(), self.is_selected(anchor.id)));
        self.selection = if add {
            let have: HashSet<_> = base.iter().copied().collect();
            let new = range.iter().filter(|x| !have.contains(x));
            base.iter().chain(new).copied().collect()
        } else {
            let gone: HashSet<_> = range.iter().copied().collect();
            base.iter().filter(|x| !gone.contains(x)).copied().collect()
        };
        self.active = [Some(id), self.active]
            .into_iter()
            .flatten()
            .find(|x| self.selection.contains(x))
            .or_else(|| self.selection.last().copied());
        self.cursor = Some(id);
        self.anchor = Some(Anchor {
            id: anchor.id,
            run: Some((base, add)),
        });
    }

    /// Select every visible asset (Cmd/Ctrl+A). The cursor stays put and its
    /// photo stays active; the anchor is preserved when it is still visible.
    pub fn select_all(&mut self, ordered: &[AssetId]) {
        self.selection = ordered.to_vec();
        self.cursor = self
            .cursor
            .filter(|id| ordered.contains(id))
            .or_else(|| ordered.first().copied());
        self.active = self.cursor;
        let anchor = self.anchor.take().map(|a| a.id);
        self.anchor = anchor
            .filter(|x| ordered.contains(x))
            .or(self.active)
            .map(Anchor::at);
    }

    /// Collapse a multi-selection back to just the active photo (Esc). The
    /// active photo stays focused and selected and becomes the anchor; with no
    /// active photo the selection empties.
    pub fn clear_selection(&mut self) {
        self.selection = self.active.into_iter().collect();
        self.anchor = self.active.map(Anchor::at);
    }

    pub fn active_id(&self) -> Option<AssetId> {
        self.active
    }

    pub fn set_active(&mut self, id: AssetId) {
        self.active = Some(id);
        self.cursor = Some(id);
        if !self.selection.contains(&id) {
            self.selection = vec![id];
            self.anchor = Some(Anchor::at(id));
        }
    }

    /// Load the active asset from the catalog, if any.
    pub fn active_asset(&self) -> Result<Option<Asset>> {
        match self.active {
            Some(id) => self.catalog.get(id),
            None => Ok(None),
        }
    }

    /// Update develop settings for the active asset (Develop module action).
    pub fn update_active_develop(&self, settings: &DevelopSettings) -> Result<()> {
        if let Some(id) = self.active {
            self.catalog.update_develop(id, settings)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session::new(Catalog::open_in_memory().unwrap())
    }

    // The visible order the grid/filmstrip would pass in.
    const ORDER: [AssetId; 5] = [10, 20, 30, 40, 50];

    #[test]
    fn plain_click_selects_one_and_sets_active_and_anchor() {
        let mut s = session();
        s.select_single(30);
        assert_eq!(s.selection(), &[30]);
        assert_eq!(s.active_id(), Some(30));
        assert!(s.is_selected(30));
        assert!(!s.is_selected(20));
    }

    #[test]
    fn a_moved_cursor_starts_the_next_range_and_leaves_the_selection() {
        let mut s = session();
        s.select_range(&ORDER, 10);
        s.select_range(&ORDER, 20);
        s.set_cursor(Some(40));
        assert_eq!(s.selection(), &[10, 20]);
        s.select_range(&ORDER, 50);
        assert_eq!(s.selection(), &[40, 50]);
        // The same start again: the range shrinks and flips over it.
        s.select_range(&ORDER, 30);
        assert_eq!(s.selection(), &[30, 40]);
    }

    #[test]
    fn a_run_adds_or_removes_and_keeps_the_rest() {
        let mut s = session();
        s.select_single(10);
        s.set_cursor(Some(30));
        s.extend_range(&ORDER, 50);
        assert_eq!(s.selection(), &[10, 30, 40, 50]);
        s.extend_range(&ORDER, 40);
        assert_eq!(s.selection(), &[10, 30, 40]);
        assert_eq!((s.active_id(), s.cursor()), (Some(40), Some(40)));
        // From a selected photo it removes, and gives back what it passes.
        s.set_cursor(Some(40));
        s.extend_range(&ORDER, 10);
        assert_eq!(s.selection(), &[] as &[AssetId]);
        assert_eq!((s.active_id(), s.cursor()), (None, Some(10)));
        s.extend_range(&ORDER, 30);
        assert_eq!((s.selection(), s.active_id()), (&[10][..], Some(10)));
        // It repeats what was last done to one photo.
        s.toggle_selected(50);
        s.extend_range(&ORDER, 40);
        assert_eq!(s.selection(), &[10, 50, 40]);
        s.toggle_selected(50);
        s.extend_range(&ORDER, 40);
        assert_eq!(s.selection(), &[10]);
    }

    #[test]
    fn a_run_without_a_visible_start_toggles_one_photo() {
        let mut s = session();
        s.extend_range(&ORDER, 30);
        assert_eq!(s.selection(), &[30]);
        s.select_single(99);
        s.extend_range(&ORDER, 30);
        assert_eq!(s.selection(), &[99, 30]);
        // A target that is not visible.
        s.extend_range(&ORDER, 77);
        assert_eq!(s.selection(), &[99, 30, 77]);
    }

    #[test]
    fn cmd_click_toggles_membership_and_updates_active() {
        let mut s = session();
        s.select_single(20);
        s.toggle_selected(40); // add
        assert_eq!(s.selection(), &[20, 40]);
        assert_eq!(s.active_id(), Some(40));

        s.toggle_selected(20); // remove a non-active member
        assert_eq!(s.selection(), &[40]);
        assert_eq!(s.active_id(), Some(40));

        s.toggle_selected(40); // remove the active member -> active falls back
        assert!(s.selection().is_empty());
        assert_eq!(s.active_id(), None);
    }

    #[test]
    fn shift_click_selects_the_inclusive_range_from_the_anchor() {
        let mut s = session();
        s.select_single(20); // anchor = 20
        s.select_range(&ORDER, 40);
        assert_eq!(s.selection(), &[20, 30, 40]);
        assert_eq!(s.active_id(), Some(40));
    }

    #[test]
    fn shift_click_works_when_the_range_runs_backwards() {
        let mut s = session();
        s.select_single(40); // anchor = 40
        s.select_range(&ORDER, 10);
        assert_eq!(s.selection(), &[10, 20, 30, 40]);
        assert_eq!(s.active_id(), Some(10));
    }

    #[test]
    fn repeated_shift_clicks_pivot_around_the_same_anchor() {
        let mut s = session();
        s.select_single(30); // anchor = 30
        s.select_range(&ORDER, 50);
        assert_eq!(s.selection(), &[30, 40, 50]);
        // A second shift-click shrinks/regrows from the *same* anchor (30).
        s.select_range(&ORDER, 10);
        assert_eq!(s.selection(), &[10, 20, 30]);
        assert_eq!(s.active_id(), Some(10));
    }

    #[test]
    fn shift_click_without_an_anchor_falls_back_to_single_select() {
        let mut s = session();
        s.select_range(&ORDER, 30);
        assert_eq!(s.selection(), &[30]);
        assert_eq!(s.active_id(), Some(30));
    }

    #[test]
    fn select_all_then_clear_keeps_the_active_focus() {
        let mut s = session();
        s.select_single(20);
        s.select_all(&ORDER);
        assert_eq!(s.selection(), ORDER);
        assert_eq!(s.active_id(), Some(20)); // select all keeps the position

        s.clear_selection();
        assert_eq!(s.selection(), &[20]); // collapses to the active photo
        assert_eq!(s.active_id(), Some(20)); // active survives Esc
    }

    #[test]
    fn the_cursor_outlives_the_selection_and_moves_alone() {
        let mut s = session();
        s.select_single(30);
        s.select([]);
        assert_eq!((s.cursor(), s.active_id()), (Some(30), None));
        s.set_cursor(Some(40));
        assert!(s.selection().is_empty());
        s.toggle_selected(40);
        s.set_cursor(Some(10));
        s.toggle_selected(10);
        assert_eq!(s.selection(), &[40, 10]);
        s.set_cursor(Some(20));
        s.select([10, 20, 30]);
        assert_eq!(s.active_id(), Some(20), "a kept cursor stays primary");
        s.set_primary(None);
        assert_eq!((s.cursor(), s.selection().len()), (Some(20), 3));
    }

    #[test]
    fn a_range_starts_at_the_cursor_when_the_anchor_is_gone() {
        let mut s = session();
        s.select_single(20);
        s.select([]);
        s.select_range(&ORDER, 40);
        assert_eq!(s.selection(), &[20, 30, 40]);
        s.select_single(99);
        s.set_cursor(Some(30));
        s.select_range(&ORDER, 50);
        assert_eq!(s.selection(), &[30, 40, 50]);
    }

    #[test]
    fn opening_and_leaving_a_photo_lands_the_cursor_on_it() {
        let mut s = session();
        s.select([10, 20]);
        s.enter_module(Module::Develop);
        s.set_active(20);
        s.set_cursor(Some(50));
        s.enter_module(Module::Library);
        assert_eq!(s.cursor(), Some(20));
        assert_eq!(s.selection(), &[10, 20]);

        s.enter_module(Module::Develop);
        s.select([]);
        s.set_primary(Some(30));
        s.enter_module(Module::Library);
        assert_eq!((s.cursor(), s.active_id()), (Some(30), None));
    }
}
