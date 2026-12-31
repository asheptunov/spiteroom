//! The Library browsing state: what the thumbnail grid shows, in what order,
//! grouped how.
//!
//! Extracted from `RpeApp` (#392), which had these fields loose among sixty-odd
//! others. Two things motivate the type beyond mere tidiness:
//!
//! 1. **Every input to the visible-asset computation lives here, and every
//!    mutation of one goes through a method on this type.** The fields are
//!    private with no `pub` escape hatch, so there is no way for outside code
//!    to change a filter/sort/group input without calling a method that knows
//!    it changed. A future cached view model (#347) can therefore be a private
//!    field invalidated by those same methods — *invalidated by construction*,
//!    with no hand-maintained "these eleven places must remember to call
//!    `invalidate_view()`" invariant to get wrong.
//! 2. The catalog snapshot is passed **in** rather than owned, so the borrow
//!    conflicts that made `RpeApp` clone per frame don't arise: a caller
//!    holding `&AssetSnapshot` can still take `&mut` of unrelated `RpeApp`
//!    fields.

use std::collections::HashSet;

use rpe_catalog::{Asset, AssetId, GroupBy, SortKey, SortOrder};

use crate::library_filter::{CullFilter, LibraryFilter, RatingOp};
use crate::snapshot::AssetSnapshot;

/// Filter / sort / group / collapse state driving the Library grid and the
/// Develop filmstrip.
///
/// All fields are private. Reads go through the accessors below; writes go
/// through the `set_*` / `toggle_*` mutators. See the module doc for why that
/// asymmetry is the point rather than ceremony.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LibraryBrowse {
    /// Folder or import currently selected in the Library sidebar; `None`
    /// means all photos.
    library_filter: Option<LibraryFilter>,
    /// Star/flag criteria from the Library filter bar, ANDed with
    /// `library_filter` (#165). Default = no filtering.
    cull_filter: CullFilter,
    /// Comparator the filter bar's star clicks read through (≥/=/≤). Kept
    /// outside [`CullFilter`] so the choice survives clearing the filter.
    rating_op: RatingOp,
    /// Library sort key/direction (#8), applied to the filtered set. Default
    /// reproduces `Catalog::all_assets`' capture-time-ascending order so an
    /// unset sort is a no-op on the default view.
    sort_key: SortKey,
    sort_order: SortOrder,
    /// Library group-by dimension (#8), applied to the filtered+sorted set.
    /// `None` renders the flat grid unchanged.
    group_by: Option<GroupBy>,
    /// Inter-group order (#8 follow-up): reverses the section order from
    /// `rpe_catalog::group_ids_ordered` without touching within-section photo
    /// order (that's `sort_order`, above). Ignored when `group_by` is `None`.
    group_order: SortOrder,
    /// Sections collapsed by a header click, keyed by the section's display
    /// key string so membership survives re-grouping/filtering frame to frame
    /// without an index that shifts (#8 follow-up). Collapsed = present.
    /// View-only: the flat selection order still includes a collapsed
    /// section's ids in position.
    collapsed_groups: HashSet<String>,
}

impl Default for LibraryBrowse {
    fn default() -> Self {
        Self {
            library_filter: None,
            cull_filter: CullFilter::default(),
            rating_op: RatingOp::default(),
            sort_key: SortKey::CaptureTime,
            sort_order: SortOrder::Asc,
            group_by: None,
            group_order: SortOrder::Asc,
            collapsed_groups: HashSet::new(),
        }
    }
}

pub(crate) struct PhotoCounts {
    pub matching: usize,
    pub total: usize,
    pub selected: usize,
}

impl LibraryBrowse {
    // --- reads ---

    pub fn library_filter(&self) -> Option<&LibraryFilter> {
        self.library_filter.as_ref()
    }

    pub fn cull_filter(&self) -> &CullFilter {
        &self.cull_filter
    }

    pub fn rating_op(&self) -> RatingOp {
        self.rating_op
    }

    /// Key *and* direction together: the sort bar reads both, and the pair is
    /// what [`Self::set_sort`] takes, so splitting them into two accessors
    /// only invites a caller to update one.
    pub fn sort(&self) -> (SortKey, SortOrder) {
        (self.sort_key, self.sort_order)
    }

    /// Dimension *and* inter-group direction, paired for the same reason as
    /// [`Self::sort`]. `None` in the first slot means the flat grid, in which
    /// case the second is ignored.
    pub fn grouping(&self) -> (Option<GroupBy>, SortOrder) {
        (self.group_by, self.group_order)
    }

    /// Whether the section under `key` is currently collapsed — always false
    /// when grouping is off, where the one synthetic section has no header to
    /// click. The render loop's only question, and the one the collapse set
    /// answers; the set itself is never exposed.
    pub fn is_collapsed(&self, key: &str) -> bool {
        self.group_by.is_some() && self.collapsed_groups.contains(key)
    }

    // --- writes ---
    //
    // Every one of these is a point at which a cached view model (#347) would
    // be dropped. There is deliberately no `&mut` accessor for any field, so
    // that list cannot grow behind this type's back.

    pub fn set_library_filter(&mut self, filter: Option<LibraryFilter>) {
        self.library_filter = filter;
    }

    pub fn set_cull_filter(&mut self, filter: CullFilter) {
        self.cull_filter = filter;
    }

    pub fn set_rating_op(&mut self, op: RatingOp) {
        self.rating_op = op;
    }

    pub fn set_sort(&mut self, key: SortKey, order: SortOrder) {
        self.sort_key = key;
        self.sort_order = order;
    }

