//! The rules for removing an original from disk. Everything that sends a photo
//! to the Trash goes through here, and nothing here deletes a file itself: the
//! caller supplies the Trash, and a refusal is always an error, never a
//! permanent delete.
//!
//! Extracting a burst does not remove it. [`review_burst`] decides whether the
//! original has become redundant, and only a [`BurstRemoval`] it returns, with
//! the person's [`Consent`], can act on that.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::params;

use crate::import::hash_file;
use crate::model::Asset;
use crate::store::Catalog;
use crate::{recycle_bin, Result};

/// Moves one file to the Trash or Recycle Bin, or says why it could not.
pub type Trash<'a> = &'a dyn Fn(&Path) -> std::result::Result<(), String>;

/// Size and modification time: a cheap way to notice that a file was touched
/// between two steps that already know its contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    /// `None` unless `path` is a regular file that can be read.
    pub(crate) fn of(path: &Path) -> Option<Stamp> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        meta.is_file().then(|| Stamp {
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

/// Whether the file at an asset's path is still the photo that was imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginalState {
    Same,
    /// Another file now has this name, or the original was rewritten.
    Different,
    Unavailable,
}

/// Compare the file at `asset.path` with the catalog's record of it. Reads the
/// capture time when both sides have one, since cameras reuse names and many
/// write every file at one size, and falls back to hashing the whole file.
pub fn original_state(asset: &Asset) -> OriginalState {
    let Ok(meta) = std::fs::metadata(&asset.path) else {
        return OriginalState::Unavailable;
    };
    if !meta.is_file() || meta.len() != asset.file_size {
        return OriginalState::Different;
    }
    let recorded = &asset.metadata;
    if recorded.captured_at.is_some() {
        if let Ok(found) = rpe_core::probe_frame(&asset.path, asset.frame_index as usize) {
            let same = (&found.captured_at, &found.make, &found.model)
                == (&recorded.captured_at, &recorded.make, &recorded.model);
            return if same {
                OriginalState::Same
            } else {
                OriginalState::Different
            };
        }
    }
    match hash_file(&asset.path) {
        Ok(hash) if hash == asset.content_hash => OriginalState::Same,
        Ok(_) => OriginalState::Different,
        Err(_) => OriginalState::Unavailable,
    }
}

/// Assets, hidden ones included, that use the file at `path`. Also catches the
/// same file recorded under another spelling (letter case, a mapped drive).
pub(crate) fn assets_using(catalog: &Catalog, path: &Path) -> Result<usize> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let real = path.canonicalize().ok();
    let mut stmt = catalog
        .conn
        .prepare("SELECT path FROM assets WHERE path = ?1 OR lower(filename) = lower(?2)")?;
    let rows = stmt.query_map(params![path.to_string_lossy(), name], |r| {
        r.get::<_, String>(0)
    })?;
    let mut users = 0;
    for row in rows {
        let other = PathBuf::from(row?);
        let same = other == path || (real.is_some() && other.canonicalize().ok() == real);
        users += usize::from(same);
    }
    Ok(users)
}

/// Move one file to the Trash. Fails, leaving the file alone, when the file
/// could not be restored from there or is still in place afterwards.
pub(crate) fn send_to_trash(path: &Path, trash: Trash) -> std::result::Result<(), String> {
    send_if(&recycle_bin::check, path, trash)
}

fn send_if(recoverable: Trash, path: &Path, trash: Trash) -> std::result::Result<(), String> {
    recoverable(path)?;
    trash(path)?;
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err("the file could not be moved to the Trash".into()),
    }
}

/// An original burst whose frames were all extracted during an import. A
/// candidate for removal, not a decision: see [`review_burst`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurstOriginal {
    pub path: PathBuf,
    pub content_hash: String,
    /// Frames the file held when it was read.
    pub frames: usize,
    pub file_size: u64,
}

/// Proof that a person agreed to remove the bursts they were shown. Create it
/// only in response to that choice.
#[derive(Debug, Clone, Copy)]
pub struct Consent(());

impl Consent {
    pub fn given_by_user() -> Consent {
        Consent(())
    }
}

