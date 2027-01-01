//! Re-pointing assets whose originals moved: another folder, a renamed drive,
//! a new mount point. Matching is by content, never by name alone.
//!
//! - [`relink`] searches a directory for every unavailable original.
//! - [`relink_with`] is the GUI/CLI recovery surface: it can start from a
//!   missing folder or photo and optionally fan out to other unavailable
//!   originals whose hashes are found near the user-selected replacement.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;
use rusqlite::{Transaction, TransactionBehavior};
use walkdir::WalkDir;

use crate::error::Result;
use crate::file_ops::{CheckDepth, FileIdentity};
use crate::import::{hash_file, is_private};
use crate::model::{Asset, AssetId};
use crate::store::Catalog;
use crate::volume;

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
    /// Assets whose content was found in more than one place, with nothing in
    /// the folder layout to tell which file is theirs. Left unchanged until the
    /// user picks one (see [`RelinkSearch::File`]).
    pub ambiguous: Vec<(AssetId, Vec<PathBuf>)>,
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
    let unavailable = unavailable(catalog)?;
    if unavailable.is_empty() {
        return Ok(RelinkReport::default());
    }
    let candidates = candidate_paths(&options.search, options.fan_out, &AtomicBool::new(false));
    let hashed: Vec<_> = candidates
        .par_iter()
        .filter_map(|path| hash_file(path).ok().map(|hash| (path.clone(), hash)))
        .collect();
    apply_matches(catalog, options, unavailable, candidates.len(), hashed)
}

/// Filesystem-only discovery. A caller using a worker must discard this
/// result when its owning catalog or request changes.
pub struct RelinkPreview {
    options: RelinkOptions,
    attempted: usize,
    files: Vec<(PathBuf, FileIdentity)>,
}

impl RelinkPreview {
    /// Read candidate identities and content. Cancellation is checked between
    /// filesystem entries and file reads; an in-progress read can finish.
    pub fn discover(options: RelinkOptions, cancel: &AtomicBool) -> Option<Self> {
        let candidates = candidate_paths(&options.search, options.fan_out, cancel);
        let files = candidates
            .par_iter()
            .filter(|_| !cancel.load(Ordering::Relaxed))
            .filter_map(|path| {
                FileIdentity::read_with_hash(path)
                    .ok()
                    .map(|identity| (path.clone(), identity))
            })
            .collect();
        (!cancel.load(Ordering::Relaxed)).then_some(Self {
            options,
            attempted: candidates.len(),
            files,
        })
    }

    /// Recheck files and use current catalog eligibility and ownership.
    pub fn apply(self, catalog: &Catalog) -> Result<RelinkReport> {
        let unavailable = unavailable(catalog)?;
        if unavailable.is_empty() {
            return Ok(RelinkReport::default());
        }
        let matches = self.files.into_iter().filter_map(|(path, identity)| {
            if !identity
                .recheck(&path, CheckDepth::Quick)
                .is_ok_and(|state| state.is_same())
            {
                return None;
            }
            identity.sha256().map(|hash| (path, hash.to_owned()))
        });
        apply_matches(catalog, &self.options, unavailable, self.attempted, matches)
    }
}

fn unavailable(catalog: &Catalog) -> Result<Vec<Asset>> {
    Ok(catalog
        .all_assets()?
        .into_iter()
        .filter(effective_missing)
        .collect())
}

