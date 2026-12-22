//! Putting new files into a folder that already holds someone's photos.
//!
//! Bytes are written into a private staging folder beside the destination,
//! verified there, and only then given their final name, which must be free.
//! A partial or wrong file is therefore never visible under a photo's name, and
//! cleaning up can only ever touch what this import wrote.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use super::backend::ImportBackend;
use super::hash_file;

type Outcome<T> = std::result::Result<T, String>;

const STAGING_PREFIX: &str = ".spiteroom-import-";

/// Whether a folder is an import's staging area. Scans skip these: one left by
/// a crash can hold a half-written file.
pub(crate) fn is_staging(name: &OsStr) -> bool {
    name.to_string_lossy().starts_with(STAGING_PREFIX)
}

/// A folder only this import writes to, removed with its contents on drop.
pub(super) struct Staging {
    dir: PathBuf,
}

impl Staging {
    pub(super) fn new(dest: &Path) -> Outcome<Staging> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let fail = |e: io::Error| format!("creating {}: {e}", dest.display());
        fs::create_dir_all(dest).map_err(fail)?;
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = dest.join(format!("{STAGING_PREFIX}{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Staging { dir }),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(fail(e)),
            }
        }
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // Not remove_dir_all: this folder holds files only, and nothing here
        // should ever be able to walk into a directory it did not create.
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let _ = remove_own(&entry.path());
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

/// Remove a file this import wrote. Copies inherit a camera's write protection,
/// which Windows would otherwise let block the removal.
fn remove_own(path: &Path) -> io::Result<()> {
    make_writable(path)?;
    fs::remove_file(path)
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

/// A file this import published. Dropping it removes the file again unless the
/// catalog took it over, so a failure or cancellation at any later point leaves
/// nothing behind.
pub(super) struct CreatedFile {
    path: PathBuf,
    hash: String,
    kept: AtomicBool,
}

impl CreatedFile {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// The catalog now refers to this file.
    pub(super) fn keep(&self) {
        self.kept.store(true, Ordering::Relaxed);
    }
}

impl Drop for CreatedFile {
    fn drop(&mut self) {
        // The hash check spares a file that someone has since put in its place.
        if !*self.kept.get_mut() && hash_file(&self.path).ok().as_ref() == Some(&self.hash) {
            let _ = remove_own(&self.path);
        }
    }
}

/// Where a file ended up.
pub(super) enum Landed {
    Created(CreatedFile),
    /// The same bytes were already there.
    Existing(PathBuf),
}

/// `stem.ext`, then `stem-1.ext`, `stem-2.ext`, …
fn names<'a>(stem: &'a str, ext: Option<&'a str>) -> impl Iterator<Item = String> + 'a {
    let ext = ext.map(|e| format!(".{e}")).unwrap_or_default();
    (0..1000).map(move |n| match n {
        0 => format!("{stem}{ext}"),
        n => format!("{stem}-{n}{ext}"),
    })
}

fn split_name(filename: &str) -> (&str, Option<&str>) {
    match filename.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, Some(ext)),
        _ => (filename, None),
    }
}

fn holds(path: &Path, size: u64, hash: &str) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == size)
        && hash_file(path).is_ok_and(|h| h == hash)
}

/// Copy `src`, whose content is known to be `hash`, into `dir`.
pub(super) fn copy_into(
    src: &Path,
    dir: &Path,
    size: u64,
    hash: &str,
    backend: &dyn ImportBackend,
) -> Outcome<Landed> {
    let filename = src.file_name().unwrap_or_default().to_string_lossy();
    let (stem, ext) = split_name(&filename);
    // An interrupted run may already have copied these bytes.
    for name in names(stem, ext) {
        let path = dir.join(name);
        if fs::symlink_metadata(&path).is_err() {
            break;
        }
        if holds(&path, size, hash) {
            return Ok(Landed::Existing(path));
        }
    }
    let staging = Staging::new(dir)?;
    let staged = staging.path(&filename);
    backend
        .copy(src, &staged)
        .map_err(|e| format!("copying to {}: {e}", dir.display()))?;
    if seal(&staged)? != hash {
        return Err("the copy does not match the source, which may have changed".into());
    }
    publish(&staged, dir, &filename, hash).map(Landed::Created)
}

/// Flush a staged file to disk and return the hash of what is there.
pub(super) fn seal(staged: &Path) -> Outcome<String> {
    let fail = |e: io::Error| format!("writing {}: {e}", staged.display());
    make_writable(staged).map_err(fail)?;
    let file = fs::OpenOptions::new().write(true).open(staged);
    file.and_then(|f| f.sync_all()).map_err(fail)?;
    hash_file(staged).map_err(fail)
}

/// Move a finished file to the first free variation of `filename` in `dir`.
pub(super) fn publish(
    staged: &Path,
    dir: &Path,
    filename: &str,
    hash: &str,
) -> Outcome<CreatedFile> {
    let (stem, ext) = split_name(filename);
    for name in names(stem, ext) {
        let path = dir.join(name);
        match rename_noreplace(staged, &path) {
            Ok(()) => {
                return Ok(CreatedFile {
                    path,
                    hash: hash.to_string(),
                    kept: AtomicBool::new(false),
                })
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("writing {}: {e}", path.display())),
        }
    }
    Err(format!("no free name for {filename} in {}", dir.display()))
}

/// Placeholder until #523 lands `file_ops::rename_noreplace`. The lock makes it
/// safe between this process's workers, but another program can still take the
/// name between the check and the rename.
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    static PUBLISHING: Mutex<()> = Mutex::new(());
    let _guard = PUBLISHING.lock().unwrap_or_else(|e| e.into_inner());
    match fs::symlink_metadata(to) {
        Err(e) if e.kind() == ErrorKind::NotFound => fs::rename(from, to),
        Err(e) => Err(e),
        Ok(_) => Err(ErrorKind::AlreadyExists.into()),
    }
}

#[cfg(test)]
#[path = "landing_tests.rs"]
mod tests;
