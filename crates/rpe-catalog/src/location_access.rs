//! Original access is an owned lease. The path is valid while the lease is
//! held, including during a decoder call on another thread.
use super::{location, valid_relative, Location, Locator, Mount};
use crate::{AssetId, Catalog, CatalogError, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableKind {
    Offline,
    Missing,
    Permission,
    Damaged,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{kind:?}: {detail}")]
pub struct Unavailable {
    pub kind: UnavailableKind,
    pub detail: String,
}

impl Unavailable {
    pub fn new(kind: UnavailableKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    fn from_io(error: io::Error) -> Self {
        let kind = match error.kind() {
            io::ErrorKind::NotFound => UnavailableKind::Missing,
            io::ErrorKind::PermissionDenied => UnavailableKind::Permission,
            _ => UnavailableKind::Other,
        };
        Self::new(kind, error.to_string())
    }
}

pub struct ResolvedFile {
    path: PathBuf,
    // The host may hold a security scope or temporary coordinated file here.
    _lease: Box<dyn Send + Sync>,
}

impl ResolvedFile {
    pub fn new(path: PathBuf, lease: impl Send + Sync + 'static) -> Self {
        Self {
            path,
            _lease: Box::new(lease),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl fmt::Debug for ResolvedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ResolvedFile").field(&self.path).finish()
    }
}

pub type Access = std::result::Result<ResolvedFile, Unavailable>;

/// The host owns permission grants and mount bindings. A managed root or a
/// referenced file may be available from more than one physical binding. Try
/// the returned candidates in order, verifying the bytes before choosing one.
pub trait LocationResolver: Send + Sync {
    fn access(&self, location: &Location) -> Vec<Access>;

    fn enumerate(
        &self,
        directory: &Location,
        recursive: bool,
    ) -> std::result::Result<Vec<Location>, Unavailable>;
}

/// Local mount bindings supplied by the desktop host. Multiple drives may
/// carry copies of a root. Only matching markers are considered candidates.
#[derive(Default)]
pub struct DesktopResolver {
    roots: BTreeMap<String, Vec<PathBuf>>,
}

impl DesktopResolver {
    pub fn bind(&mut self, root: impl Into<String>, mount: PathBuf) {
        self.roots.entry(root.into()).or_default().push(mount);
    }
}

impl DesktopResolver {
    fn mount_paths<'a>(
        &'a self,
        root: &str,
        location: &'a Location,
    ) -> impl Iterator<Item = std::result::Result<PathBuf, Unavailable>> + 'a {
        self.roots
            .get(root)
            .into_iter()
            .flatten()
            .map(move |mount| {
                if let Location::Managed { relative, .. } = location {
                    if !valid_relative(relative, true) {
                        return Err(Unavailable::new(
                            UnavailableKind::Permission,
                            "invalid managed path",
                        ));
                    }
                }
                let marker = mount
                    .join(rpe_core::brand::MANAGED_LIBRARY_DIR)
                    .join(".library-id");
                if let Err(error) = std::fs::metadata(marker) {
                    return Err(if error.kind() == io::ErrorKind::NotFound {
                        Unavailable::new(UnavailableKind::Offline, error.to_string())
                    } else {
                        Unavailable::from_io(error)
                    });
                }
                match Mount(mount).locate(location) {
                    Ok(Some(path)) => Ok(path),
                    Ok(None) => Err(Unavailable::new(
                        UnavailableKind::Offline,
                        "root is not bound",
                    )),
                    Err(error) if error.kind() == io::ErrorKind::InvalidInput => Err(
                        Unavailable::new(UnavailableKind::Offline, error.to_string()),
                    ),
                    Err(error) => Err(Unavailable::from_io(error)),
                }
            })
    }
}

impl LocationResolver for DesktopResolver {
    fn access(&self, location: &Location) -> Vec<Access> {
        match location {
            Location::Referenced(path) => vec![read_local(path)],
            Location::Managed { root, .. } => self
                .mount_paths(root, location)
                .map(|path| path.and_then(|path| read_local(&path)))
                .collect(),
        }
    }

    fn enumerate(
        &self,
        directory: &Location,
        recursive: bool,
    ) -> std::result::Result<Vec<Location>, Unavailable> {
        match directory {
            Location::Referenced(path) => Ok(discover_checked(path, recursive)?
                .into_iter()
                .map(Location::Referenced)
                .collect()),
            Location::Managed { root, relative } => {
                let mut entries = BTreeSet::new();
                let mut last_error =
                    Unavailable::new(UnavailableKind::Offline, "root is not bound");
                let mut available = false;
                for path in self.mount_paths(root, directory) {
                    let path = match path {
                        Ok(path) if path.is_dir() => path,
                        Ok(_) => {
                            last_error = Unavailable::new(UnavailableKind::Missing, "not a folder");
                            continue;
                        }
                        Err(error) => {
                            last_error = error;
                            continue;
                        }
                    };
                    available = true;
                    entries.extend(discover_checked(&path, recursive)?.into_iter().filter_map(
                        |file| {
                            let suffix = file.strip_prefix(&path).ok()?;
                            Some(relative.join(suffix))
                        },
                    ));
                }
                if !available {
                    return Err(last_error);
                }
                Ok(entries
                    .into_iter()
                    .map(|relative| Location::Managed {
                        root: root.clone(),
                        relative,
                    })
                    .collect())
            }
        }
    }
}

fn discover_checked(
    path: &Path,
    recursive: bool,
) -> std::result::Result<Vec<PathBuf>, Unavailable> {
    if !std::fs::metadata(path)
        .map_err(Unavailable::from_io)?
        .is_dir()
    {
        return Err(Unavailable::new(UnavailableKind::Missing, "not a folder"));
    }
    let mut paths = Vec::new();
    for entry in crate::import::source_walk(path, recursive) {
        let entry = entry.map_err(|e| {
            Unavailable::from_io(io::Error::new(
                e.io_error().map_or(io::ErrorKind::Other, io::Error::kind),
                e.to_string(),
            ))
        })?;
        if entry.file_type().is_file() && rpe_core::is_supported(entry.path()) {
            paths.push(entry.into_path());
        }
    }
    paths.sort();
    Ok(paths)
}

fn read_local(path: &Path) -> Access {
    std::fs::File::open(path).map_err(|error| {
        if crate::volume::is_offline(path) {
            Unavailable::new(UnavailableKind::Offline, error.to_string())
        } else {
            Unavailable::from_io(error)
        }
    })?;
    Ok(ResolvedFile::new(path.to_owned(), ()))
}

fn verify(access: ResolvedFile, expected_hash: &str, cancelled: &impl Fn() -> bool) -> Access {
    let actual =
        crate::import::hash_file_until(access.path(), cancelled).map_err(Unavailable::from_io)?;
    if actual != expected_hash {
        return Err(Unavailable::new(
            UnavailableKind::Damaged,
            "original contents differ from the imported file",
        ));
    }
    Ok(access)
}

pub(crate) fn first_readable(
    candidates: impl Iterator<Item = Access>,
    expected_hash: Option<&str>,
) -> Access {
    first_readable_until(candidates, expected_hash, || false)
}

fn first_readable_until(
    candidates: impl Iterator<Item = Access>,
    expected_hash: Option<&str>,
    cancelled: impl Fn() -> bool,
) -> Access {
    let mut unavailable = Unavailable::new(UnavailableKind::Offline, "no local location is bound");
    for candidate in candidates {
        if cancelled() {
            return Err(Unavailable::new(
                UnavailableKind::Other,
                "original access was interrupted",
            ));
        }
        match candidate.and_then(|file| match expected_hash {
            Some(hash) => verify(file, hash, &cancelled),
            None => Ok(file),
        }) {
            Ok(file) => return Ok(file),
            Err(error) if priority(error.kind) >= priority(unavailable.kind) => unavailable = error,
            Err(_) => {}
        }
    }
    Err(unavailable)
}

// Prefer the failure that explains why an otherwise accessible candidate is
// unusable. A disconnected second drive must not hide a damaged first copy.
fn priority(kind: UnavailableKind) -> u8 {
    match kind {
        UnavailableKind::Offline => 0,
        UnavailableKind::Missing => 1,
        UnavailableKind::Other => 2,
        UnavailableKind::Permission => 3,
        UnavailableKind::Damaged => 4,
    }
}

/// Resolve a catalogued location against its recorded content identity.
/// A caller that already holds a catalog snapshot can use this without
/// reopening SQLite for every background preview or thumbnail.
pub fn resolve_verified(
    resolver: &dyn LocationResolver,
    location: &Location,
    expected_hash: &str,
) -> Access {
    resolve_verified_until(resolver, location, expected_hash, || false)
}

/// As [`resolve_verified`], with cooperative cancellation during verification.
pub fn resolve_verified_until(
    resolver: &dyn LocationResolver,
    location: &Location,
    expected_hash: &str,
    cancelled: impl Fn() -> bool,
) -> Access {
    if cancelled() {
        return Err(Unavailable::new(
            UnavailableKind::Other,
            "original access was interrupted",
        ));
    }
    first_readable_until(
        resolver.access(location).into_iter(),
        Some(expected_hash),
        cancelled,
    )
}

impl Catalog {
    /// Open an original for reading. With a host resolver, re-resolution and
    /// content verification happen each time and never rewrite photo identity.
    pub fn resolve_original(&self, id: AssetId) -> Result<ResolvedFile> {
        use rusqlite::OptionalExtension;
        let (path, hash): (String, String) = self
            .conn
            .query_row(
                "SELECT path, content_hash FROM assets WHERE id=?",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(CatalogError::AssetNotFound(id))?;
        let Some(resolver) = self.resolver.as_ref() else {
            // Preserve the desktop reader's existing path and read behavior.
            return Ok(ResolvedFile::new(path.into(), ()));
        };
        Ok(resolve_verified(
            resolver.as_ref(),
            &location(self, id)?,
            &hash,
        )?)
    }
}
