//! Deleting a file only if it is still the expected one.
use super::{
    publish::private_name, rename_noreplace, CheckDepth, FileIdentity, Recheck, RenameError,
};
use std::{io, path::Path};

/// What [`remove_if_same`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Removal {
    Removed,
    /// Nothing was deleted, because the path did not hold the expected file.
    Kept(Recheck),
}

/// Permanently delete `path` if its contents still match `expected`, which must
/// include a hash.
///
/// Use this for files the application created. Originals belong in the
/// Trash/Recycle Bin. The file moves to a private name before the final check,
/// so a file that replaces it at the last moment is put back, not deleted.
///
/// If the filesystem cannot rename without a risk of overwriting, this returns an
/// error and leaves the file where it is.
pub fn remove_if_same(path: &Path, expected: &FileIdentity) -> io::Result<Removal> {
    remove_with(path, expected, rename_noreplace)
}

fn remove_with(
    path: &Path,
    expected: &FileIdentity,
    rename: impl FnOnce(&Path, &Path) -> Result<(), RenameError>,
) -> io::Result<Removal> {
    let found = expected.recheck(path, CheckDepth::Content)?;
    if !found.is_same() {
        return Ok(Removal::Kept(found));
    }
    let private = path.with_file_name(private_name());
    rename(path, &private).map_err(io::Error::other)?;
    let error = match expected.recheck(&private, CheckDepth::Content) {
        Ok(found) if found.is_same() => match std::fs::remove_file(&private) {
            Ok(()) => return Ok(Removal::Removed),
            Err(error) => error,
        },
        Ok(found) => {
            restore(&private, path)?;
            return Ok(Removal::Kept(found));
        }
        Err(error) => error,
    };
    restore(&private, path)?;
    Err(error)
}

fn restore(private: &Path, path: &Path) -> io::Result<()> {
    rename_noreplace(private, path).map_err(|error| {
        io::Error::other(format!(
            "{} is now named {}: {error}",
            path.display(),
            private.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_replacement_that_appears_after_the_check_is_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("frame.dng");
        fs::write(&path, b"ours").unwrap();
        let ours = FileIdentity::read_with_hash(&path).unwrap();

        let result = remove_with(&path, &ours, |from, to| {
            fs::remove_file(&path).unwrap();
            fs::write(&path, b"someone else's").unwrap();
            rename_noreplace(from, to)
        })
        .unwrap();

        assert!(matches!(result, Removal::Kept(_)), "{result:?}");
        assert_eq!(fs::read(&path).unwrap(), b"someone else's");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn without_exclusive_renames_the_file_stays_and_the_error_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("frame.dng");
        fs::write(&path, b"ours").unwrap();
        let ours = FileIdentity::read_with_hash(&path).unwrap();

        let error = remove_with(&path, &ours, |from, _| {
            Err(RenameError::Unsupported {
                path: from.into(),
                source: io::ErrorKind::Unsupported.into(),
            })
        })
        .unwrap_err();

        assert!(error.to_string().contains("does not support"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"ours");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
