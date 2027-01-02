//! Verified copies in the sandbox. A hash directory makes each original
//! discoverable after an interruption, independent of the card's name.
use rpe_catalog::{
    file_ops::{FileIdentity, OnCollision, PendingFile, Publication, PublishError},
    import::hash_file_until,
};
use std::{
    fmt,
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

/// Relative to the app's Application Support directory, which can move.
pub const ORIGINALS: &str = "Originals";
const PENDING_IMPORT: &str = ".pending-import";

#[derive(Debug)]
pub enum CopyError {
    StorageFull,
    Other(String),
}

impl fmt::Display for CopyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StorageFull => {
                f.write_str("The iPad is out of storage. Free up space and try again.")
            }
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl From<String> for CopyError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for CopyError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

pub fn copy_to_library(
    root: &Path,
    source: &Path,
    hash: &str,
    cancelled: impl Fn() -> bool,
) -> Result<PathBuf, CopyError> {
    copy_checked(root, source, hash, &cancelled, |staged| {
        validate_raw(staged, source, &cancelled)
    })
}

// Hash and storage tests exercise the publication primitive with arbitrary
// bytes. Every production copy must pass the RAW preflight above.
#[cfg(test)]
pub fn copy_bytes_to_library(
    root: &Path,
    source: &Path,
    hash: &str,
    cancelled: impl Fn() -> bool,
) -> Result<PathBuf, CopyError> {
    copy_checked(root, source, hash, &cancelled, |_| Ok(()))
}

fn copy_checked(
    root: &Path,
    source: &Path,
    hash: &str,
    cancelled: &impl Fn() -> bool,
    validate: impl Fn(&Path) -> Result<(), CopyError>,
) -> Result<PathBuf, CopyError> {
    let name = source.file_name().ok_or("The source has no filename.")?;
    if !valid_hash(hash) {
        return Err("Invalid original identity.".into());
    }
    check_cancelled(cancelled)?;
    let directory = root.join(ORIGINALS).join(hash);
    create_private_directory(&root.join(ORIGINALS))?;
    create_private_directory(&directory)?;
    if let Some(existing) = find_verified(&directory, hash, cancelled, |_| false)? {
        validate(&directory.join(&existing))?;
        check_cancelled(cancelled)?;
        mark_pending(&directory)?;
        sync_directory(&directory)?;
        return Ok(PathBuf::from(ORIGINALS).join(hash).join(existing));
    }
    let identity = FileIdentity::read(source).map_err(|error| error.to_string())?;
    let source_file = File::open(source).map_err(|error| error.to_string())?;
    let modified = source_file
        .metadata()
        .and_then(|metadata| metadata.modified())
        .ok();
    let mut pending = PendingFile::create(&directory).map_err(publish_error)?;
    pending.expect_sha256(hash);
    pending
        .copy_from(
            Cancellable {
                reader: source_file,
                cancelled,
            },
            modified,
        )
        .map_err(publish_error)?;
    check_cancelled(cancelled)?;
    if FileIdentity::read(source).map_err(|error| error.to_string())? != identity {
        return Err("The original changed during copying. Try again.".into());
    }
    // The private staging file holds the exact bytes verified against the
    // source hash. Reject undecodable files before creating a recoverable
    // import marker or publishing any permanent original.
    if let Err(error) = validate(pending.path()) {
        drop(pending);
        // A failed preflight owns only this unpublished file. Remove its
        // empty hash directory if no older recoverable data is present.
        let _ = fs::remove_dir(&directory);
        return Err(error);
    }
    check_cancelled(cancelled)?;
    mark_pending(&directory)?;
    // Publication verifies the staged bytes on disk and uses an exclusive
    // rename on APFS. Keep verified files even if the catalog hasn't committed
    // yet, so interruption between the two operations is recoverable.
    let path = match pending
        .publish_until(name, OnCollision::ReuseIdentical, cancelled)
        .map_err(publish_error)?
    {
        Publication::Created(file) => file.keep().0,
        Publication::Existing(path) => path,
    };
    sync_directory(&directory)?;
    check_cancelled(cancelled)?;
    Ok(PathBuf::from(ORIGINALS)
        .join(hash)
        .join(path.file_name().unwrap()))
}

/// Use the importer's metadata-only RAW probe. For rolls, an intact frame
/// makes the container importable even if sibling frames need attention.
/// The private pending filename has no photo extension, so the original
/// filename is supplied separately. No rendered pixel buffer is allocated.
fn validate_raw(
    bytes: &Path,
    original: &Path,
    cancelled: &impl Fn() -> bool,
) -> Result<(), CopyError> {
    check_cancelled(cancelled)?;
    let mut header = [0u8; 2];
    File::open(bytes)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(storage_error)?;
    // Ordinary JPEGs cannot be made RAW by naming them .ARW. Rawler also
    // recognizes the legacy Minolta MRW/JFIF container, so allow that suffix
    // to proceed to the same decoder probe as every genuine RAW format.
    let mrw = original
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mrw"));
    if header == [0xff, 0xd8] && !mrw {
        return Err("This file contains JPEG image data. Choose a RAW original.".into());
    }
    let count =
        rpe_core::frame_count(bytes).map_err(|_| "Could not read a RAW frame from this file.")?;
    for frame in 0..count {
        check_cancelled(cancelled)?;
        if rpe_core::probe_frame(bytes, frame).is_ok() {
            return check_cancelled(cancelled);
        }
    }
    Err("Could not read a RAW frame from this file.".into())
}

/// Resolve a persisted local original under the current sandbox. Reject
/// path traversal, symlinks and malformed identities before opening any file.
/// The caller must verify the content hash while resolving the catalog asset.
pub fn managed_path(root: &Path, relative: &Path, hash: &str) -> Result<PathBuf, CopyError> {
    let path = managed_location(root, relative, hash)?;
    FileIdentity::read(&path).map_err(storage_error)?;
    Ok(path)
}

/// Validate the binding and each directory, even when the original's old
/// filename has disappeared after a private copy was renamed.
pub fn managed_location(root: &Path, relative: &Path, hash: &str) -> Result<PathBuf, CopyError> {
    let mut components = relative.components();
    if !valid_hash(hash)
        || components.next() != Some(Component::Normal(ORIGINALS.as_ref()))
        || components.next() != Some(Component::Normal(hash.as_ref()))
        || !matches!(components.next(), Some(Component::Normal(_)))
        || components.next().is_some()
    {
        return Err("Invalid original location.".into());
    }
    for directory in [root.join(ORIGINALS), root.join(ORIGINALS).join(hash)] {
        if !fs::symlink_metadata(directory)
            .map_err(storage_error)?
            .is_dir()
        {
            return Err("Invalid original location.".into());
        }
    }
    Ok(root.join(relative))
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn create_private_directory(directory: &Path) -> Result<(), CopyError> {
    match fs::create_dir(directory) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(directory)
                .map_err(storage_error)?
                .is_dir()
            {
                Ok(())
            } else {
                Err("Invalid original location.".into())
            }
        }
        Err(error) => Err(storage_error(error)),
    }?;
    if let Some(parent) = directory.parent() {
        sync_directory(parent)?;
    }
    Ok(())
}

