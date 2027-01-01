//! The in-memory catalog snapshot the Library and Develop views read from.
//!
//! The snapshot is a `Vec<Asset>` kept in [`Catalog::all_assets`] order plus an
//! id → position index. The vector stays the ordering authority (the grid,
//! filmstrip, and live-import merge all depend on it); the map is purely an
//! accelerator so a by-id lookup doesn't linear-scan the catalog. Before the
//! index existed, `RpeApp::asset()` scanned `assets` once per rendered grid
//! cell, which made painting the (unvirtualized) Library grid O(N²) in catalog
//! size on every frame (#346).
//!
//! Both fields are private so the two can't drift: every mutation goes through
//! a method that repairs the index, and debug builds assert consistency
//! afterwards.

use std::collections::HashMap;
use std::collections::HashSet;
use std::ops::Index;

use rpe_catalog::{Asset, AssetId};

/// Order two assets the same way [`rpe_catalog::Catalog::all_assets`] does
/// (`ORDER BY captured_at IS NULL, captured_at, filename`): capture time
/// ascending with nulls last, then filename. SQLite's default BINARY collation
/// on these ASCII columns matches Rust's `str`/`Option<&str>` ordering, so an
/// in-memory merge stays byte-for-byte consistent with a full reload.
fn asset_order_key(asset: &Asset) -> (bool, Option<&str>, &str) {
    (
        asset.captured_at.is_none(),
        asset.captured_at.as_deref(),
        &asset.filename,
    )
}

/// In-memory snapshot of the catalog, ordered like
/// [`rpe_catalog::Catalog::all_assets`] and indexed by [`AssetId`].
#[derive(Debug, Default)]
pub struct AssetSnapshot {
    /// The ordering authority. Never reordered except by [`Self::replace_all`]
    /// and the sorted insertion methods.
    assets: Vec<Asset>,
    epoch: u64,
    revisions: HashMap<AssetId, u64>,
    /// `id → position in `assets``. Maintained by every mutating method.
    index: HashMap<AssetId, usize>,
}

impl AssetSnapshot {
    /// Replace the whole snapshot, e.g. from a fresh `all_assets()` load.
    pub fn replace_all(&mut self, assets: Vec<Asset>) {
        self.index = assets.iter().enumerate().map(|(i, a)| (a.id, i)).collect();
        self.epoch = self.epoch.wrapping_add(1);
        self.revisions.clear();
        self.assets = assets;
        self.debug_assert_consistent();
    }

    /// Insert one asset at the position that keeps the snapshot ordered like
    /// `all_assets()`. Lets the live import merge just the new rows instead of
    /// an O(n) full catalog reload every frame (#159).
    ///
    /// The index is repaired by shifting the entries at or after the insertion
    /// point rather than by rebuilding it, so a run of imports stays cheap when
    /// rows append near the end (the common case: imports arrive in capture-time
    /// order).
    pub fn insert_sorted(&mut self, asset: Asset) {
        let pos = self
            .assets
            .partition_point(|a| asset_order_key(a) < asset_order_key(&asset));
        for existing in &self.assets[pos..] {
            if let Some(i) = self.index.get_mut(&existing.id) {
                *i += 1;
            }
        }
        self.index.insert(asset.id, pos);
        self.assets.insert(pos, asset);
        self.debug_assert_consistent();
    }

    /// Insert a frame's committed rows, shifting and reindexing the affected
    /// suffix once. Existing rows and their edit revisions are kept.
    pub(crate) fn extend_sorted(&mut self, mut assets: Vec<Asset>) {
        match assets.len() {
            0 => return,
            1 => {
                self.insert_sorted(assets.pop().unwrap());
                return;
            }
            _ => {}
        }

        // Repeated insert_sorted places each new tie before the rows already
        // there. Reverse arrivals before a stable sort to preserve that order.
        assets.reverse();
        assets.sort_by(|a, b| asset_order_key(a).cmp(&asset_order_key(b)));
        let start = self
            .assets
            .partition_point(|a| asset_order_key(a) < asset_order_key(&assets[0]));
        let mut existing = self.assets.split_off(start).into_iter().peekable();
        self.assets.reserve(existing.len() + assets.len());
        for asset in assets {
            while existing
                .peek()
                .is_some_and(|a| asset_order_key(a) < asset_order_key(&asset))
            {
                self.assets.push(existing.next().unwrap());
            }
            self.assets.push(asset);
        }
        self.assets.extend(existing);
        for (offset, asset) in self.assets[start..].iter().enumerate() {
            self.index.insert(asset.id, start + offset);
        }
        self.debug_assert_consistent();
    }

