//! Keeping the catalog honest about which originals are still on disk (M3
//! Phase B). Two operations, both pure bookkeeping — they stat and hash files
//! but never read pixels, move, or rewrite an original:
//!
//! - [`rescan`] checks every asset's path and updates its `missing` flag.
//! - [`relink`] re-points assets whose originals are unavailable to
//!   moved/renamed copies found under a search directory, matched by content
//!   hash.
//! - [`relink_with`] is the GUI/CLI recovery surface: it can start from a
//!   missing folder or photo and optionally fan out to any other unavailable
//!   originals whose hashes are found near the user-selected replacement.

use std::collections::{HashMap, HashSet};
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

/// Which unavailable catalog rows are eligible for a relink attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelinkTarget {
    /// Every asset flagged missing or whose current path is absent.
    AllMissing,
    /// Unavailable assets whose current catalog path lives in this folder subtree.
    Folder(PathBuf),
    /// One unavailable asset selected by the user.
    Asset(AssetId),
}

/// Where the user pointed the app while trying to recover missing originals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelinkSearch {
    /// Search supported RAW files below this replacement directory.
    Directory(PathBuf),
    /// Hash this replacement file. With fan-out enabled, also search its parent
    /// directory so a single-photo relink can recover siblings in the same move.
    File(PathBuf),
}

/// Options for scoped relinking. `fan_out` controls whether a folder/photo
/// recovery may also recover other unavailable assets whose hashes are found
/// near the selected replacement. Hash verification is always required.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelinkOptions {
    pub target: RelinkTarget,
    pub search: RelinkSearch,
    pub fan_out: bool,
}

impl RelinkOptions {
    pub fn all_missing(search_dir: impl Into<PathBuf>) -> Self {
        Self {
            target: RelinkTarget::AllMissing,
            search: RelinkSearch::Directory(search_dir.into()),
            fan_out: true,
        }
    }
}

/// Summary of a relink run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RelinkReport {
    /// `(asset, new path)` for each asset re-pointed to a recovered file.
    pub relinked: Vec<(AssetId, PathBuf)>,
    /// Eligible assets still unavailable after the search.
    pub still_missing: Vec<AssetId>,
    /// Unavailable assets not attempted because fan-out was disabled or the
    /// scope was narrower than the whole catalog.
    pub not_searched: usize,
    /// Supported candidate files hashed while looking for matches.
    pub candidates_hashed: usize,
}

/// Re-point unavailable assets to moved/renamed copies found under
/// `search_dir`, matching by content hash (the same SHA-256 import uses for
/// dedup). This is the historical broad recovery mode.
pub fn relink(catalog: &Catalog, search_dir: &Path) -> Result<RelinkReport> {
    relink_with(catalog, &RelinkOptions::all_missing(search_dir))
}

/// Re-point unavailable assets according to a user-initiated recovery request.
/// A relink only happens when a candidate file's SHA-256 content hash matches
/// the catalogued hash; names and relative paths are never trusted by
/// themselves. Files are only read, never modified.
pub fn relink_with(catalog: &Catalog, options: &RelinkOptions) -> Result<RelinkReport> {
    let mut report = RelinkReport::default();
    let unavailable: Vec<_> = catalog
        .all_assets()?
        .into_iter()
        .filter(effective_missing)
        .collect();
    if unavailable.is_empty() {
        return Ok(report);
    }

    let target_ids = target_ids(&unavailable, &options.target);
    let eligible: Vec<_> = if options.fan_out {
        unavailable
    } else {
        unavailable
            .into_iter()
            .filter(|a| target_ids.contains(&a.id))
            .collect()
    };
    report.not_searched = eligible
        .iter()
        .filter(|a| !target_ids.contains(&a.id))
        .count();

    let candidates = candidate_paths(&options.search, options.fan_out);
    report.candidates_hashed = candidates.len();
    let by_hash = hash_candidates(&candidates);

    for a in eligible {
        match by_hash.get(&a.content_hash) {
            Some(new_path) => {
                catalog.relink_path(a.id, new_path)?;
                report.relinked.push((a.id, new_path.clone()));
            }
            None => report.still_missing.push(a.id),
        }
    }
    report.relinked.sort_by_key(|(id, _)| *id);
    report.still_missing.sort_unstable();
    Ok(report)
}

/// Relink observes the same on-disk availability rule as [`rescan`] without
/// persisting a missing flag merely because recovery was attempted.
fn effective_missing(asset: &crate::model::Asset) -> bool {
    asset.missing || !asset.path.exists()
}

fn target_ids(assets: &[crate::model::Asset], target: &RelinkTarget) -> HashSet<AssetId> {
    assets
        .iter()
        .filter(|a| match target {
            RelinkTarget::AllMissing => true,
            RelinkTarget::Folder(folder) => asset_parent(&a.path)
                .as_deref()
                .is_some_and(|parent| parent == folder || parent.starts_with(folder)),
            RelinkTarget::Asset(id) => a.id == *id,
        })
        .map(|a| a.id)
        .collect()
}

fn candidate_paths(search: &RelinkSearch, fan_out: bool) -> Vec<PathBuf> {
    let mut candidates = match search {
        RelinkSearch::Directory(dir) => discover_supported(dir),
        RelinkSearch::File(file) => {
            let mut paths = Vec::new();
            if file.is_file() && rpe_core::is_supported(file) {
                paths.push(file.clone());
            }
            if fan_out {
                if let Some(parent) = file.parent() {
                    paths.extend(discover_supported(parent));
                }
            }
            paths
        }
    };
    candidates.sort();
    candidates.dedup();
    candidates
}

fn discover_supported(dir: &Path) -> Vec<PathBuf> {
    WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file() && rpe_core::is_supported(e.path()))
        .map(|e| e.path().to_path_buf())
        .collect()
}

fn hash_candidates(candidates: &[PathBuf]) -> HashMap<String, PathBuf> {
    let hashed: Vec<(String, PathBuf)> = candidates
        .par_iter()
        .filter_map(|p| crate::import::hash_file(p).ok().map(|h| (h, p.clone())))
        .collect();
    let mut by_hash = HashMap::new();
    for (h, p) in hashed {
        by_hash.entry(h).or_insert(p);
    }
    by_hash
}

fn asset_parent(path: &Path) -> Option<PathBuf> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
}