// APFS supports directory fsync. The app's private managed location must not
// be committed to the registry when its directory entry cannot be synced.
fn sync_directory(path: &Path) -> Result<(), CopyError> {
    File::open(path)
        .and_then(|folder| folder.sync_all())
        .map_err(storage_error)
}

/// Discover verified files published just before app termination, including
/// files whose source card has already disappeared. Known registry bindings
/// only cost a directory lookup; their contents are verified when opened.
pub fn recover_published(
    root: &Path,
    registered: impl Fn(&str, &Path) -> bool,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(String, PathBuf)>, CopyError> {
    recover_checked(root, registered, &cancelled, |original| {
        validate_raw(original, original, &cancelled).is_ok()
    })
}

#[cfg(test)]
pub fn recover_bytes(
    root: &Path,
    registered: impl Fn(&str, &Path) -> bool,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(String, PathBuf)>, CopyError> {
    recover_checked(root, registered, &cancelled, |_| true)
}

fn recover_checked(
    root: &Path,
    registered: impl Fn(&str, &Path) -> bool,
    cancelled: &impl Fn() -> bool,
    valid: impl Fn(&Path) -> bool,
) -> Result<Vec<(String, PathBuf)>, CopyError> {
    let originals = root.join(ORIGINALS);
    match fs::symlink_metadata(&originals) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err("Invalid original location.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(storage_error(error)),
    }
    let mut recovered = Vec::new();
    for directory in fs::read_dir(&originals).map_err(storage_error)? {
        check_cancelled(cancelled)?;
        let directory = directory.map_err(storage_error)?;
        let name = directory.file_name();
        let Some(hash) = name.to_str().filter(|name| valid_hash(name)) else {
            continue;
        };
        if !directory.file_type().map_err(storage_error)?.is_dir() {
            continue;
        }
        if !pending_import(root, hash) {
            // A process can terminate before publishing the import marker.
            // Reclaim only unfinished staging files, never completed copies.
            for entry in fs::read_dir(directory.path()).map_err(storage_error)? {
                check_cancelled(cancelled)?;
                let entry = entry.map_err(storage_error)?;
                if entry.file_type().map_err(storage_error)?.is_file()
                    && rpe_catalog::file_ops::is_partial_name(&entry.file_name())
                {
                    fs::remove_file(entry.path()).map_err(storage_error)?;
                }
            }
            continue;
        }
        let relative = PathBuf::from(ORIGINALS).join(hash);
        let found = find_verified(&directory.path(), hash, cancelled, |name| {
            registered(hash, &relative.join(name))
        })?;
        if let Some(file) = found {
            if !valid(&directory.path().join(&file)) {
                check_cancelled(cancelled)?;
                continue;
            }
            sync_directory(root)?;
            sync_directory(&originals)?;
            sync_directory(&directory.path())?;
            recovered.push((hash.to_owned(), relative.join(file)));
        }
    }
    Ok(recovered)
}

/// A completed copy without a registry binding is deliberately outside the
/// catalog after a restore. Only a readable, verified RAW with an import
/// marker represents recoverable work. Empty or damaged remnants stay on
/// disk, but cannot introduce photos on startup.
pub fn has_pending_published(root: &Path) -> Result<bool, CopyError> {
    let originals = root.join(ORIGINALS);
    match fs::symlink_metadata(&originals) {
        Ok(metadata) if metadata.is_dir() => (),
        Ok(_) => return Err("Invalid original location.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(storage_error(error)),
    }
    let entries = fs::read_dir(&originals).map_err(storage_error)?;
    for directory in entries {
        let directory = directory.map_err(storage_error)?;
        if !directory.file_type().map_err(storage_error)?.is_dir() {
            continue;
        }
        let name = directory.file_name();
        let Some(hash) = name.to_str().filter(|hash| pending_import(root, hash)) else {
            continue;
        };
        for file in fs::read_dir(directory.path()).map_err(storage_error)? {
            let file = file.map_err(storage_error)?;
            if file.file_type().map_err(storage_error)?.is_file()
                && rpe_core::is_supported(&file.path())
                && !rpe_catalog::file_ops::is_partial_name(&file.file_name())
                && verified_hash(&file.path(), hash, &|| false)?
                && validate_raw(&file.path(), &file.path(), &|| false).is_ok()
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn mark_pending(directory: &Path) -> Result<(), CopyError> {
    File::create(directory.join(PENDING_IMPORT))
        .and_then(|file| file.sync_all())
        .map_err(storage_error)?;
    sync_directory(directory)
}

pub fn pending_import(root: &Path, hash: &str) -> bool {
    valid_hash(hash)
        && root
            .join(ORIGINALS)
            .join(hash)
            .join(PENDING_IMPORT)
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
}

pub fn finish_import(root: &Path, hash: &str) -> Result<(), CopyError> {
    if !valid_hash(hash) {
        return Err("Invalid original identity.".into());
    }
    let directory = root.join(ORIGINALS).join(hash);
    match fs::remove_file(directory.join(PENDING_IMPORT)) {
        Ok(()) => sync_directory(&directory),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage_error(error)),
    }
}

fn find_verified(
    directory: &Path,
    hash: &str,
    cancelled: &impl Fn() -> bool,
    skip: impl Fn(&Path) -> bool,
) -> Result<Option<PathBuf>, CopyError> {
    let mut verified = None;
    for entry in fs::read_dir(directory).map_err(storage_error)? {
        check_cancelled(cancelled)?;
        let entry = entry.map_err(storage_error)?;
        if !entry.file_type().map_err(storage_error)?.is_file() {
            continue;
        }
        if rpe_catalog::file_ops::is_partial_name(&entry.file_name()) {
            // One card-copy worker owns this private directory at a time.
            // This is unfinished work from an earlier terminated process.
            fs::remove_file(entry.path()).map_err(storage_error)?;
            continue;
        }
        if verified.is_some()
            || skip(Path::new(&entry.file_name()))
            || !rpe_core::is_supported(&entry.path())
        {
            continue;
        }
        if verified_hash(&entry.path(), hash, cancelled)? {
            verified = Some(entry.file_name().into());
        }
    }
    Ok(verified)
}

fn verified_hash(
    path: &Path,
    hash: &str,
    cancelled: &impl Fn() -> bool,
) -> Result<bool, CopyError> {
    let before = FileIdentity::read(path).map_err(storage_error)?;
    let actual = hash_file_until(path, cancelled).map_err(storage_error)?;
    Ok(actual == hash && FileIdentity::read(path).map_err(storage_error)? == before)
}

struct Cancellable<'a, R, F> {
    reader: R,
    cancelled: &'a F,
}

impl<R: Read, F: Fn() -> bool> Read for Cancellable<'_, R, F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if (self.cancelled)() {
            // Interrupted is retried by the shared copy primitive.
            return Err(io::Error::other("Copy cancelled"));
        }
        self.reader.read(buffer)
    }
}

fn check_cancelled(cancelled: &impl Fn() -> bool) -> Result<(), CopyError> {
    if cancelled() {
        return Err("Copy cancelled".into());
    }
    Ok(())
}

fn storage_error(error: io::Error) -> CopyError {
    if error.kind() == io::ErrorKind::StorageFull {
        CopyError::StorageFull
    } else if error.kind() == io::ErrorKind::Interrupted {
        "Copy cancelled".into()
    } else {
        error.to_string().into()
    }
}

fn publish_error(error: PublishError) -> CopyError {
    match error {
        PublishError::Io { source, .. } => storage_error(source),
        _ => error.to_string().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_full_error_stops_copy_with_actionable_message() {
        let error = publish_error(PublishError::Io {
            path: "Originals/.partial".into(),
            source: io::ErrorKind::StorageFull.into(),
        });
        assert!(matches!(error, CopyError::StorageFull));
        assert!(error.to_string().contains("Free up space"));
    }
}
