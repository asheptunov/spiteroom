//! A shared SQLite catalog and a separate, device-local source grant registry.
//! Neither a bookmark nor an iPad mount path is a photo's identity.
use crate::{
    card_copy,
    file_registry::{PhotoSource, Registry},
};
use rpe_catalog::{
    import::{import_referenced_file, recover_referenced_file},
    organization::locations::{
        self, Access, Location, LocationResolver, ResolvedFile, Unavailable, UnavailableKind,
    },
    Catalog, PhotoSummary, RollPolicy,
};
use spiteroom_ios_bridge::{resolver::ReadableLease, AccessError, Provider, Request};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc},
};

pub fn catalog_path(registry_path: &Path) -> PathBuf {
    registry_path.with_file_name("Library.rpedb")
}

/// A newly created local catalog uses the latest process available in the
/// released desktop baseline. Opening an existing catalog never opts it in.
pub fn open_local(registry_path: &Path) -> Result<Catalog, String> {
    let path = catalog_path(registry_path);
    let new = !path.exists();
    let catalog = Catalog::open(path).map_err(|error| error.to_string())?;
    if new {
        rpe_catalog::v2_choice::turn_on_with_version(&catalog, rpe_core::V2Minor::V2_1)
            .map_err(|error| error.to_string())?;
    }
    Ok(catalog)
}

pub fn assets(catalog: &Catalog) -> Result<Vec<PhotoSummary>, String> {
    catalog.photo_summaries().map_err(|error| error.to_string())
}

/// A catalog row keeps its interoperable referenced path. The device can
/// display the most recently selected name after a verified rebind.
pub fn source_display_name(registry: &Registry, asset: &PhotoSummary) -> String {
    let name = registry
        .preferred_name(&asset.content_hash)
        .unwrap_or(&asset.filename);
    frame_name(name, asset.frame_index)
}

fn frame_name(name: &str, frame: u32) -> String {
    if frame == 0 {
        name.to_owned()
    } else {
        format!("{name}#{frame}")
    }
}

/// Reconcile the durable grant registry with the catalog. The grants are saved
/// first so an interruption can always be retried on next launch. An offline
/// legacy source remains in the registry until its bytes become accessible.
pub fn reconcile<P: Provider>(
    catalog: &Catalog,
    registry: &Registry,
    provider: &P,
    request: &Request,
    selected: &HashSet<String>,
) -> Result<Vec<String>, String>
where
    P::Lease: ReadableLease,
{
    let root = catalog
        .path()
        .and_then(Path::parent)
        .ok_or("Photo library storage is unavailable.")?;
    let cancel = Arc::new(AtomicBool::new(false));
    request.bind_cancellation(&cancel);
    let mut failures = Vec::new();
    let known = catalog.hash_index().map_err(|error| error.to_string())?;
    let mut import_id = None;
    for index in 0..registry.len() {
        if request.cancelled() {
            return Err("Import interrupted. Open the photos again to retry.".into());
        }
        let photo = registry.photo(index);
        // Startup reconciliation does not unhide any existing photo. An
        // explicit selection runs the shared importer's per-frame dedup and
        // restore path, including rolls with only some frames catalogued.
        let pending = photo.grant.managed && card_copy::pending_import(root, &photo.hash);
        if known.contains_key(&photo.hash) && !selected.contains(&photo.hash) && !pending {
            continue;
        }
        let import_id = match import_id {
            Some(id) => id,
            None => {
                let id = catalog
                    .begin_import(None)
                    .map_err(|error| error.to_string())?;
                import_id = Some(id);
                id
            }
        };
        let import = if selected.contains(&photo.hash) {
            import_referenced_file
        } else {
            recover_referenced_file
        };
        let mut failure = "No readable source".to_owned();
        for source in registry.candidates(&photo.hash) {
            match acquire(provider, &source, request, root) {
                Ok(file) => match import(
                    catalog,
                    &file,
                    &photo.hash,
                    import_id,
                    RollPolicy::Unpack,
                    &cancel,
                ) {
                    Ok(report)
                        if !report.imported.is_empty()
                            || report.skipped_duplicates > 0
                            || report.restored > 0 =>
                    {
                        if pending && report.failed.is_empty() && !request.cancelled() {
                            card_copy::finish_import(root, &photo.hash)
                                .map_err(|error| error.to_string())?;
                        }
                        failures.extend(report.failed.into_iter().map(|(_, reason)| reason));
                        failure.clear();
                        break;
                    }
                    Ok(report) => {
                        if let Some((_, reason)) = report.failed.into_iter().next() {
                            failure = reason;
                        }
                    }
                    Err(error) => failure = error.to_string(),
                },
                Err(error) => failure = error.to_string(),
            }
        }
        if !failure.is_empty() {
            failures.push(format!("{}: {failure}", photo.name()));
        }
    }
    if request.cancelled() {
        return Err("Import interrupted. Open the photos again to retry.".into());
    }
    Ok(failures)
}

