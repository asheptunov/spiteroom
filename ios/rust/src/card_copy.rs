//! Verified copies in the sandbox. A hash directory makes each original
//! discoverable after an interruption, independent of the card's name.
use rpe_catalog::{
    file_ops::{FileIdentity, OnCollision, PendingFile, Publication, PublishError},
    import::hash_file_until,
};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

/// Relative to the app's Application Support directory, which can move.
pub const ORIGINALS: &str = "Originals";

pub fn copy_to_library(
    root: &Path,
    source: &Path,
    hash: &str,
    cancelled: impl Fn() -> bool,
) -> Result<PathBuf, String> {
    let name = source.file_name().ok_or("The source has no filename.")?;
    if !valid_hash(hash) {
        return Err("Invalid original identity.".into());
    }
    check_cancelled(&cancelled)?;
    let directory = root.join(ORIGINALS).join(hash);
    create_private_directory(&root.join(ORIGINALS))?;
    create_private_directory(&directory)?;
    if let Some(existing) = find_verified(&directory, hash, &cancelled)? {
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
                cancelled: &cancelled,
            },
            modified,
        )
        .map_err(publish_error)?;
    check_cancelled(&cancelled)?;
    if FileIdentity::read(source).map_err(|error| error.to_string())? != identity {
        return Err("The original changed during copying. Try again.".into());
    }
    // Publication verifies the staged bytes on disk and uses an exclusive
    // rename on APFS. Keep verified files even if the catalog hasn't committed
    // yet, so interruption between the two operations is recoverable.
    let path = match pending
        .publish_until(name, OnCollision::ReuseIdentical, &cancelled)
        .map_err(publish_error)?
    {
        Publication::Created(file) => file.keep().0,
        Publication::Existing(path) => path,
    };
    check_cancelled(&cancelled)?;
    Ok(PathBuf::from(ORIGINALS)
        .join(hash)
        .join(path.file_name().unwrap()))
}

/// Resolve a persisted local original under the current sandbox. Reject
/// path traversal, symlinks and malformed identities before opening any file.
/// The caller must verify the content hash while resolving the catalog asset.
pub fn managed_path(root: &Path, relative: &Path, hash: &str) -> Result<PathBuf, String> {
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
    let path = root.join(relative);
    FileIdentity::read(&path).map_err(storage_error)?;
    Ok(path)
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn create_private_directory(directory: &Path) -> Result<(), String> {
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
    }
}

fn find_verified(
    directory: &Path,
    hash: &str,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<PathBuf>, String> {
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
        let actual = hash_file_until(&entry.path(), cancelled).map_err(storage_error)?;
        if actual == hash {
            return Ok(Some(entry.file_name().into()));
        }
    }
    Ok(None)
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

fn check_cancelled(cancelled: &impl Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        return Err("Copy cancelled".into());
    }
    Ok(())
}

fn storage_error(error: io::Error) -> String {
    if error.kind() == io::ErrorKind::StorageFull {
        "The iPad is out of storage. Free up space and try again.".into()
    } else if error.kind() == io::ErrorKind::Interrupted {
        "Copy cancelled".into()
    } else {
        error.to_string()
    }
}

fn publish_error(error: PublishError) -> String {
    match error {
        PublishError::Io { source, .. } => storage_error(source),
        _ => error.to_string(),
    }
}
