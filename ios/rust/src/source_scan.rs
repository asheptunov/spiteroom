//! Discover a selected source without reading all its photo bytes up front.
use crate::file_registry::{Grant, PhotoSource};
use spiteroom_ios_bridge::{resolver::ReadableLease, Provider, Request};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct Candidate {
    grant: Arc<Grant>,
    relative: PathBuf,
}

impl Candidate {
    pub fn name(&self) -> &str {
        self.relative
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.grant.name)
    }

    pub fn acquire<P: Provider>(
        &self,
        provider: &P,
        request: &Request,
    ) -> Result<P::Lease, String> {
        provider
            .acquire(&self.grant.bookmark, &self.relative, request)
            .map_err(|_| {
                format!(
                    "Could not read {}. Reconnect the source and try again.",
                    self.name()
                )
            })
    }

    pub fn with_hash(self, hash: String) -> PhotoSource {
        PhotoSource {
            grant: self.grant,
            relative: self.relative,
            hash,
        }
    }
}

pub fn discover<P: Provider>(
    grant: Grant,
    provider: &P,
    request: &Request,
) -> Result<Vec<Candidate>, String>
where
    P::Lease: ReadableLease,
{
    let grant = Arc::new(grant);
    let lease = provider
        .acquire(&grant.bookmark, Path::new(""), request)
        .map_err(|_| format!("Could not open {}. Choose the source again.", grant.name))?;
    if !grant.folder {
        return Ok(if rpe_core::is_supported(lease.path()) {
            vec![Candidate {
                grant,
                relative: PathBuf::new(),
            }]
        } else {
            Vec::new()
        });
    }
    let mut photos = Vec::new();
    let mut directories = vec![lease.path().to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).map_err(|error| error.to_string())? {
            if request.cancelled() {
                return Err("Import interrupted".into());
            }
            let entry = entry.map_err(|error| error.to_string())?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            if kind.is_dir() {
                directories.push(entry.path());
            }
            if kind.is_file() && rpe_core::is_supported(&entry.path()) {
                let relative = entry
                    .path()
                    .strip_prefix(lease.path())
                    .map_err(|error| error.to_string())?
                    .to_owned();
                photos.push(Candidate {
                    grant: grant.clone(),
                    relative,
                });
            }
        }
    }
    photos.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(photos)
}
