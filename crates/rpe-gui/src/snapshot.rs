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
use std::ops::Index;

use rpe_catalog::{Asset, AssetId};

/// Order two assets the same way [`rpe_catalog::Catalog::all_assets`] does
/// (`ORDER BY captured_at IS NULL, captured_at, filename`): capture time
/// ascending with nulls last, then filename. SQLite's default BINARY collation
/// on these ASCII columns matches Rust's `str`/`Option<&str>` ordering, so an
/// in-memory merge stays byte-for-byte consistent with a full reload.
fn asset_order_less(a: &Asset, b: &Asset) -> bool {
    (
        a.captured_at.is_none(),
        a.captured_at.as_deref(),
        a.filename.as_str(),
    ) < (
        b.captured_at.is_none(),
        b.captured_at.as_deref(),
        b.filename.as_str(),
    )
}

/// In-memory snapshot of the catalog, ordered like
/// [`rpe_catalog::Catalog::all_assets`] and indexed by [`AssetId`].
#[derive(Debug, Default)]
pub struct AssetSnapshot {
    /// The ordering authority. Never reordered except by [`Self::replace_all`]
    /// and [`Self::insert_sorted`].
    assets: Vec<Asset>,
    /// `id → position in `assets``. Maintained by every mutating method.
    index: HashMap<AssetId, usize>,
}

