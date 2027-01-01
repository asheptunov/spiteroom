//! Deleting photos from disk, as opposed to [`Catalog::remove_asset`], which
//! only forgets them.
//!
//! The catalog entry and the file go together or not at all: if the Trash
//! refuses, the entry and its edits are still there to try again.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rusqlite::{Transaction, TransactionBehavior};

use crate::file_ops::FileIdentity;
use crate::model::{Asset, AssetId};
use crate::originals::{assets_using, is_unchanged};
use crate::store::Catalog;
use crate::trash::Trash;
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
    /// Files whose contents differ from the imported photo, including one that
    /// another program only added metadata to. The file and its entry are kept.
    pub changed: Vec<PathBuf>,
    /// Files the Trash refused, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// Remove `ids` from the catalog and move each file to the Trash once nothing
/// in the catalog uses it. Reads every file, so call it off the UI thread, with
/// a [second connection](crate::management::connect).
pub fn delete_from_disk(catalog: &Catalog, ids: &[AssetId], trash: &mut Trash) -> DeletionReport {
    delete_from_disk_with_progress(catalog, ids, trash, |_, _| {})
}

/// Report completed file groups, including failures, after each group's work
/// has finished. Shared source files count as a single group.
pub fn delete_from_disk_with_progress(
    catalog: &Catalog,
    ids: &[AssetId],
    trash: &mut Trash,
    progress: impl FnMut(usize, usize),
) -> DeletionReport {
    delete_from_disk_with_events(catalog, ids, trash, progress, |_| {})
}

/// Like [`delete_from_disk_with_progress`], and notify after each file-group
/// transaction commits. The event contains only the asset ids actually
/// removed by that transaction; failed, changed, or unprocessed ids are never
/// included. A shared file can commit multiple ids as one event.
pub fn delete_from_disk_with_events(
    catalog: &Catalog,
    ids: &[AssetId],
    trash: &mut Trash,
    mut progress: impl FnMut(usize, usize),
    mut committed: impl FnMut(&[AssetId]),
) -> DeletionReport {
    let mut report = DeletionReport::default();
    let mut files: BTreeMap<PathBuf, Vec<Asset>> = BTreeMap::new();
    for &id in ids {
        match catalog.get(id) {
            Ok(Some(asset)) => files.entry(asset.path.clone()).or_default().push(asset),
            Ok(None) => {}
            Err(e) => report.failed.push((PathBuf::new(), e.to_string())),
        }
    }
    let total = files.len();
    progress(0, total);
    for (index, (path, assets)) in files.into_iter().enumerate() {
        let removed_before = report.removed.len();
        delete_group(catalog, path, assets, trash, &mut report);
        if report.removed.len() > removed_before {
            committed(&report.removed[removed_before..]);
        }
        progress(index + 1, total);
    }
    report
}

fn delete_group(
    catalog: &Catalog,
    path: PathBuf,
    mut assets: Vec<Asset>,
    trash: &mut Trash,
    report: &mut DeletionReport,
) {
    assets.sort_by_key(|a| a.id);
    assets.dedup_by_key(|a| a.id);
    if !path.exists() {
        report.unavailable.push(path);
        return;
    }
    match delete_file(catalog, &path, &assets, trash) {
        Ok(Outcome::Changed) => {
            report.changed.push(path);
            return;
        }
        Ok(Outcome::Shared) => report.shared.push(path),
        Ok(Outcome::Trashed) => report.trashed.push(path),
        Err(reason) => {
            report.failed.push((path, reason));
            return;
        }
    }
    report.removed.extend(assets.iter().map(|a| a.id));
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
    trash: &mut Trash,
) -> std::result::Result<Outcome, String> {
    let text = |e: crate::CatalogError| e.to_string();
    // Reading the file comes first, so that the catalog is locked only briefly.
    let shared = assets_using(catalog, path).map_err(text)? > assets.len();
    let recorded = if shared {
        None
    } else {
        let unreadable = |e| format!("the file could not be read ({e})");
        Some(FileIdentity::read_with_hash(path).map_err(unreadable)?)
    };
    if let Some(file) = &recorded {
        // Another photo can share the name, size, capture second and camera, so
        // only the contents show that this is the photo that was catalogued.
        let same = |a: &Asset| file.sha256() == Some(a.content_hash.as_str());
        if !assets.iter().all(same) {
            return Ok(Outcome::Changed);
        }
    }
    // Dropping `tx` on any early return restores the entries.
    let (tx, users) = forget(catalog, path, assets).map_err(text)?;
    if users > 0 {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(Outcome::Shared);
    }
    if !recorded.is_some_and(|file| is_unchanged(path, &file)) {
        return Err("the file or its photos changed just now. Try again".into());
    }
    trash.take(path)?;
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