/// A photo's catalog identity plus the relevant local grants. A grant is
/// only a candidate for readable access, even after a rebind.
#[derive(Clone)]
pub struct CatalogPhoto {
    pub asset: PhotoSummary,
    catalog_path: PathBuf,
    location: Location,
    sources: Vec<PhotoSource>,
}

impl CatalogPhoto {
    pub fn new(
        catalog: &Catalog,
        asset: PhotoSummary,
        registry: &Registry,
    ) -> Result<Self, String> {
        let catalog_path = catalog
            .path()
            .ok_or("Photo library storage is unavailable.")?
            .to_owned();
        let location = locations::location(catalog, asset.id).map_err(|error| error.to_string())?;
        let sources = registry.candidates(&asset.content_hash);
        Ok(Self {
            asset,
            catalog_path,
            location,
            sources,
        })
    }

    pub fn catalog_path(&self) -> &Path {
        &self.catalog_path
    }

    pub fn original_name(&self) -> &str {
        self.sources
            .first()
            .map(PhotoSource::name)
            .unwrap_or(&self.asset.filename)
    }

    pub fn display_name(&self) -> String {
        frame_name(self.original_name(), self.asset.frame_index)
    }

    pub fn resolve<P: Provider + Send + Sync + 'static>(
        &self,
        provider: P,
        request: Request,
    ) -> Result<ResolvedFile, String>
    where
        P::Lease: ReadableLease,
    {
        self.resolve_until(provider, request, || false)
    }

    pub fn resolve_until<P: Provider + Send + Sync + 'static>(
        &self,
        provider: P,
        request: Request,
        cancelled: impl Fn() -> bool,
    ) -> Result<ResolvedFile, String>
    where
        P::Lease: ReadableLease,
    {
        let resolver = GrantResolver {
            provider,
            request,
            location: self.location.clone(),
            sources: self.sources.clone(),
            root: self
                .catalog_path
                .parent()
                .ok_or("Photo library storage is unavailable.")?
                .to_owned(),
        };
        locations::resolve_verified_until(
            &resolver,
            &self.location,
            &self.asset.content_hash,
            || cancelled() || resolver.request.cancelled(),
        )
        .map_err(|error| match error.kind {
            _ if self
                .sources
                .first()
                .is_some_and(|source| source.grant.managed) =>
            {
                format!(
                    "Could not read the copy of {}. Copy the matching source to the library again.",
                    self.display_name()
                )
            }
            UnavailableKind::Damaged => format!(
                "The original for {} has changed. Choose the matching file in Files.",
                self.display_name()
            ),
            _ => format!("Reconnect the source for {} in Files.", self.display_name()),
        })
    }
}

struct GrantResolver<P> {
    provider: P,
    request: Request,
    location: Location,
    sources: Vec<PhotoSource>,
    root: PathBuf,
}

impl<P: Provider + Send + Sync> LocationResolver for GrantResolver<P>
where
    P::Lease: ReadableLease,
{
    fn access(&self, location: &Location) -> Vec<Access> {
        if location != &self.location {
            return vec![Err(Unavailable::new(
                UnavailableKind::Permission,
                "grant does not belong to this photo",
            ))];
        }
        self.sources
            .iter()
            .map(|source| acquire(&self.provider, source, &self.request, &self.root))
            .collect()
    }

    fn enumerate(&self, _: &Location, _: bool) -> Result<Vec<Location>, Unavailable> {
        Err(Unavailable::new(
            UnavailableKind::Permission,
            "choose a folder to enumerate",
        ))
    }
}

fn acquire<P: Provider>(
    provider: &P,
    source: &PhotoSource,
    request: &Request,
    root: &Path,
) -> Access
where
    P::Lease: ReadableLease,
{
    if source.grant.managed {
        let path = card_copy::managed_path(root, &source.relative, &source.hash)
            .map_err(|error| Unavailable::new(UnavailableKind::Missing, error.to_string()))?;
        return Ok(ResolvedFile::new(path, ()));
    }
    let lease = provider
        .acquire(&source.grant.bookmark, &source.relative, request)
        .map_err(|error| {
            let kind = match error {
                AccessError::StaleGrant | AccessError::Permission => UnavailableKind::Permission,
                AccessError::Missing => UnavailableKind::Missing,
                AccessError::Offline => UnavailableKind::Offline,
                _ => UnavailableKind::Other,
            };
            Unavailable::new(kind, format!("{error:?}"))
        })?;
    Ok(ResolvedFile::new(lease.path().to_owned(), lease))
}
