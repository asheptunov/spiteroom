//! Deleting photos from disk, as opposed to [`Catalog::remove_asset`], which
//! only forgets them.
//!
//! The catalog entry and the file go together or not at all: if the Trash
//! refuses, the entry and its edits are still there to try again.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rusqlite::{Transaction, TransactionBehavior};

use crate::model::{Asset, AssetId};
use crate::originals::{assets_using, original_state, send_to_trash, OriginalState, Trash};
use crate::store::Catalog;
use crate::Result;

/// What [`delete_from_disk`] did, file by file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DeletionReport {
    /// Assets no longer in the catalog.
    pub removed: Vec<AssetId>,
    /// Files now in the Trash or Recycle Bin.
    pub trashed: Vec<PathBuf>,
    /// Files kept because other frames in the catalog use them.
    pub shared: Vec<PathBuf>,
    /// Files that could not be reached. Their catalog entries are kept.
    pub unavailable: Vec<PathBuf>,
    /// Files that are no longer the imported photo. Both are kept.
    pub changed: Vec<PathBuf>,
    /// Files the Trash refused, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// Remove `ids` from the catalog and move each file to the Trash once nothing
/// in the catalog uses it.
pub fn delete_from_disk(catalog: &Catalog, ids: &[AssetId], trash: Trash) -> DeletionReport {
    let mut report = DeletionReport::default();
    let mut files: BTreeMap<PathBuf, Vec<Asset>> = BTreeMap::new();
    for &id in ids {
        match catalog.get(id) {
            Ok(Some(asset)) => files.entry(asset.path.clone()).or_default().push(asset),
            Ok(None) => {}
            Err(e) => report.failed.push((PathBuf::new(), e.to_string())),
        }
    }
    for (path, mut assets) in files {
        assets.sort_by_key(|a| a.id);
        assets.dedup_by_key(|a| a.id);
        if !path.exists() {
            report.unavailable.push(path);
            continue;
        }
        match delete_file(catalog, &path, &assets, trash) {
            Ok(Outcome::Changed) => {
                report.changed.push(path);
                continue;
            }
            Ok(Outcome::Shared) => report.shared.push(path),
            Ok(Outcome::Trashed) => report.trashed.push(path),
            Err(reason) => {
                report.failed.push((path, reason));
                continue;
            }
        }
        report.removed.extend(assets.iter().map(|a| a.id));
    }
    report
}

enum Outcome {
    Trashed,
    Shared,
    Changed,
}

fn delete_file(
    catalog: &Catalog,
    path: &std::path::Path,
    assets: &[Asset],
    trash: Trash,
) -> std::result::Result<Outcome, String> {
    let (tx, users) = forget(catalog, path, assets).map_err(|e| e.to_string())?;
    if users > 0 {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(Outcome::Shared);
    }
    // Dropping `tx` on any early return restores the entries.
    match original_state(&assets[0]) {
        OriginalState::Same => {}
        OriginalState::Different => return Ok(Outcome::Changed),
        OriginalState::Unavailable => return Err("the file could not be read".into()),
    }
    send_to_trash(path, trash)?;
    tx.commit().map_err(|e| {
        format!("the file is in the Trash but the catalog could not be updated ({e}). Restore the file to keep the photo")
    })?;
    Ok(Outcome::Trashed)
}

/// Drop the rows inside an open transaction and count what else uses the file.
fn forget<'a>(
    catalog: &'a Catalog,
    path: &std::path::Path,
    assets: &[Asset],
) -> Result<(Transaction<'a>, usize)> {
    let tx = Transaction::new_unchecked(&catalog.conn, TransactionBehavior::Immediate)?;
    for asset in assets {
        catalog.remove_asset(asset.id)?;
    }
    let users = assets_using(catalog, path)?;
    Ok((tx, users))
}
