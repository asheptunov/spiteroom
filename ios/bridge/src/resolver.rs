use crate::{AccessError, Lifecycle, Provider, Request};
use rpe_catalog::organization::locations::{
    Access, Location, LocationResolver, ResolvedFile, Unavailable, UnavailableKind,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

pub trait ReadableLease: Send + Sync + 'static {
    fn path(&self) -> &Path;
}

/// Grants are device-local and supplied by the native picker. Managed root
/// bookmarks point to the selected drive/library parent.
pub struct Resolver<P> {
    pub lifecycle: Lifecycle,
    pub provider: P,
    pub grants: BTreeMap<String, Vec<Vec<u8>>>,
}

fn unavailable(error: AccessError) -> Unavailable {
    let kind = match error {
        AccessError::StaleGrant | AccessError::Permission => UnavailableKind::Permission,
        AccessError::Offline => UnavailableKind::Offline,
        AccessError::Missing => UnavailableKind::Missing,
        _ => UnavailableKind::Other,
    };
    Unavailable::new(kind, format!("{error:?}"))
}

fn io_error(error: io::Error) -> Unavailable {
    let kind = match error.kind() {
        io::ErrorKind::NotFound => UnavailableKind::Missing,
        io::ErrorKind::PermissionDenied => UnavailableKind::Permission,
        _ => UnavailableKind::Other,
    };
    Unavailable::new(kind, error.to_string())
}

fn check_request(request: &Request) -> Result<(), Unavailable> {
    if request.cancelled() {
        Err(unavailable(AccessError::Cancelled))
    } else {
        Ok(())
    }
}

impl<P: Provider> Resolver<P>
where
    P::Lease: ReadableLease,
{
    fn acquire_one(
        &self,
        grant: &[u8],
        root: &str,
        relative: &Path,
        request: &Request,
    ) -> Result<P::Lease, Unavailable> {
        check_request(request)?;
        let library = Path::new(rpe_core::brand::MANAGED_LIBRARY_DIR);
        let marker = self
            .provider
            .acquire(grant, &library.join(".library-id"), request)
            .map_err(unavailable)?;
        check_request(request)?;
        let marker_info = fs::symlink_metadata(marker.path()).map_err(io_error)?;
        if !marker_info.is_file() || marker_info.len() != root.len() as u64 {
            return Err(unavailable(AccessError::Offline));
        }
        let actual = fs::read_to_string(marker.path()).map_err(io_error)?;
        if actual != root {
            return Err(unavailable(AccessError::Offline));
        }
        let marker_path = marker.path().canonicalize().map_err(io_error)?;
        let base = marker_path
            .parent()
            .ok_or_else(|| unavailable(AccessError::Permission))?
            .join("Originals");
        drop(marker);
        check_request(request)?;
        let file = self
            .provider
            .acquire(grant, &library.join("Originals").join(relative), request)
            .map_err(unavailable)?;
        let canonical = file.path().canonicalize().map_err(io_error)?;
        if !canonical.starts_with(&base) {
            return Err(unavailable(AccessError::Permission));
        }
        check_request(request)?;
        Ok(file)
    }

    fn acquire(
        &self,
        root: &str,
        relative: &Path,
        request: &Request,
    ) -> Vec<Result<P::Lease, Unavailable>> {
        let Some(grants) = self.grants.get(root) else {
            return vec![Err(unavailable(AccessError::Offline))];
        };
        if relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return vec![Err(unavailable(AccessError::Permission))];
        }
        let mut candidates = Vec::new();
        for grant in grants {
            if let Err(error) = check_request(request) {
                return vec![Err(error)];
            }
            candidates.push(self.acquire_one(grant, root, relative, request));
        }
        if let Err(error) = check_request(request) {
            return vec![Err(error)];
        }
        candidates
    }
}

impl<P: Provider> LocationResolver for Resolver<P>
where
    P::Lease: ReadableLease,
{
    fn access(&self, location: &Location) -> Vec<Access> {
        let Location::Managed { root, relative } = location else {
            return vec![Err(unavailable(AccessError::Permission))];
        };
        let Some(request) = self.lifecycle.request() else {
            return vec![Err(unavailable(AccessError::Cancelled))];
        };
        if relative.as_os_str().is_empty() {
            return vec![Err(unavailable(AccessError::Permission))];
        }
        let candidates: Vec<_> = self
            .acquire(root, relative, &request)
            .into_iter()
            .map(|result| {
                result.and_then(|lease| {
                    if !fs::metadata(lease.path()).map_err(io_error)?.is_file() {
                        return Err(unavailable(AccessError::Missing));
                    }
                    // Verify the path is readable before publishing the lease.
                    fs::File::open(lease.path()).map_err(io_error)?;
                    check_request(&request)?;
                    Ok(ResolvedFile::new(lease.path().to_owned(), lease))
                })
            })
            .collect();
        if let Err(error) = check_request(&request) {
            return vec![Err(error)];
        }
        candidates
    }

    fn enumerate(
        &self,
        directory: &Location,
        recursive: bool,
    ) -> Result<Vec<Location>, Unavailable> {
        let Location::Managed { root, relative } = directory else {
            return Err(unavailable(AccessError::Permission));
        };
        let request = self
            .lifecycle
            .request()
            .ok_or_else(|| unavailable(AccessError::Cancelled))?;
        let mut output = BTreeSet::new();
        let mut failure = unavailable(AccessError::Offline);
        let mut available = false;
        for lease in self.acquire(root, relative, &request) {
            check_request(&request)?;
            let lease = match lease {
                Ok(lease) => lease,
                Err(error) => {
                    failure = error;
                    continue;
                }
            };
            if !fs::metadata(lease.path()).map_err(io_error)?.is_dir() {
                failure = unavailable(AccessError::Missing);
                continue;
            }
            walk(
                lease.path(),
                lease.path(),
                relative,
                recursive,
                &request,
                &mut output,
            )?;
            available = true;
        }
        check_request(&request)?;
        if !available {
            return Err(failure);
        }
        Ok(output
            .into_iter()
            .map(|relative| Location::Managed {
                root: root.clone(),
                relative,
            })
            .collect())
    }
}

fn walk(
    base: &Path,
    directory: &Path,
    relative: &Path,
    recursive: bool,
    request: &Request,
    output: &mut BTreeSet<PathBuf>,
) -> Result<(), Unavailable> {
    check_request(request)?;
    for item in fs::read_dir(directory).map_err(io_error)? {
        check_request(request)?;
        let item = item.map_err(io_error)?;
        if item.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let kind = item.file_type().map_err(io_error)?;
        let path = item.path();
        if kind.is_dir() && recursive {
            walk(base, &path, relative, true, request, output)?;
        }
        if kind.is_file() && rpe_core::is_supported(&path) {
            let suffix = path
                .strip_prefix(base)
                .map_err(|_| unavailable(AccessError::Permission))?;
            output.insert(relative.join(suffix));
        }
    }
    Ok(())
}
