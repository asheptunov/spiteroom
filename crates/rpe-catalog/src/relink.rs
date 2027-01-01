//! Re-pointing assets whose originals moved: another folder, a renamed drive,
//! a new mount point. Matching is by content, never by name alone.
//!
//! - [`relink`] searches a directory for every unavailable original.
//! - [`relink_with`] is the GUI/CLI recovery surface: it can start from a
//!   missing folder or photo and optionally fan out to other unavailable
//!   originals whose hashes are found near the user-selected replacement.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use walkdir::WalkDir;

use crate::error::Result;
use crate::import::is_private;
use crate::model::{Asset, AssetId};
use crate::store::Catalog;

#[path = "relink_candidate.rs"]
mod relink_candidate;
#[path = "relink_owners.rs"]
mod relink_owners;
#[path = "relink_worker.rs"]
mod worker;
pub use worker::{RelinkExpectedTarget, RelinkPreview};

/// Which unavailable catalog rows are eligible for a relink attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelinkTarget {
    /// Every asset flagged missing or whose current path is absent.
    AllMissing,
    /// Unavailable assets whose current catalog path lives in this folder subtree.
    Folder(PathBuf),
    /// One unavailable asset selected by the user.
    Asset(AssetId),
    /// A set of unavailable rows that share one original file (for example a
    /// burst represented by multiple frame indices).
    Assets(Vec<AssetId>),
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
    /// Assets whose content was found in more than one place, with nothing in
    /// the folder layout to tell which file is theirs. Left unchanged until the
    /// user picks one (see [`RelinkSearch::File`]).
    pub ambiguous: Vec<(AssetId, Vec<PathBuf>)>,
    /// Transaction-time row identities for `ambiguous`, in the same order.
    /// GUI choices retain these identities until the user resolves them.
    pub ambiguous_targets: Vec<RelinkExpectedTarget>,
    /// Assets whose only match already belongs to another photo in the catalog.
    pub already_used: Vec<(AssetId, PathBuf)>,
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
/// themselves, and only break ties between files with the right content. Files
/// are only read, and only the path changes, so ids and edits are preserved.
/// Either every match found is recorded or, on an error, none is.
pub fn relink_with(catalog: &Catalog, options: &RelinkOptions) -> Result<RelinkReport> {
    let missing = catalog.all_assets()?.iter().any(effective_missing);
    if !missing {
        return Ok(RelinkReport::default());
    }
    let preview = RelinkPreview::discover(options.clone(), &AtomicBool::new(false))
        .expect("uncanceled relink discovery completes");
    preview.apply(catalog)
}

/// Synchronous guarded relink for callers that cannot open a second on-disk
/// connection (notably disposable in-memory catalogs). Every expected row is
/// compared inside the same write transaction as ownership and path updates.
pub fn relink_with_expected(
    catalog: &Catalog,
    options: &RelinkOptions,
    expected_targets: &[RelinkExpectedTarget],
) -> Result<RelinkReport> {
    let preview = RelinkPreview::discover(options.clone(), &AtomicBool::new(false))
        .expect("uncanceled relink discovery completes");
    preview.apply_expected(catalog, expected_targets)
}

/// Relink observes the same on-disk availability rule as [`rescan`] without
/// persisting a missing flag merely because recovery was attempted.
fn effective_missing(asset: &Asset) -> bool {
    asset.missing || !asset.path.exists()
}

fn target_ids(assets: &[Asset], target: &RelinkTarget) -> HashSet<AssetId> {
    assets
        .iter()
        .filter(|a| match target {
            RelinkTarget::AllMissing => true,
            RelinkTarget::Folder(folder) => asset_parent(&a.path)
                .as_deref()
                .is_some_and(|parent| parent == folder || parent.starts_with(folder)),
            RelinkTarget::Asset(id) => a.id == *id,
            RelinkTarget::Assets(ids) => ids.contains(&a.id),
        })
        .map(|a| a.id)
        .collect()
}

fn candidate_paths(search: &RelinkSearch, fan_out: bool, cancel: &AtomicBool) -> Vec<PathBuf> {
    let mut candidates = match search {
        RelinkSearch::Directory(dir) => discover_supported(dir, cancel),
        RelinkSearch::File(file) => {
            let mut paths = Vec::new();
            if file.is_file() && rpe_core::is_supported(file) {
                paths.push(file.clone());
            }
            if fan_out {
                if let Some(parent) = file.parent() {
                    paths.extend(discover_supported(parent, cancel));
                }
            }
            paths
        }
    };
    candidates.sort();
    candidates.dedup();
    candidates
}

fn discover_supported(dir: &Path, cancel: &AtomicBool) -> Vec<PathBuf> {
    WalkDir::new(dir)
        .into_iter()
        .filter_entry(|e| !is_private(e.file_name()))
        .take_while(|_| !cancel.load(Ordering::Relaxed))
        .flatten()
        .filter(|e| e.file_type().is_file() && rpe_core::is_supported(e.path()))
        .map(|e| e.path().to_path_buf())
        .collect()
}

fn asset_parent(path: &Path) -> Option<PathBuf> {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
}