/// A burst every frame of which has its own catalogued DNG.
#[derive(Debug, Clone)]
pub struct BurstRemoval {
    original: BurstOriginal,
    /// Each frame's DNG and the content recorded when it was verified.
    frames: Vec<(PathBuf, String)>,
}

/// Decide whether `burst` may be offered for removal, or explain why it must be
/// kept. Reads the catalog and file sizes only, so it is quick enough for the
/// UI thread; [`BurstRemoval::remove`] checks contents.
pub fn review_burst(
    catalog: &Catalog,
    burst: &BurstOriginal,
) -> std::result::Result<BurstRemoval, String> {
    let db = |e: crate::CatalogError| format!("the catalog could not be read ({e})");
    if assets_using(catalog, &burst.path).map_err(db)? > 0 {
        return Err("photos in the catalog still use this file".into());
    }
    if Stamp::of(&burst.path).map(|s| s.len) != Some(burst.file_size) {
        return Err("the original changed or is unavailable".into());
    }
    let mut frames = Vec::new();
    let mut files = HashSet::new();
    for frame in 0..burst.frames {
        let origin = roll_origin(&burst.content_hash, frame as u32);
        let asset = catalog
            .find_by_roll_origin(&origin)
            .map_err(db)?
            .ok_or_else(|| format!("frame {} is not in the catalog", frame + 1))?;
        let len = Stamp::of(&asset.path).map(|s| s.len);
        let separate = asset.path != burst.path && files.insert(asset.path.clone());
        if len != Some(asset.file_size) || !separate {
            return Err(format!("the DNG for frame {} is unavailable", frame + 1));
        }
        frames.push((asset.path, asset.content_hash));
    }
    if frames.len() < 2 {
        return Err("this file is not a burst".into());
    }
    Ok(BurstRemoval {
        original: burst.clone(),
        frames,
    })
}

impl BurstRemoval {
    pub fn original(&self) -> &BurstOriginal {
        &self.original
    }

    /// Re-read every DNG and the original, then move the original to the Trash.
    /// Needs no catalog, so it can run off the UI thread. Any error means the
    /// original was kept.
    pub fn remove(&self, _consent: Consent, trash: Trash) -> std::result::Result<(), String> {
        for (path, hash) in &self.frames {
            if hash_file(path).ok().as_ref() != Some(hash) {
                return Err(format!("{} changed or is unavailable", path.display()));
            }
        }
        let path = &self.original.path;
        let before = Stamp::of(path);
        let unchanged = before.is_some()
            && hash_file(path).ok().as_ref() == Some(&self.original.content_hash)
            && Stamp::of(path) == before;
        if !unchanged {
            return Err("the original changed or is unavailable".into());
        }
        send_to_trash(path, trash)
    }
}

/// What [`remove_bursts`] did with each file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BurstRemovalReport {
    pub removed: Vec<PathBuf>,
    /// Originals still in place, with the reason.
    pub kept: Vec<(PathBuf, String)>,
}

/// Review and remove each burst in turn; one refusal does not affect the rest.
pub fn remove_bursts(
    catalog: &Catalog,
    bursts: &[BurstOriginal],
    consent: Consent,
    trash: Trash,
) -> BurstRemovalReport {
    let mut report = BurstRemovalReport::default();
    for burst in bursts {
        let path = burst.path.clone();
        match review_burst(catalog, burst).and_then(|ready| ready.remove(consent, trash)) {
            Ok(()) => report.removed.push(path),
            Err(reason) => report.kept.push((path, reason)),
        }
    }
    report
}

/// The provenance key an extracted frame carries in the catalog.
pub(crate) fn roll_origin(container_hash: &str, frame: u32) -> String {
    format!("{container_hash}:{frame}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_could_not_be_restored_never_reaches_the_trash() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.arw");
        std::fs::write(&path, b"photo").unwrap();
        let refused = send_if(&|_| Err("bin is off".into()), &path, &|_| {
            panic!("the Trash was called")
        });
        assert_eq!(refused, Err("bin is off".to_string()));
        assert!(path.exists());
        let erase = |p: &Path| std::fs::remove_file(p).map_err(|e| e.to_string());
        assert_eq!(send_if(&|_| Ok(()), &path, &erase), Ok(()));
    }
}
