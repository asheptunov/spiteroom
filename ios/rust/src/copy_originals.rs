//! Copy physical originals without changing the catalog or source grants.
use crate::{catalog_session::CatalogPhoto, file_registry::Registry};
use rpe_catalog::{
    file_ops::{OnCollision, PendingFile, Publication, PublishError, RenameError},
    Catalog, PhotoSummary,
};
use spiteroom_ios_bridge::{resolver::ReadableLease, Provider, Request};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub type Items = Vec<Result<CatalogPhoto, String>>;

pub fn selection<'a>(
    photos: impl Iterator<Item = &'a PhotoSummary>,
    catalog: &Catalog,
    registry: &Registry,
) -> Items {
    let mut seen = HashSet::new();
    photos
        .filter(|photo| seen.insert(photo.content_hash.clone()))
        .map(|photo| {
            CatalogPhoto::new(catalog, photo.clone(), registry)
                .map_err(|reason| copy_error(&photo.filename, reason))
        })
        .collect()
}

#[derive(Default, Debug)]
pub struct Report {
    pub copied: Vec<PathBuf>,
    pub failed: Vec<String>,
    pub cancelled: usize,
}

/// Each lease exposes only the folder explicitly chosen for this copy. The
/// accessor is called after the readable source lease is released.
pub fn run<P, D>(
    items: Items,
    provider: P,
    request: &Request,
    destination: impl Fn() -> Result<D, String>,
    directory: impl Fn(&D) -> &Path,
    progress: impl Fn(usize),
) -> Report
where
    P: Provider + Clone + 'static,
    P::Lease: ReadableLease,
{
    let mut report = Report::default();
    let total = items.len();
    for (index, item) in items.into_iter().enumerate() {
        if request.cancelled() {
            report.cancelled = total - index;
            break;
        }
        let result = item.and_then(|source| {
            copy_one(&source, provider.clone(), request, &destination, &directory)
        });
        match result {
            Ok(path) => report.copied.push(path),
            Err(_) if request.cancelled() => {
                report.cancelled = total - index;
                break;
            }
            Err(error) => report.failed.push(error),
        }
        progress(index + 1);
    }
    report
}

fn copy_one<P, D>(
    source: &CatalogPhoto,
    provider: P,
    request: &Request,
    destination: &impl Fn() -> Result<D, String>,
    directory: &impl Fn(&D) -> &Path,
) -> Result<PathBuf, String>
where
    P: Provider + 'static,
    P::Lease: ReadableLease,
{
    // A chosen folder can contain the source. Never hold its coordinated
    // write lease at the same time as a source's coordinated read lease.
    let failure = |reason| copy_error(source.original_name(), reason);
    let staged = {
        let lease = source.resolve(provider, request.clone())?;
        Staged::read(lease.path(), request).map_err(&failure)?
    };
    if request.cancelled() {
        return Err("Copy cancelled".into());
    }
    let destination = destination().map_err(&failure)?;
    let directory = directory(&destination);
    staged
        .publish(directory, &source.asset.content_hash, request)
        .map_err(|error| {
            if !directory.is_dir() {
                failure("The destination folder is unavailable. Reconnect it in Files.".into())
            } else {
                failure(error)
            }
        })
}

fn copy_error(name: &str, reason: String) -> String {
    format!("Could not copy {name}. {reason}")
}

struct Staged {
    file: File,
    name: OsString,
    modified: Option<SystemTime>,
}

impl Staged {
    fn read(path: &Path, request: &Request) -> Result<Self, String> {
        let name = path.file_name().ok_or("The original has no filename.")?;
        let reader = File::open(path).map_err(|e| e.to_string())?;
        let modified = reader.metadata().and_then(|meta| meta.modified()).ok();
        // The temporary file is anonymous, so a process interruption also
        // releases its storage. Only one original is staged at a time.
        let mut file = tempfile::tempfile().map_err(staging_error)?;
        io::copy(&mut Cancellable { reader, request }, &mut file).map_err(staging_error)?;
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        Ok(Self {
            file,
            name: name.to_owned(),
            modified,
        })
    }

