//! Background-safe candidate verification and atomic relink application.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;
use rusqlite::{Transaction, TransactionBehavior};

use super::relink_candidate::{closest, Candidate};
use super::{
    candidate_paths, effective_missing, target_ids, RelinkOptions, RelinkReport, RelinkSearch,
};
use crate::error::Result;
use crate::file_ops::FileIdentity;
use crate::model::{Asset, AssetId};
use crate::store::Catalog;
use crate::volume;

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
}

/// The captured identity of a single-photo target. A delayed worker apply uses
/// this as a compare-and-swap guard before touching catalog rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelinkExpectedTarget {
    pub id: AssetId,
    pub path: PathBuf,
    pub content_hash: String,
    pub frame_index: u32,
}

impl RelinkExpectedTarget {
    pub fn capture(asset: &Asset) -> Self {
        Self {
            id: asset.id,
            path: asset.path.clone(),
            content_hash: asset.content_hash.clone(),
            frame_index: asset.frame_index,
        }
    }

    pub fn matches(&self, asset: &Asset) -> bool {
        self.id == asset.id
            && self.path == asset.path
            && self.content_hash == asset.content_hash
            && self.frame_index == asset.frame_index
    }
}

impl RelinkPreview {
    /// Apply from a caller-owned connection. Synchronous callers should avoid
    /// using this on the UI thread for large candidate files.
    pub fn apply(self, catalog: &Catalog) -> Result<RelinkReport> {
        let matches = self
            .files
            .into_iter()
            .map(|(path, identity)| Candidate { path, identity });
        apply_matches(
            catalog,
            &self.options,
            self.attempted,
            matches,
            ApplyGuards::default(),
            &AtomicBool::new(false),
        )
    }

    /// Apply synchronously with transaction-time guards for selected rows.
    pub fn apply_expected(
        self,
        catalog: &Catalog,
        expected_targets: &[RelinkExpectedTarget],
    ) -> Result<RelinkReport> {
        let matches = self
            .files
            .into_iter()
            .map(|(path, identity)| Candidate { path, identity });
        apply_matches(
            catalog,
            &self.options,
            self.attempted,
            matches,
            ApplyGuards {
                catalog: None,
                targets: expected_targets,
            },
            &AtomicBool::new(false),
        )
    }

    /// Apply on a worker-owned catalog connection. The target row and catalog
    /// path are checked inside the write transaction; candidate bytes are
    /// rehashed immediately before any path update.
    pub fn apply_checked(
        self,
        catalog: &Catalog,
        expected_catalog: &Path,
        expected_target: Option<&RelinkExpectedTarget>,
        cancel: &AtomicBool,
    ) -> Result<RelinkReport> {
        self.apply_checked_targets(
            catalog,
            expected_catalog,
            expected_target
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
                .as_slice(),
            cancel,
        )
    }

    /// Apply with a compare-and-swap guard for each selected row. This also
    /// supports delayed grouped choices such as all frames of one burst.
    pub fn apply_checked_targets(
        self,
        catalog: &Catalog,
        expected_catalog: &Path,
        expected_targets: &[RelinkExpectedTarget],
        cancel: &AtomicBool,
    ) -> Result<RelinkReport> {
        let matches = self
            .files
            .into_iter()
            .map(|(path, identity)| Candidate { path, identity });
        apply_matches(
            catalog,
            &self.options,
            self.attempted,
            matches,
            ApplyGuards {
                catalog: Some(expected_catalog),
                targets: expected_targets,
            },
            cancel,
        )
    }
}

fn unavailable(catalog: &Catalog) -> Result<Vec<Asset>> {
    Ok(catalog
        .all_assets()?
        .into_iter()
        .filter(effective_missing)
        .collect())
}

#[derive(Default)]
struct ApplyGuards<'a> {
    catalog: Option<&'a Path>,
    targets: &'a [RelinkExpectedTarget],
}

fn apply_matches(
    catalog: &Catalog,
    options: &RelinkOptions,
    attempted: usize,
    matches: impl IntoIterator<Item = Candidate>,
    guards: ApplyGuards<'_>,
    cancel: &AtomicBool,
) -> Result<RelinkReport> {
    apply_matches_with_checkpoint(catalog, options, attempted, matches, guards, cancel, || {})
}

