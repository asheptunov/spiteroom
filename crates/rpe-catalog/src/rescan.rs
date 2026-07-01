//! Keeping the catalog honest about which originals are still on disk (M3
//! Phase B). Two operations, both pure bookkeeping — they stat and hash files
//! but never read pixels, move, or rewrite an original:
//!
//! - [`rescan`] checks every asset's path and updates its `missing` flag.
//! - [`relink`] re-points assets flagged `missing` to moved/renamed copies
//!   found under a search directory, matched by content hash.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use walkdir::WalkDir;

use crate::error::Result;
use crate::model::AssetId;
use crate::store::Catalog;

/// Summary of a [`rescan`] run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RescanReport {
    /// Assets that were present and are now gone (newly flagged `missing`).
    pub newly_missing: Vec<AssetId>,
    /// Assets that were `missing` and are present again (flag cleared).
    pub recovered: Vec<AssetId>,
    /// Assets whose on-disk state already matched the catalog (no change).
    pub unchanged: usize,
}

/// Check every catalogued asset's original path on disk and reconcile its
/// `missing` flag. Existence checks are I/O-bound and independent, so they run
/// in parallel; the (few) flag updates are applied serially against SQLite.
pub fn rescan(catalog: &Catalog) -> Result<RescanReport> {
    let assets = catalog.all_assets()?;

    // (id, exists_on_disk, was_missing) — the stat() calls fan out.
    let checks: Vec<(AssetId, bool, bool)> = assets
        .par_iter()
        .map(|a| (a.id, a.path.exists(), a.missing))
        .collect();

    let mut report = RescanReport::default();
    for (id, exists, was_missing) in checks {
        match (was_missing, exists) {
            (false, false) => {
                catalog.set_missing(id, true)?;
                report.newly_missing.push(id);
            }
            (true, true) => {
                catalog.set_missing(id, false)?;
                report.recovered.push(id);
            }
            // (false,true) still present, (true,false) still missing: no change.
            _ => report.unchanged += 1,
        }
    }
    Ok(report)
}

/// Summary of a [`relink`] run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RelinkReport {
    /// `(asset, new path)` for each asset re-pointed to a recovered file.
    pub relinked: Vec<(AssetId, PathBuf)>,
    /// Assets still `missing` after the search (no content-hash match found).
    pub still_missing: Vec<AssetId>,
}

/// Re-point assets currently flagged `missing` to moved/renamed copies found
/// under `search_dir`, matching by content hash (the same SHA-256 import uses
/// for dedup). On a match the asset's stored path/filename are updated and its
/// `missing` flag is cleared. Files are only read, never modified.
///
/// Only supported RAW files under `search_dir` are hashed; the first file
/// matching a given hash wins. Assets that aren't `missing` are left untouched.
pub fn relink(catalog: &Catalog, search_dir: &Path) -> Result<RelinkReport> {
    let mut report = RelinkReport::default();

    let missing: Vec<_> = catalog
        .all_assets()?
        .into_iter()
        .filter(|a| a.missing)
        .collect();
    if missing.is_empty() {
        return Ok(report);
    }

    // Discover candidate RAWs under the search dir (recursively).
    let candidates: Vec<PathBuf> = WalkDir::new(search_dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file() && rpe_core::is_supported(e.path()))
        .map(|e| e.path().to_path_buf())
        .collect();

    // Hash candidates in parallel, then index hash -> path (first match wins).
    let hashed: Vec<(String, PathBuf)> = candidates
        .par_iter()
        .filter_map(|p| crate::import::hash_file(p).ok().map(|h| (h, p.clone())))
        .collect();
    let mut by_hash: HashMap<String, PathBuf> = HashMap::new();
    for (h, p) in hashed {
        by_hash.entry(h).or_insert(p);
    }

    // Re-point each missing asset whose content we found.
    for a in missing {
        match by_hash.get(&a.content_hash) {
            Some(new_path) => {
                catalog.relink_path(a.id, new_path)?;
                report.relinked.push((a.id, new_path.clone()));
            }
            None => report.still_missing.push(a.id),
        }
    }
    Ok(report)
}