fn apply_matches(
    catalog: &Catalog,
    options: &RelinkOptions,
    unavailable: Vec<Asset>,
    attempted: usize,
    matches: impl IntoIterator<Item = (PathBuf, String)>,
) -> Result<RelinkReport> {
    let mut report = RelinkReport::default();
    let target_ids = target_ids(&unavailable, &options.target);
    // A drive that is merely unplugged is not a lost folder: fan-out follows a
    // move only on the drives the request is about.
    let drives: HashSet<_> = unavailable
        .iter()
        .filter(|a| target_ids.contains(&a.id))
        .map(|a| volume::root(&a.path))
        .collect();
    let total = unavailable.len();
    let eligible: Vec<_> = unavailable
        .into_iter()
        .filter(|a| {
            target_ids.contains(&a.id) || options.fan_out && drives.contains(&volume::root(&a.path))
        })
        .collect();
    report.not_searched = total - eligible.len();

    report.candidates_hashed = attempted;
    let mut by_hash: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for (path, hash) in matches {
        by_hash.entry(hash).or_default().push(path);
    }

    let mut owners = owners(catalog)?;
    let tx = Transaction::new_unchecked(&catalog.conn, TransactionBehavior::Immediate)?;
    let mut waiting = Vec::new();
    // Photos the evidence places exactly go first, so that one of several
    // identical files is not taken by a photo that would accept any of them.
    for asset in &eligible {
        let Some(matches) = by_hash.get(&asset.content_hash) else {
            report.still_missing.push(asset.id);
            continue;
        };
        let picked = match &options.search {
            RelinkSearch::File(file) if target_ids.contains(&asset.id) => {
                matches.iter().find(|m| *m == file)
            }
            _ => None,
        };
        if let Some(path) = picked.filter(|path| !owners.is_free(path, asset)) {
            // Never swap the user's choice for another file.
            report.already_used.push((asset.id, path.clone()));
            continue;
        }
        match picked.or_else(|| closest(&asset.path, matches)) {
            Some(path) if owners.claim(path, asset) => {
                crate::organization::locations::relink_verified(catalog, asset.id, path)?;
                report.relinked.push((asset.id, path.clone()));
            }
            _ => waiting.push((asset, matches)),
        }
    }
    for (asset, matches) in waiting {
        let mut free: Vec<_> = matches
            .iter()
            .filter(|m| owners.is_free(m, asset))
            .cloned()
            .collect();
        match free.len() {
            0 => report.already_used.push((asset.id, matches[0].clone())),
            1 => {
                let path = free.remove(0);
                owners.claim(&path, asset);
                crate::organization::locations::relink_verified(catalog, asset.id, &path)?;
                report.relinked.push((asset.id, path));
            }
            _ => report.ambiguous.push((asset.id, free)),
        }
    }
    tx.commit()?;
    report.relinked.sort_by_key(|(id, _)| *id);
    report.ambiguous.sort_by_key(|(id, _)| *id);
    report.already_used.sort_by_key(|(id, _)| *id);
    report.still_missing.sort_unstable();
    Ok(report)
}

/// Which asset has each (file, frame). Two photos must never share one: they
/// would be deleted, and rated, as if they were the same.
struct Owners(HashMap<(PathBuf, u32), AssetId>);

fn owners(catalog: &Catalog) -> Result<Owners> {
    let mut stmt = catalog
        .conn
        .prepare("SELECT path, frame_index, id FROM assets")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            (PathBuf::from(r.get::<_, String>(0)?), r.get(1)?),
            r.get(2)?,
        ))
    })?;
    Ok(Owners(rows.collect::<std::result::Result<_, _>>()?))
}

impl Owners {
    fn is_free(&self, path: &Path, asset: &Asset) -> bool {
        let owner = self.0.get(&(path.to_path_buf(), asset.frame_index));
        owner.is_none_or(|id| *id == asset.id)
    }

    fn claim(&mut self, path: &Path, asset: &Asset) -> bool {
        let free = self.is_free(path, asset);
        if free {
            self.0
                .insert((path.to_path_buf(), asset.frame_index), asset.id);
        }
        free
    }
}

/// The match whose name, then folder, then parent folder and so on agree with
/// `old` for longest. `None` if no name matches or the best is a tie.
fn closest<'a>(old: &Path, matches: &'a [PathBuf]) -> Option<&'a PathBuf> {
    let shared = |path: &Path| {
        let ends = old.components().rev().zip(path.components().rev());
        ends.take_while(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
            .count()
    };
    let best = matches.iter().map(|m| shared(m)).max()?;
    let mut top = matches.iter().filter(|m| shared(m) == best);
    let only = top.next()?;
    (best > 0 && top.next().is_none()).then_some(only)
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