fn apply_matches_with_checkpoint(
    catalog: &Catalog,
    options: &RelinkOptions,
    attempted: usize,
    matches: impl IntoIterator<Item = Candidate>,
    guards: ApplyGuards<'_>,
    cancel: &AtomicBool,
    after_final_revalidation: impl FnOnce(),
) -> Result<RelinkReport> {
    // Candidate discovery and initial hashing happen before this point. Lock
    // first, then read the rows and path owners that will authorize writes.
    // This prevents a stale eligibility or ownership snapshot from being
    // applied after another catalog connection has changed it.
    let tx = Transaction::new_unchecked(&catalog.conn, TransactionBehavior::Immediate)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(std::io::Error::other("relink canceled").into());
    }
    if let Some(expected_path) = guards.catalog {
        if catalog.path() != Some(expected_path) {
            return Err(std::io::Error::other("catalog changed during relink").into());
        }
    }
    for expected in guards.targets {
        let current = catalog
            .get(expected.id)?
            .ok_or_else(|| std::io::Error::other("target photo was removed during relink"))?;
        if !expected.matches(&current) {
            return Err(std::io::Error::other("target photo changed during relink").into());
        }
    }
    let unavailable = unavailable(catalog)?;
    if unavailable.is_empty() {
        return Ok(RelinkReport::default());
    }
    let mut owners = owners(catalog)?;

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
    let mut by_hash: HashMap<String, Vec<Candidate>> = HashMap::new();
    for candidate in matches {
        if let Some(hash) = candidate.hash() {
            by_hash.entry(hash.to_owned()).or_default().push(candidate);
        }
    }

    let mut waiting = Vec::new();
    let mut verified_updates = Vec::new();
    // Photos the evidence places exactly go first, so that one of several
    // identical files is not taken by a photo that would accept any of them.
    for asset in &eligible {
        let Some(matches) = by_hash.get(&asset.content_hash) else {
            report.still_missing.push(asset.id);
            continue;
        };
        // Re-hash candidates on the writer worker under the catalog lock.
        let mut current = Vec::new();
        for candidate in matches {
            if cancel.load(Ordering::Relaxed) {
                return Err(std::io::Error::other("relink canceled").into());
            }
            if candidate.matches_hash(&asset.content_hash) {
                current.push(candidate.clone());
            }
        }
        if current.is_empty() {
            report.still_missing.push(asset.id);
            continue;
        }
        let picked = match &options.search {
            RelinkSearch::File(file) if target_ids.contains(&asset.id) => {
                current.iter().find(|candidate| candidate.path == *file)
            }
            _ => None,
        };
        if let Some(candidate) = picked.filter(|candidate| !owners.is_free(&candidate.path, asset))
        {
            // Never swap the user's choice for another file.
            report.already_used.push((asset.id, candidate.path.clone()));
            continue;
        }
        match picked.or_else(|| closest(&asset.path, &current)) {
            Some(candidate)
                if candidate.matches_hash(&asset.content_hash)
                    && owners.claim(&candidate.path, asset) =>
            {
                crate::organization::locations::relink_verified(
                    catalog,
                    asset.id,
                    &candidate.path,
                )?;
                verified_updates.push((candidate.clone(), asset.content_hash.clone()));
                report.relinked.push((asset.id, candidate.path.clone()));
            }
            _ => waiting.push((asset, current)),
        }
    }
    for (asset, matches) in waiting {
        let mut current = Vec::new();
        for candidate in matches {
            if cancel.load(Ordering::Relaxed) {
                return Err(std::io::Error::other("relink canceled").into());
            }
            if candidate.matches_hash(&asset.content_hash) {
                current.push(candidate);
            }
        }
        if current.is_empty() {
            report.still_missing.push(asset.id);
            continue;
        }
        let mut free: Vec<_> = current
            .iter()
            .filter(|candidate| owners.is_free(&candidate.path, asset))
            .cloned()
            .collect();
        match free.len() {
            0 => report
                .already_used
                .push((asset.id, current[0].path.clone())),
            1 => {
                let candidate = free.remove(0);
                if !candidate.matches_hash(&asset.content_hash) {
                    report.still_missing.push(asset.id);
                    continue;
                }
                if owners.claim(&candidate.path, asset) {
                    crate::organization::locations::relink_verified(
                        catalog,
                        asset.id,
                        &candidate.path,
                    )?;
                    verified_updates.push((candidate.clone(), asset.content_hash.clone()));
                    report.relinked.push((asset.id, candidate.path));
                } else {
                    report.already_used.push((asset.id, candidate.path));
                }
            }
            _ => {
                report.ambiguous.push((
                    asset.id,
                    free.into_iter().map(|candidate| candidate.path).collect(),
                ));
                report
                    .ambiguous_targets
                    .push(RelinkExpectedTarget::capture(asset));
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(std::io::Error::other("relink canceled").into());
    }
    // Recheck every path already staged in this transaction. A later match
    // may take time to hash; if an earlier file changed meanwhile, roll back
    // the whole batch instead of committing a path to stale bytes.
    for (candidate, expected_hash) in &verified_updates {
        if cancel.load(Ordering::Relaxed) || !candidate.matches_hash(expected_hash) {
            return Err(std::io::Error::other("candidate changed before relink commit").into());
        }
    }
    after_final_revalidation();
    // Cancellation may arrive during the final hash above. This last load is
    // the commit boundary: after it, a successful commit wins cancellation.
    if cancel.load(Ordering::Relaxed) {
        return Err(std::io::Error::other("relink canceled before commit").into());
    }
    tx.commit()?;
    report.relinked.sort_by_key(|(id, _)| *id);
    report.ambiguous.sort_by_key(|(id, _)| *id);
    report.ambiguous_targets.sort_by_key(|target| target.id);
    report.already_used.sort_by_key(|(id, _)| *id);
    report.still_missing.sort_unstable();
    Ok(report)
}

use super::relink_owners::owners;

#[cfg(test)]
#[path = "relink_worker_tests.rs"]
mod tests;