impl AssetSnapshot {
    /// Replace the whole snapshot, e.g. from a fresh `all_assets()` load.
    pub fn replace_all(&mut self, assets: Vec<Asset>) {
        self.index = assets.iter().enumerate().map(|(i, a)| (a.id, i)).collect();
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
        let pos = self.assets.partition_point(|a| asset_order_less(a, &asset));
        for existing in &self.assets[pos..] {
            if let Some(i) = self.index.get_mut(&existing.id) {
                *i += 1;
            }
        }
        self.index.insert(asset.id, pos);
        self.assets.insert(pos, asset);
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
        self.index.get(&id).map(|&i| &mut self.assets[i])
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
mod tests {
    use super::*;
    use rpe_catalog::{Asset, Catalog, NewAsset};
    use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

    /// One real catalog row to clone test assets from. `Asset` is only ever
    /// built by the store (there is no literal constructor and no `Default`),
    /// so tests derive their rows from a genuine `all_assets()` result and vary
    /// just the three fields this module cares about.
    fn template() -> Asset {
        let metadata = ImageMetadata {
            make: "Sony".into(),
            model: "ILCE-1M2".into(),
            lens: None,
            iso: Some(125),
            shutter_speed: Some(1.0 / 250.0),
            aperture: Some(4.0),
            focal_length: Some(600.0),
            captured_at: Some("2026-06-13T08:05:25".into()),
            orientation: Orientation::Normal,
            width: 8672,
            height: 5784,
            cfa_pattern: "RGGB".into(),
            cpp: 1,
            bits_per_sample: 16,
            white_level: 15360,
            black_levels: vec![512.0; 4],
            wb_coeffs: [2.0, 1.0, 1.7, 1.0],
            color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            active_area: None,
            crop_area: None,
            gps: None,
            copyright: None,
            artist: None,
        };
        let cat = Catalog::open_in_memory().unwrap();
        cat.insert_asset(&NewAsset {
            path: "/photos/a.arw".into(),
            filename: "a.arw".into(),
            content_hash: "hash-a".into(),
            file_size: 54_000_000,
            captured_at: metadata.captured_at.clone(),
            metadata,
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
        cat.all_assets().unwrap().remove(0)
    }

    /// A test asset whose ordering keys are exactly `captured_at` and
    /// `filename`, so tests can state the expected order literally.
    fn asset_from(
        template: &Asset,
        id: AssetId,
        captured_at: Option<&str>,
        filename: &str,
    ) -> Asset {
        let mut a = template.clone();
        a.id = id;
        a.filename = filename.to_string();
        a.captured_at = captured_at.map(|s| s.to_string());
        a.path = format!("/photos/{filename}").into();
        a
    }

    /// [`asset_from`] against a freshly built template. Convenient for the small
    /// tests; the large one reuses one template instead (a template costs an
    /// in-memory catalog).
    fn asset(id: AssetId, captured_at: Option<&str>, filename: &str) -> Asset {
        asset_from(&template(), id, captured_at, filename)
    }

    fn ids(snapshot: &AssetSnapshot) -> Vec<AssetId> {
        snapshot.iter().map(|a| a.id).collect()
    }

    #[test]
    fn replace_all_rebuilds_the_index() {
        let mut s = AssetSnapshot::default();
        s.replace_all(vec![
            asset(1, Some("2020-01-01T00:00:00"), "a.cr3"),
            asset(2, Some("2020-01-02T00:00:00"), "b.cr3"),
        ]);
        assert_eq!(ids(&s), vec![1, 2]);
        assert_eq!(s.get(2).map(|a| a.filename.as_str()), Some("b.cr3"));

        // A second replace must not leave the previous ids behind.
        s.replace_all(vec![asset(7, Some("2021-01-01T00:00:00"), "z.cr3")]);
        assert_eq!(ids(&s), vec![7]);
        assert!(s.get(1).is_none(), "stale id must not resolve");
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn insert_sorted_keeps_order_and_index_at_front_middle_and_end() {
        let mut s = AssetSnapshot::default();
        s.replace_all(vec![
            asset(10, Some("2020-01-02T00:00:00"), "b.cr3"),
            asset(20, Some("2020-01-04T00:00:00"), "d.cr3"),
        ]);

        s.insert_sorted(asset(30, Some("2020-01-01T00:00:00"), "a.cr3")); // front
        s.insert_sorted(asset(40, Some("2020-01-03T00:00:00"), "c.cr3")); // middle
        s.insert_sorted(asset(50, Some("2020-01-05T00:00:00"), "e.cr3")); // end
        s.insert_sorted(asset(60, None, "n.cr3")); // nulls sort last

        assert_eq!(ids(&s), vec![30, 10, 40, 20, 50, 60]);
        for (i, id) in [30, 10, 40, 20, 50, 60].into_iter().enumerate() {
            assert_eq!(
                s.get(id).map(|a| a.id),
                Some(id),
                "id {id} must resolve after inserts"
            );
            assert_eq!(s[i].id, id, "position {i} must hold id {id}");
        }
    }

    #[test]
    fn ties_on_captured_at_break_by_filename() {
        let mut s = AssetSnapshot::default();
        s.replace_all(vec![asset(1, Some("2020-01-01T00:00:00"), "b.cr3")]);
        s.insert_sorted(asset(2, Some("2020-01-01T00:00:00"), "a.cr3"));
        s.insert_sorted(asset(3, Some("2020-01-01T00:00:00"), "c.cr3"));
        assert_eq!(ids(&s), vec![2, 1, 3]);
    }

    #[test]
    fn get_agrees_with_a_linear_scan_over_a_shuffled_snapshot() {
        // Deterministic pseudo-shuffle: ids and capture times are permuted by a
        // multiplicative step coprime with the length, so positions and ids
        // don't correlate.
        const N: usize = 1000;
        let template = template();
        let mut assets = Vec::with_capacity(N);
        for k in 0..N {
            let n = (k * 577) % N;
            assets.push(asset_from(
                &template,
                (n as AssetId) + 1,
                Some(&format!("2020-01-01T00:00:{n:04}")),
                &format!("f{n:04}.cr3"),
            ));
        }
        // Half via replace_all, half merged in one at a time, so the index has
        // been through both repair paths.
        let (bulk, incremental) = assets.split_at(N / 2);
        let mut s = AssetSnapshot::default();
        let mut bulk = bulk.to_vec();
        bulk.sort_by(|a, b| {
            (a.captured_at.is_none(), &a.captured_at, &a.filename).cmp(&(
                b.captured_at.is_none(),
                &b.captured_at,
                &b.filename,
            ))
        });
        s.replace_all(bulk);
        for a in incremental {
            s.insert_sorted(a.clone());
        }

        assert_eq!(s.len(), N);
        for a in &assets {
            let linear = s.iter().find(|x| x.id == a.id);
            assert_eq!(
                s.get(a.id).map(|x| x.id),
                linear.map(|x| x.id),
                "indexed lookup must agree with a linear scan for id {}",
                a.id
            );
        }
        assert!(s.get(0).is_none(), "absent id must not resolve");
        assert!(
            s.iter()
                .zip(s.iter().skip(1))
                .all(|(a, b)| !asset_order_less(b, a)),
            "snapshot must stay in all_assets() order"
        );
    }

    #[test]
    fn get_mut_edits_in_place_and_stays_indexed() {
        let mut s = AssetSnapshot::default();
        s.replace_all(vec![
            asset(1, Some("2020-01-01T00:00:00"), "a.cr3"),
            asset(2, Some("2020-01-02T00:00:00"), "b.cr3"),
        ]);
        s.get_mut(2).expect("asset 2 exists").cull.rating = 5;
        assert_eq!(s.get(2).map(|a| a.cull.rating), Some(5));
        assert_eq!(s[1].cull.rating, 5);
    }

    #[test]
    fn clear_empties_both_halves() {
        let mut s = AssetSnapshot::default();
        s.replace_all(vec![asset(1, Some("2020-01-01T00:00:00"), "a.cr3")]);
        s.clear();
        assert!(s.is_empty());
        assert_eq!(s.len(), 0);
        assert!(s.get(1).is_none());
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "asset index")]
    fn assert_consistent_catches_a_corrupted_index() {
        let mut s = AssetSnapshot::default();
        s.replace_all(vec![
            asset(1, Some("2020-01-01T00:00:00"), "a.cr3"),
            asset(2, Some("2020-01-02T00:00:00"), "b.cr3"),
        ]);
        s.index.insert(2, 0); // now points at asset 1's slot
        s.assert_consistent();
    }
}
