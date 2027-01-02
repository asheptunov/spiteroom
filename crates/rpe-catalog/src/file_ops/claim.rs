//! Publishing on filesystems that cannot rename without a risk of overwriting.
use super::{publish::PublishError, sys, FileIdentity, RenameError};
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

/// Copies the private file into the claimed one. Tests replace it to fail.
pub(super) type CopyStep<'a> = &'a dyn Fn(&Path, &mut File) -> io::Result<()>;

pub(super) fn copy_contents(private: &Path, claimed: &mut File) -> io::Result<()> {
    io::copy(&mut File::open(private)?, claimed).map(drop)
}

/// Create `path` exclusively, copy the verified private file into it and verify
/// the result. An occupied name returns [`RenameError::DestinationExists`].
///
/// If a step fails after the claim, the claimed file is deleted, but only while
/// `path` still leads to the file this function holds open.
pub(super) fn claim(
    private: &Path,
    path: &Path,
    expected: &FileIdentity,
    copy: CopyStep,
) -> Result<FileIdentity, PublishError> {
    let mut file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(RenameError::DestinationExists { path: path.into() }.into())
        }
        Err(source) => return Err(failed(path, source)),
    };
    let result = fill(private, path, &mut file, expected, copy);
    if result.is_ok() {
        sys::sync_parent(path);
    } else if holds(path, &file).unwrap_or(false) {
        let _ = std::fs::remove_file(path);
    }
    result
}

fn fill(
    private: &Path,
    path: &Path,
    file: &mut File,
    expected: &FileIdentity,
    copy: CopyStep,
) -> Result<FileIdentity, PublishError> {
    let written = copy(private, file)
        .and_then(|()| std::fs::metadata(private))
        .and_then(|metadata| {
            // Best effort, as when the private file was written.
            let _ = metadata.modified().and_then(|date| file.set_modified(date));
            flush(file)
        });
    written.map_err(|source| failed(path, source))?;
    let found = FileIdentity::read_with_hash(path).map_err(|source| failed(path, source))?;
    let ours = holds(path, file).map_err(|source| failed(path, source))?;
    if !ours || found.sha256() != expected.sha256() {
        return Err(PublishError::VerificationFailed { path: path.into() });
    }
    Ok(found)
}

/// Whether `path` leads to the file behind this open handle. No other file can
/// take over its id while the handle is open, so this holds even on filesystems
/// whose ids do not last.
pub(super) fn holds(path: &Path, file: &File) -> io::Result<bool> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Ok(false);
    }
    Ok(sys::open_file_id(&File::open(path)?)? == sys::open_file_id(file)?)
}

/// Flush to disk where the filesystem can. Some network shares cannot, and the
/// contents are read back either way.
pub(super) fn flush(file: &File) -> io::Result<()> {
    match file.sync_all() {
        Err(error) if sys::is_unsupported(&error) => Ok(()),
        result => result,
    }
}

fn failed(path: &Path, source: io::Error) -> PublishError {
    PublishError::Io {
        path: path.into(),
        source,
    }
}
