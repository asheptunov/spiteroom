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

use std::collections::HashMap;
use std::ffi::OsStr;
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

/// The catalogued originals no export may write over, indexed by file name so
/// that checking a destination touches only the few that could be it.
///
/// Not covered: a catalogued path that is a symbolic link, under another name,
/// to the chosen destination.
#[derive(Default)]
pub(crate) struct Originals(HashMap<String, Vec<PathBuf>>);

impl Originals {
    pub(crate) fn new<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Self {
        let mut index = Self::default();
        for path in paths {
            if let Some(name) = path.file_name() {
                index
                    .0
                    .entry(folded(name))
                    .or_default()
                    .push(path.to_owned());
            }
        }
        index
    }

    /// Whether writing `dest` would land on an original. `resolve` is the only
    /// filesystem lookup, and a new export makes none: publishing it cannot
    /// overwrite anything.
    pub(crate) fn contains(
        &self,
        dest: &Path,
        replace: bool,
        resolve: &dyn Fn(&Path) -> Option<PathBuf>,
    ) -> bool {
        let spelled = folded(dest.as_os_str());
        if self.named(dest).any(|o| folded(o.as_os_str()) == spelled) {
            return true;
        }
        if !replace {
            return false;
        }
        let Some(real) = resolve(dest) else {
            return false;
        };
        // The destination may be a link to an original with another name.
        let renamed = real.file_name().map(folded) != dest.file_name().map(folded);
        let linked = renamed.then(|| self.named(&real)).into_iter().flatten();
        self.named(dest)
            .chain(linked)
            .any(|o| resolve(o).is_some_and(|o| o == real))
    }

    fn named(&self, path: &Path) -> impl Iterator<Item = &PathBuf> {
        path.file_name()
            .and_then(|name| self.0.get(&folded(name)))
            .into_iter()
            .flatten()
    }
}

/// Windows and macOS file names ignore case.
fn folded(name: &OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}