    fn publish(self, directory: &Path, hash: &str, request: &Request) -> Result<PathBuf, String> {
        let mut pending = PendingFile::create_atomic(directory).map_err(reason)?;
        // Recheck the expected catalog hash even if a source changed between
        // resolution and staging. Publication also verifies the disk bytes.
        pending.expect_sha256(hash);
        pending
            .copy_from(
                Cancellable {
                    reader: self.file,
                    request,
                },
                self.modified,
            )
            .map_err(reason)?;
        match pending
            .publish_until(&self.name, OnCollision::Suffix, || request.cancelled())
            .map_err(reason)?
        {
            Publication::Created(file) => Ok(file.keep().0),
            Publication::Existing(path) => Ok(path),
        }
    }
}

struct Cancellable<'a> {
    reader: File,
    request: &'a Request,
}
impl Read for Cancellable<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.request.cancelled() {
            return Err(io::Error::other("Copy cancelled"));
        }
        self.reader.read(buffer)
    }
}

fn reason(error: PublishError) -> String {
    match error {
        PublishError::Io { source, .. } | PublishError::Rename(RenameError::Io { source, .. }) => {
            destination_io_error(source)
        }
        PublishError::Rename(RenameError::Unsupported { .. }) => {
            "This folder cannot safely publish a complete original. Choose another folder in Files."
                .into()
        }
        PublishError::Rename(
            RenameError::SourceMissing { .. } | RenameError::DifferentVolume { .. },
        ) => "The destination folder is unavailable. Reconnect it in Files.".into(),
        PublishError::Rename(RenameError::InUse { .. }) => {
            "The destination is in use. Try again or choose another folder in Files.".into()
        }
        PublishError::Rename(RenameError::DestinationExists { .. })
        | PublishError::NoFreeName { .. } => {
            "Could not find an unused filename. Choose another folder in Files.".into()
        }
        PublishError::VerificationFailed { .. } => "The copy did not match the original.".into(),
    }
}

fn destination_io_error(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull => {
            "The destination folder is out of space. Free up space and try again.".into()
        }
        io::ErrorKind::PermissionDenied => {
            "Could not write to the destination folder. Choose a writable folder in Files.".into()
        }
        io::ErrorKind::NotFound => {
            "The destination folder is unavailable. Reconnect it in Files.".into()
        }
        _ => "Could not finish writing to the destination folder. Try again or choose another folder in Files.".into(),
    }
}

fn staging_error(error: io::Error) -> String {
    if error.kind() == io::ErrorKind::StorageFull {
        "The iPad is out of space to prepare the original. Free up space and try again.".into()
    } else {
        format!("Could not prepare the original for copying. {error}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_space_errors_identify_where_to_free_storage() {
        assert!(staging_error(io::ErrorKind::StorageFull.into()).contains("iPad is out of space"));
        assert!(reason(PublishError::Io {
            path: "destination/.partial".into(),
            source: io::ErrorKind::StorageFull.into(),
        })
        .contains("destination folder is out of space"));
    }

    #[test]
    fn unsupported_folders_and_permission_errors_explain_recovery() {
        let private = PathBuf::from("private/.partial");
        let unsupported = reason(PublishError::Rename(RenameError::Unsupported {
            path: private.clone(),
            source: io::ErrorKind::Unsupported.into(),
        }));
        assert!(unsupported.contains("Choose another folder"));
        assert!(!unsupported.contains(".partial"));
        let permission = reason(PublishError::Rename(RenameError::Io {
            path: private,
            source: io::ErrorKind::PermissionDenied.into(),
        }));
        assert!(permission.contains("writable folder"));
        assert!(!permission.contains(".partial"));
        let changed = reason(PublishError::Io {
            path: "private/.partial".into(),
            source: io::Error::other("private/.partial changed while it was being read"),
        });
        assert!(changed.contains("Try again"));
        assert!(!changed.contains(".partial"));
    }

    #[test]
    fn a_staged_file_with_unexpected_bytes_is_never_published() {
        let dir = tempfile::tempdir().unwrap();
        let source_path = dir.path().join("original.dng");
        std::fs::write(&source_path, b"different bytes").unwrap();
        let destination = dir.path().join("out");
        std::fs::create_dir(&destination).unwrap();
        let lifecycle = spiteroom_ios_bridge::Lifecycle::default();
        lifecycle.set_attached(true);
        lifecycle.set_active(true);
        let request = lifecycle.request().unwrap();
        let staged = Staged::read(&source_path, &request).unwrap();
        let wrong = "0".repeat(64);
        assert!(staged
            .publish(&destination, &wrong, &request)
            .unwrap_err()
            .contains("did not match"));
        assert_eq!(std::fs::read_dir(&destination).unwrap().count(), 0);
    }
}