    /// Drop exactly these ids from the catalog snapshot without re-reading or
    /// invalidating unrelated assets. The order of every survivor is kept.
    pub(crate) fn remove_ids(&mut self, ids: &HashSet<AssetId>) {
        if ids.is_empty() {
            return;
        }
        self.assets.retain(|asset| !ids.contains(&asset.id));
        self.index = self
            .assets
            .iter()
            .enumerate()
            .map(|(index, asset)| (asset.id, index))
            .collect();
        self.revisions.retain(|id, _| !ids.contains(id));
        self.debug_assert_consistent();
    }

    /// The asset with `id`, in O(1).
    pub fn get(&self, id: AssetId) -> Option<&Asset> {
        self.index.get(&id).map(|&i| &self.assets[i])
    }

    /// Mutable access to the asset with `id`, in O(1).
    ///
    /// Callers edit fields in place (rating, flag, label, develop); they must
    /// not touch `id`, `captured_at`, or `filename`, which would invalidate the
    /// index or the ordering.
    pub fn get_mut(&mut self, id: AssetId) -> Option<&mut Asset> {
        let pos = *self.index.get(&id)?;
        *self.revisions.entry(id).or_default() += 1;
        Some(&mut self.assets[pos])
    }

    pub(crate) fn revision(&self, id: AssetId) -> (u64, u64) {
        (
            self.epoch,
            self.revisions.get(&id).copied().unwrap_or_default(),
        )
    }

    /// The snapshot as a slice, in `all_assets()` order.
    pub fn as_slice(&self) -> &[Asset] {
        &self.assets
    }

    /// Iterate the snapshot in `all_assets()` order.
    pub fn iter(&self) -> std::slice::Iter<'_, Asset> {
        self.assets.iter()
    }

    pub fn len(&self) -> usize {
        self.assets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.assets.is_empty()
    }

    /// Drop every asset. Used by tests that simulate a catalog going away
    /// underneath a stale selection.
    pub fn clear(&mut self) {
        self.assets.clear();
        self.index.clear();
        self.debug_assert_consistent();
    }

    /// Debug-only guard against the one bug class this type can introduce: an
    /// index that disagrees with the vector. Cheap insurance, called after every
    /// mutation; compiled out of release builds.
    #[inline]
    fn debug_assert_consistent(&self) {
        #[cfg(debug_assertions)]
        self.assert_consistent();
    }

    /// Panics unless the index has exactly one entry per asset, each pointing at
    /// that asset's real position.
    #[cfg(debug_assertions)]
    fn assert_consistent(&self) {
        assert_eq!(
            self.index.len(),
            self.assets.len(),
            "asset index has {} entries for {} assets",
            self.index.len(),
            self.assets.len()
        );
        for (i, a) in self.assets.iter().enumerate() {
            assert_eq!(
                self.index.get(&a.id),
                Some(&i),
                "asset index points at {:?} for asset {} at position {i}",
                self.index.get(&a.id),
                a.id
            );
        }
    }
}

impl Index<usize> for AssetSnapshot {
    type Output = Asset;

    fn index(&self, i: usize) -> &Asset {
        &self.assets[i]
    }
}

impl<'a> IntoIterator for &'a AssetSnapshot {
    type Item = &'a Asset;
    type IntoIter = std::slice::Iter<'a, Asset>;

    fn into_iter(self) -> Self::IntoIter {
        self.assets.iter()
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
