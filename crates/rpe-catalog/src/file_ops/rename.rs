//! Atomic rename that refuses to replace an existing destination.
use super::sys;
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

/// Why a file kept its old name.
///
/// Every variant except [`RenameError::Io`] means nothing moved. After `Io`, a
/// network share may have applied the rename before the connection failed, so
/// recheck both paths with [`super::FileIdentity::recheck`] before continuing.
#[derive(Debug, thiserror::Error)]
pub enum RenameError {
    #[error("{} already exists", path.display())]
    DestinationExists { path: PathBuf },
    #[error("{} was not found", path.display())]
    SourceMissing { path: PathBuf },
    #[error("{} is on a different volume", dst.display())]
    DifferentVolume { src: PathBuf, dst: PathBuf },
    #[error("{} is in use by another application", path.display())]
    InUse { path: PathBuf, source: io::Error },
    /// The filesystem cannot rename without a risk of overwriting. There is no
    /// fallback on purpose: checking first and then renaming is a race. Publishing
    /// a new file has a safe alternative, so [`super::PendingFile`] handles this.
    #[error("this drive does not support renaming without a risk of overwriting: {source}")]
    Unsupported { path: PathBuf, source: io::Error },
    #[error("could not rename {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
}

/// Rename `src` to `dst` in one atomic step, failing if `dst` exists.
///
/// The operating system makes the existence check and the rename one operation,
/// so a file that another application creates at the last moment survives. A
/// change of case or Unicode form only (`img.arw` to `IMG.ARW`) succeeds on
/// filesystems that treat both spellings as one name. Files are never copied between volumes, and a symbolic link is
/// renamed rather than followed.
pub fn rename_noreplace(src: &Path, dst: &Path) -> Result<(), RenameError> {
    if src == dst {
        // Platforms disagree about renaming a file to itself.
        return match std::fs::symlink_metadata(src) {
            Ok(_) => Ok(()),
            Err(source) => Err(classify(src, dst, source)),
        };
    }
    // Windows treats a second hard link to the same file as free and drops the
    // old name. No bytes are lost, but the caller asked for a free name.
    #[cfg(windows)]
    if !differs_only_in_case(src, dst) && std::fs::symlink_metadata(dst).is_ok() {
        return Err(classify(src, dst, io::ErrorKind::AlreadyExists.into()));
    }
    match sys::rename_exclusive(src, dst) {
        Ok(()) => {}
        #[cfg(unix)]
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && is_alias(src, dst).unwrap_or(false) =>
        {
            // Both names resolve to the one directory entry, so there is no
            // other file for a plain rename to replace.
            std::fs::rename(src, dst).map_err(|source| classify(src, dst, source))?;
        }
        Err(source) => return Err(classify(src, dst, source)),
    }
    sys::sync_parent(dst);
    if src.parent() != dst.parent() {
        sys::sync_parent(src);
    }
    Ok(())
}

fn classify(src: &Path, dst: &Path, source: io::Error) -> RenameError {
    let path = src.to_path_buf();
    match source.kind() {
        io::ErrorKind::AlreadyExists => RenameError::DestinationExists {
            path: dst.to_path_buf(),
        },
        io::ErrorKind::CrossesDevices => RenameError::DifferentVolume {
            src: path,
            dst: dst.to_path_buf(),
        },
        // A missing destination folder reports the same error as a missing file.
        io::ErrorKind::NotFound
            if std::fs::symlink_metadata(src)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            RenameError::SourceMissing { path }
        }
        _ if sys::is_unsupported(&source) => RenameError::Unsupported { path, source },
        _ if sys::is_in_use(&source) => RenameError::InUse { path, source },
        _ => RenameError::Io { path, source },
    }
}

fn differs_only_in_case(src: &Path, dst: &Path) -> bool {
    src.parent() == dst.parent()
        && match (src.file_name(), dst.file_name()) {
            (Some(a), Some(b)) => folded(a) == folded(b),
            _ => false,
        }
}

/// Uppercase, like the filesystems, so every form of a letter such as Greek
/// sigma compares equal.
pub(crate) fn folded(name: &OsStr) -> String {
    name.to_string_lossy()
        .chars()
        .flat_map(char::to_uppercase)
        .collect()
}

/// Whether `dst` exists only because the filesystem ignores case or Unicode form
/// and it is `src` spelled differently. A hard link shares the file but has a directory
/// entry of its own, so it must count as a collision.
#[cfg(unix)]
fn is_alias(src: &Path, dst: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (Some(parent), Some(name)) = (src.parent(), src.file_name()) else {
        return Ok(false);
    };
    if dst.parent() != Some(parent) {
        return Ok(false);
    }
    let (a, b) = (
        std::fs::symlink_metadata(src)?,
        std::fs::symlink_metadata(dst)?,
    );
    if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
        return Ok(false);
    }
    // A file with one link has one directory entry, so both names must be it.
    if a.nlink() == 1 {
        return Ok(true);
    }
    if !differs_only_in_case(src, dst) {
        return Ok(false);
    }
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let name = folded(name);
    let mut entries = 0;
    for entry in std::fs::read_dir(parent)? {
        if folded(&entry?.file_name()) == name {
            entries += 1;
        }
    }
    Ok(entries == 1)
}
