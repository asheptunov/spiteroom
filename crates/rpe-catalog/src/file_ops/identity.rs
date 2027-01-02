//! Recording which file a path meant, and checking it again later.
use super::sys;
use crate::import::{hash_file, hash_file_until};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// What the platform reports about a file without reading its contents.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub volume: u64,
    pub file_id: Option<u128>,
    pub id_stable: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Enough about a file to recognise it later, even under another name.
///
/// Record one before a multi-step operation, store it if the operation must
/// survive a restart, and recheck it before each move or deletion. Include the
/// content hash whenever the record may outlive the process. Without it, a file
/// on exFAT, FAT or some network drives can never be confirmed, because their
/// file ids may change on a rename or reconnection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    volume: u64,
    /// Hexadecimal, because ids are 128 bits wide and JSON numbers are not.
    file_id: Option<String>,
    /// Whether the filesystem keeps `file_id` across renames and remounts.
    id_stable: bool,
    size: u64,
    /// Nanoseconds since 1970.
    modified_ns: Option<i64>,
    sha256: Option<String>,
}

/// Whether two identities describe one file.
///
/// Only [`IdentityMatch::Same`] permits moving or deleting the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityMatch {
    /// The recorded file with the recorded contents.
    Same,
    /// Another file.
    Different,
    /// Not provable either way: the file was edited in place, was replaced by an
    /// identical copy, or its drive has no lasting file ids and there is no hash.
    Uncertain,
}

/// What a path holds now, compared with a recorded identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recheck {
    Present(IdentityMatch),
    /// The folder is available and has no such file.
    Missing,
    /// The folder is unavailable, or its drive letter now belongs to another
    /// volume. The file may still exist, so keep any pending work.
    Unreachable,
}

impl Recheck {
    /// The only answer that permits moving or deleting the file.
    pub fn is_same(self) -> bool {
        self == Recheck::Present(IdentityMatch::Same)
    }
}

/// How much evidence a recheck needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckDepth {
    /// Accept a lasting file id with an unchanged size and date. The contents are
    /// read only when that is inconclusive.
    Quick,
    /// Always read the contents. Use this before deleting anything. The result is
    /// `Uncertain` when the record has no hash.
    Content,
}

