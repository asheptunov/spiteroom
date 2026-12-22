//! Put finished export bytes on disk without risking a file the user did not
//! agree to replace (#528).
//!
//! The bytes are written under a private name (`rpe_catalog::file_ops`), so a
//! failure or a crash never leaves a partial file under the export's name.
//!
//! * A new export takes the requested name only if it is free, otherwise the
//!   next free one, so a file that appeared while the photo rendered is kept.
//! * A replacement the user confirmed is renamed over the previous file.
//!
//! On a filesystem without exclusive renames a new export is copied into place
//! instead, which still overwrites nothing but is not atomic (see
//! [`PendingFile::publish`]).

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use rpe_catalog::file_ops::{OnCollision, PendingFile, Publication, PublishError};

/// What to write. A seam so tests can fail part-way, as a full disk does.
pub(crate) type Fill<'a> = dyn Fn(&mut File) -> io::Result<()> + 'a;

/// Write to `dest`, returning the name actually used. With `replace`, `dest`
/// may be overwritten; otherwise an existing file is never touched.
pub(crate) fn publish(dest: &Path, replace: bool, fill: &Fill<'_>) -> io::Result<PathBuf> {
    let name = dest
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let dir = match dest.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let pending = PendingFile::create(dir).map_err(into_io)?;
    let mut file = OpenOptions::new().write(true).open(pending.path())?;
    fill(&mut file)?;
    file.sync_all()?;
    drop(file);
    if replace {
        std::fs::rename(pending.path(), dest)?;
        return Ok(dest.to_owned());
    }
    match pending
        .publish(name, OnCollision::Suffix)
        .map_err(into_io)?
    {
        Publication::Created(published) => Ok(published.keep().0),
        Publication::Existing(path) => Ok(path),
    }
}

fn into_io(error: PublishError) -> io::Error {
    match error {
        PublishError::Io { source, .. } => source,
        other => io::Error::other(other),
    }
}
/// Whether writing `dest` would land on the original at `original`.
pub(crate) fn is_original(dest: &Path, original: &Path) -> bool {
    if dest == original {
        return true;
    }
    matches!(
        (dest.canonicalize(), original.canonicalize()),
        (Ok(a), Ok(b)) if a == b
    )
}