    pub fn set_group_by(&mut self, group_by: Option<GroupBy>) {
        self.group_by = group_by;
        // Collapse state is keyed by the bare display-key string, which isn't
        // namespaced by dimension — e.g. a `Tag` named "red" would collide
        // with `Label`'s "red" section. Clearing on every dimension switch is
        // simpler than namespacing the key and avoids a section silently
        // rendering pre-collapsed under a dimension the user never touched.
        self.collapsed_groups.clear();
    }

    /// Flips inter-group order only — see `group_order`'s field doc. Callers
    /// don't re-anchor the selection afterwards: unlike `set_group_by`/
    /// `set_sort`, which change *what*/how many photos are visible or their
    /// within-section order, flipping section order can't invalidate the
    /// active selection.
    pub fn set_group_order(&mut self, order: SortOrder) {
        self.group_order = order;
    }

    /// Collapse or expand one section by its display key.
    pub fn toggle_collapsed(&mut self, key: &str) {
        if !self.collapsed_groups.remove(key) {
            self.collapsed_groups.insert(key.to_string());
        }
    }

    // --- derived views ---

    /// Whether an asset passes the sidebar selection *and* the filter bar.
    /// Private: outside code asks for the resulting *set*, not per-asset
    /// verdicts, so the derived views below stay the single source of truth.
    fn filter_matches(&self, asset: &Asset) -> bool {
        scope_matches(self.library_filter(), asset) && self.cull_filter.matches(asset)
    }

    /// The filtered, sorted asset list backing the grid, filmstrip, and
    /// select-all order. This is the *only* call site for `rpe_catalog::sort`
    /// (#8) — grid/filmstrip/selection all read through it so they can't drift
    /// out of sync with each other. Borrows rather than clones the matching
    /// assets; `rpe_catalog::sort` sorts `[&Asset]` just as well as `[Asset]`.
    pub fn visible_assets_ordered<'a>(&self, assets: &'a AssetSnapshot) -> Vec<&'a Asset> {
        let mut visible: Vec<&Asset> = assets.iter().filter(|a| self.filter_matches(a)).collect();
        rpe_catalog::sort(&mut visible, self.sort_key, self.sort_order);
        visible
    }

    pub fn visible_asset_ids(&self, assets: &AssetSnapshot) -> Vec<AssetId> {
        self.visible_assets_ordered(assets)
            .into_iter()
            .map(|a| a.id)
            .collect()
    }

    /// How many of `assets` pass the current filters — the filter bar's
    /// "N of M" readout.
    pub fn visible_count(&self, assets: &AssetSnapshot) -> usize {
        assets.iter().filter(|a| self.filter_matches(a)).count()
    }

    /// Groups an already-computed visible list into display sections. Callers
    /// (namely `library_view`) also need that list for other per-frame work and
    /// shouldn't pay for `visible_assets_ordered`'s filter + sort twice.
    pub fn group_sections(&self, visible: &[&Asset]) -> Vec<(String, Vec<AssetId>)> {
        match self.group_by {
            None => vec![(String::new(), visible.iter().map(|a| a.id).collect())],
            Some(by) => rpe_catalog::group_ids_ordered(visible, by, self.group_order),
        }
    }

    /// The one flat id order shift-click range-select and Select All resolve
    /// positions against, shared by the grid, the Develop filmstrip, and
    /// `Action::SelectAll` (#8) so they can't disagree on what a "range"
    /// means. With no grouping this is just `visible_asset_ids`. With
    /// grouping active it's every section's ids concatenated in display
    /// order, deduped to each id's first occurrence — under `GroupBy::Tag` a
    /// multi-tagged asset appears in more than one section, and
    /// `Session::select_range`/`select_all` need one canonical position per
    /// id.
    pub fn selection_order(&self, assets: &AssetSnapshot) -> Vec<AssetId> {
        if self.group_by.is_none() {
            return self.visible_asset_ids(assets);
        }
        let visible = self.visible_assets_ordered(assets);
        dedup_section_order(&self.group_sections(&visible))
    }
}

fn scope_matches(filter: Option<&LibraryFilter>, asset: &Asset) -> bool {
    filter.is_none_or(|filter| filter.matches(asset))
}

/// Photo counts for the current scope, with cull filters applied to the
/// matching and selected counts.
pub(crate) fn photo_counts(
    browse: &LibraryBrowse,
    assets: &AssetSnapshot,
    selection: &[AssetId],
) -> PhotoCounts {
    let scope = browse.library_filter();
    let (matching, total) = if scope.is_none() {
        let total = assets.len();
        let matching = if browse.cull_filter().is_active() {
            browse.visible_count(assets)
        } else {
            total
        };
        (matching, total)
    } else {
        let mut matching = 0;
        let mut total = 0;
        for asset in assets.iter().filter(|a| scope_matches(scope, a)) {
            matching += usize::from(browse.cull_filter().matches(asset));
            total += 1;
        }
        (matching, total)
    };
    let selected = selection
        .iter()
        .filter_map(|&id| assets.get(id))
        .filter(|a| browse.filter_matches(a))
        .count();
    PhotoCounts {
        matching,
        total,
        selected,
    }
}

/// Concatenate `sections`' ids in display order, deduped to each id's first
/// occurrence (see [`LibraryBrowse::selection_order`]). A free function over
/// already-computed sections so callers that build sections for other reasons
/// (namely `library_view`, which also needs them for rendering) don't pay to
/// recompute them.
pub fn dedup_section_order(sections: &[(String, Vec<AssetId>)]) -> Vec<AssetId> {
    let mut order: Vec<AssetId> = Vec::new();
    let mut seen = HashSet::new();
    for (_, ids) in sections {
        for id in ids {
            if seen.insert(*id) {
                order.push(*id);
            }
        }
    }
    order
}

#[cfg(test)]
#[path = "library_browse_tests.rs"]
mod library_browse_tests;