impl FileIdentity {
    /// Describe the regular file at `path` without reading it. This works while
    /// another application holds the file open.
    pub fn read(path: &Path) -> io::Result<Self> {
        if !std::fs::symlink_metadata(path)?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a regular file", path.display()),
            ));
        }
        Ok(sys::snapshot(path)?.into())
    }

    /// Describe the regular file at `path`, including a SHA-256 of its contents.
    /// Fails if the file changes while it is read.
    pub fn read_with_hash(path: &Path) -> io::Result<Self> {
        Self::hash_with(path, hash_file)
    }

    /// The same identity check, allowing interruption during the content read.
    pub(super) fn read_with_hash_until(
        path: &Path,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<Self> {
        Self::hash_with(path, |path| hash_file_until(path, cancelled))
    }

    fn hash_with(path: &Path, hash: impl FnOnce(&Path) -> io::Result<String>) -> io::Result<Self> {
        let before = Self::read(path)?;
        let sha256 = hash(path)?;
        if Self::read(path)? != before {
            return Err(io::Error::other(format!(
                "{} changed while it was being read",
                path.display()
            )));
        }
        Ok(Self {
            sha256: Some(sha256),
            ..before
        })
    }

    /// Physical separation requires a known stable ID for both files.
    pub(crate) fn proves_different_file(&self, other: &Self) -> bool {
        self.id_stable
            && other.id_stable
            && self.file_id.is_some()
            && other.file_id.is_some()
            && (self.volume != other.volume || self.file_id != other.file_id)
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// Lowercase hexadecimal, as in the catalog's `content_hash`.
    pub fn sha256(&self) -> Option<&str> {
        self.sha256.as_deref()
    }

    /// Compare a recorded identity with a current one.
    ///
    /// A lasting file id on the same volume decides which file it is, and the
    /// size, date and hash decide whether it is unchanged. Without one, only the
    /// contents can confirm a match. Equal sizes and dates are never enough.
    pub fn compare(&self, current: &Self) -> IdentityMatch {
        use IdentityMatch::{Different, Same, Uncertain};
        let hashes_equal = match (&self.sha256, &current.sha256) {
            (Some(a), Some(b)) => Some(a == b && self.size == current.size),
            _ => None,
        };
        let comparable = self.volume == current.volume
            && self.id_stable
            && current.id_stable
            && self.file_id.is_some()
            && current.file_id.is_some();
        if !comparable {
            return match hashes_equal {
                Some(true) => Same,
                Some(false) => Different,
                None if self.size != current.size => Different,
                None => Uncertain,
            };
        }
        if self.file_id != current.file_id {
            return if hashes_equal == Some(true) {
                Uncertain
            } else {
                Different
            };
        }
        let untouched = self.size == current.size
            && self.modified_ns.is_some()
            && self.modified_ns == current.modified_ns;
        match hashes_equal {
            Some(true) => Same,
            None if untouched => Same,
            _ => Uncertain,
        }
    }

    /// Whether a lasting file id proves this is the same file, even if it was
    /// edited in place. `false` proves nothing.
    pub fn is_same_object(&self, current: &Self) -> bool {
        self.same_live_id(current) && self.id_stable && current.id_stable
    }

    /// Compare the filesystem's current volume/file numbers. Unlike
    /// `is_same_object`, this is useful only within one live mount, where
    /// even removable filesystems can distinguish a replaced file.
    pub(crate) fn same_live_id(&self, current: &Self) -> bool {
        self.volume == current.volume && self.file_id.is_some() && self.file_id == current.file_id
    }

    /// Check whether `path` still holds this file.
    ///
    /// Treat an error like [`IdentityMatch::Uncertain`]: something is there, but
    /// it could not be read.
    pub fn recheck(&self, path: &Path, depth: CheckDepth) -> io::Result<Recheck> {
        let quick = match Self::read(path) {
            Ok(current) => self.compare(&current),
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => IdentityMatch::Different,
            Err(error) => return self.explain_absence(path, error),
        };
        let conclusive = match depth {
            CheckDepth::Quick => quick != IdentityMatch::Uncertain,
            CheckDepth::Content => quick == IdentityMatch::Different,
        };
        if conclusive {
            return Ok(Recheck::Present(quick));
        }
        if self.sha256.is_none() {
            return Ok(Recheck::Present(IdentityMatch::Uncertain));
        }
        match Self::read_with_hash(path) {
            Ok(current) => Ok(Recheck::Present(self.compare(&current))),
            Err(error) => self.explain_absence(path, error),
        }
    }

    fn explain_absence(&self, path: &Path, error: io::Error) -> io::Result<Recheck> {
        let folder = match path.parent() {
            Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
            Some(parent) => parent,
            None => return Err(error),
        };
        match sys::volume(folder) {
            Err(_) => Ok(Recheck::Unreachable),
            Ok(volume) if sys::VOLUME_IDS_PERSIST && volume != self.volume => {
                Ok(Recheck::Unreachable)
            }
            Ok(_) if error.kind() == io::ErrorKind::NotFound => Ok(Recheck::Missing),
            Ok(_) => Err(error),
        }
    }
}

/// Whether both paths lead to one file at this moment, for example because the
/// filesystem ignores case or Unicode form. Hard links to one file also match.
pub fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    let (a, b) = (FileIdentity::read(a)?, FileIdentity::read(b)?);
    Ok(a.same_live_id(&b))
}

impl From<Snapshot> for FileIdentity {
    fn from(snapshot: Snapshot) -> Self {
        Self {
            volume: snapshot.volume,
            file_id: snapshot.file_id.map(|id| format!("{id:032x}")),
            id_stable: snapshot.id_stable,
            size: snapshot.size,
            modified_ns: snapshot.modified.and_then(unix_nanos),
            sha256: None,
        }
    }
}

fn unix_nanos(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).ok(),
        Err(before) => i64::try_from(before.duration().as_nanos()).ok().map(|n| -n),
    }
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;

#[test]
fn missing_or_unstable_file_ids_cannot_prove_distinct_originals() {
    let first = FileIdentity {
        volume: 1,
        file_id: Some("1".into()),
        id_stable: true,
        size: 8,
        modified_ns: Some(1),
        sha256: None,
    };
    let mut second = first.clone();
    assert!(!first.proves_different_file(&second));
    second.file_id = None;
    assert!(!first.proves_different_file(&second));
    second.file_id = Some("2".into());
    second.id_stable = false;
    assert!(!first.proves_different_file(&second));
    second.id_stable = true;
    assert!(first.proves_different_file(&second));
}
