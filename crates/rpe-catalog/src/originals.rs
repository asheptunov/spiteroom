//! The rules for removing an original from disk. Everything that sends a photo
//! to the Trash goes through here, and nothing here deletes a file itself: the
//! caller supplies the Trash, and a refusal is always an error, never a
//! permanent delete.
//!
//! Extracting a burst does not remove it. [`review_burst`] decides whether the
//! original has become redundant, and only a [`BurstRemoval`] it returns, with
//! the person's [`Consent`], can act on that.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use rayon::prelude::*;
use rusqlite::params;

use crate::file_ops::{CheckDepth, FileIdentity, Recheck};
use crate::import::hash_file;
use crate::model::Asset;
use crate::store::Catalog;
use crate::trash::Trash;
use crate::Result;

/// Whether `path` still holds exactly the recorded file, contents included. The
/// last check before an original goes to the Trash: anything but a clear yes,
/// including a file that cannot be read, means it must not be touched.
pub(crate) fn is_unchanged(path: &Path, recorded: &FileIdentity) -> bool {
    recorded
        .recheck(path, CheckDepth::Content)
        .is_ok_and(Recheck::is_same)
}
/// Whether the file at an asset's path is still the photo that was imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginalState {
    Same,
    /// Another file now has this name, or the original was rewritten.
    /// Either way its contents are not the imported ones.
    Different,
    Unavailable,
}

/// Compare the file at each asset's path with the contents recorded at import,
/// and hand each answer to `checked` on this thread as soon as it is known, so
/// that what was settled survives if the run is stopped.
///
/// Only the SHA-256 can say `Same`: two photos from one burst can share a name,
/// size, capture time and camera. A file is read only when its size matches, and
/// once however many frames of it are asked about. An asset with no recorded
/// hash cannot be confirmed.
pub fn check_originals(
    assets: &[&Asset],
    mut checked: impl FnMut(&Asset, OriginalState) -> Result<()>,
) -> Result<()> {
    let mut files: BTreeMap<&Path, Vec<&Asset>> = BTreeMap::new();
    for &asset in assets {
        files.entry(&asset.path).or_default().push(asset);
    }
    std::thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        scope.spawn(move || {
            files
                .into_par_iter()
                .try_for_each_with(send, |send, (path, frames)| {
                    send.send(file_states(path, &frames))
                })
        });
        for (asset, state) in receive.into_iter().flatten() {
            checked(asset, state)?;
        }
        Ok(())
    })
}

fn file_states<'a>(path: &Path, frames: &[&'a Asset]) -> Vec<(&'a Asset, OriginalState)> {
    let meta = std::fs::metadata(path);
    let size = meta.ok().map(|m| (m.is_file(), m.len()));
    let fits = |a: &Asset| size == Some((true, a.file_size));
    let readable = frames.iter().any(|a| fits(a) && !a.content_hash.is_empty());
    let hash = readable.then(|| hash_file(path).ok()).flatten();
    let state = |a: &Asset| match &hash {
        _ if size.is_none() => OriginalState::Unavailable,
        _ if !fits(a) => OriginalState::Different,
        _ if a.content_hash.is_empty() => OriginalState::Unavailable,
        Some(hash) if *hash == a.content_hash => OriginalState::Same,
        Some(_) => OriginalState::Different,
        None => OriginalState::Unavailable,
    };
    frames.iter().map(|&a| (a, state(a))).collect()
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

/// An original burst whose frames were all extracted during an import. A
/// candidate for removal, not a decision: see [`review_burst`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BurstOriginal {
    pub path: PathBuf,
    /// Frames the file held when it was read.
    pub frames: usize,
    /// The file as it was read, with its content hash.
    pub identity: FileIdentity,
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
    let size = |path: &Path| FileIdentity::read(path).ok().map(|file| file.size());
    if size(&burst.path) != Some(burst.identity.size()) {
        return Err("the original changed or is unavailable".into());
    }
    let hash = burst
        .identity
        .sha256()
        .ok_or("its contents were not recorded")?;
    let mut frames = Vec::new();
    let mut files = HashSet::new();
    for frame in 0..burst.frames {
        let origin = roll_origin(hash, frame as u32);
        let asset = catalog
            .find_by_roll_origin(&origin)
            .map_err(db)?
            .ok_or_else(|| format!("frame {} is not in the catalog", frame + 1))?;
        let separate = asset.path != burst.path && files.insert(asset.path.clone());
        if size(&asset.path) != Some(asset.file_size) || !separate {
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
    pub fn remove(&self, _consent: Consent, trash: &mut Trash) -> std::result::Result<(), String> {
        for (path, hash) in &self.frames {
            if hash_file(path).ok().as_ref() != Some(hash) {
                return Err(format!("{} changed or is unavailable", path.display()));
            }
        }
        let path = &self.original.path;
        if !is_unchanged(path, &self.original.identity) {
            return Err("the original changed or is unavailable".into());
        }
        trash.take(path)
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
    trash: &mut Trash,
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
