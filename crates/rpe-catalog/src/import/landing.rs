//! Files an import writes into a folder that already holds someone's photos.
//!
//! [`crate::file_ops`] writes and names them safely. This module decides how
//! long they live: until the catalog refers to a file it belongs to the import,
//! which takes it back on any failure, cancellation or duplicate, and reports
//! the ones it cannot take back.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::backend::ImportBackend;
use super::ProbePlan;
use crate::file_ops::{
    is_partial_name, FileIdentity, IdentityMatch, OnCollision, PendingFile, Publication,
    PublishedFile, Recheck, Removal,
};

type Outcome<T> = std::result::Result<T, String>;

/// Whether a file or folder is an import's unfinished work. Scans skip these:
/// one left by a crash can hold half a photo. Folders with this prefix were used
/// before files got private names of their own.
pub(crate) fn is_private(name: &OsStr) -> bool {
    is_partial_name(name)
        || name
            .to_string_lossy()
            .starts_with(concat!(env!("RPE_BRAND_PRIVATE_PREFIX"), "import-"))
}

/// Files an import wrote, does not need and could not remove, with the reason.
/// Read it after the import's [`ProbePlan`] and every result are gone, since
/// those hold on to files that may still be used.
#[derive(Clone, Default)]
pub struct LeftBehind(Arc<Mutex<Vec<(PathBuf, String)>>>);

impl LeftBehind {
    pub fn take(&self) -> Vec<(PathBuf, String)> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn push(&self, path: &Path, reason: String) {
        let mut files = self.0.lock().unwrap_or_else(|e| e.into_inner());
        files.push((path.to_path_buf(), reason));
    }
}

/// A file this import published, shared by every candidate that points at it.
/// Dropping the last reference removes it unless the catalog took it over.
pub(super) struct CreatedFile {
    path: PathBuf,
    identity: FileIdentity,
    /// `None` once kept.
    file: Mutex<Option<PublishedFile>>,
    backend: Arc<dyn ImportBackend>,
    left_behind: LeftBehind,
}

impl CreatedFile {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn identity(&self) -> &FileIdentity {
        &self.identity
    }

    /// The catalog now refers to this file. Returns whether this was news.
    pub(super) fn keep(&self) -> bool {
        let file = self.file.lock().unwrap_or_else(|e| e.into_inner()).take();
        file.map(PublishedFile::keep).is_some()
    }
}

impl Drop for CreatedFile {
    fn drop(&mut self) {
        let file = self.file.get_mut().unwrap_or_else(|e| e.into_inner());
        let Some(file) = file.take() else {
            return;
        };
        let reason = match self.backend.discard(file) {
            Ok(Removal::Removed | Removal::Kept(Recheck::Missing)) => return,
            // Another file has the name now, so there is nothing of ours to report.
            Ok(Removal::Kept(Recheck::Present(IdentityMatch::Different))) => return,
            Ok(Removal::Kept(Recheck::Unreachable)) => "its folder is unavailable".into(),
            Ok(Removal::Kept(_)) => "it changed after the import wrote it".into(),
            Err(e) => e.to_string(),
        };
        self.left_behind.push(&self.path, reason);
    }
}

/// Where a file ended up.
pub(super) enum Landed {
    Created(Arc<CreatedFile>),
    /// The same bytes were already there. Not this import's to remove.
    Existing(PathBuf),
}

/// Start a private file in `dir`, creating the folder if needed.
pub(super) fn start(dir: &Path, plan: &ProbePlan) -> Outcome<PendingFile> {
    if let Some(dest) = &plan.destination {
        dest.prepare(dir)
    } else {
        fs::create_dir_all(dir)
    }
    .map_err(|e| format!("creating {}: {e}", dir.display()))?;
    PendingFile::create(dir).map_err(|e| e.to_string())
}

/// Give a finished file its final name. Nothing refers to it yet: the catalog
/// entry comes later, and only then is the file kept.
pub(super) fn publish(
    pending: PendingFile,
    name: &OsStr,
    on_collision: OnCollision,
    plan: &ProbePlan,
) -> Outcome<Landed> {
    let published = pending.publish(name, on_collision);
    Ok(match published.map_err(|e| e.to_string())? {
        Publication::Existing(path) => Landed::Existing(path),
        Publication::Created(file) => Landed::Created(Arc::new(CreatedFile {
            path: file.path().to_path_buf(),
            identity: file.identity().clone(),
            file: Mutex::new(Some(file)),
            backend: plan.backend.clone(),
            left_behind: plan.left_behind.clone(),
        })),
    })
}

/// Copy `src`, whose content is known to be `hash`, into `dir`.
pub(super) fn copy_into(src: &Path, dir: &Path, hash: &str, plan: &ProbePlan) -> Outcome<Landed> {
    let mut pending = start(dir, plan)?;
    let copied = plan.backend.copy(src, pending.path());
    // Copies inherit a camera's write protection, which would block both the
    // cleanup of a failed copy and publishing a good one.
    let writable = make_writable(pending.path());
    copied
        .and(writable)
        .map_err(|e| format!("copying to {}: {e}", dir.display()))?;
    pending.expect_sha256(hash);
    let name = src.file_name().unwrap_or_default();
    // An interrupted run may already have copied these bytes.
    publish(pending, name, OnCollision::ReuseIdentical, plan)
}

/// Lift the owner's write protection from a file this import wrote.
// The lint warns about Unix modes, which the `cfg(unix)` branch sets itself.
#[cfg_attr(not(unix), allow(clippy::permissions_set_readonly_false))]
fn make_writable(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    if !permissions.readonly() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(permissions.mode() | 0o200);
    }
    #[cfg(not(unix))]
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)
}

#[cfg(test)]
#[path = "landing_tests.rs"]
mod tests;
