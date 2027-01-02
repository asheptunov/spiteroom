//! A shared SQLite catalog and a separate, device-local source grant registry.
//! Neither a bookmark nor an iPad mount path is a photo's identity.
use crate::file_registry::{PhotoSource, Registry};
use rpe_catalog::{
    import::import_referenced_file,
    organization::locations::{
        self, Access, Location, LocationResolver, ResolvedFile, Unavailable, UnavailableKind,
    },
    query::QuerySpec,
    Asset, Catalog, RollPolicy,
};
use spiteroom_ios_bridge::{resolver::ReadableLease, AccessError, Provider, Request};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc},
};

pub fn catalog_path(registry_path: &Path) -> PathBuf {
    registry_path.with_file_name("Library.rpedb")
}

pub fn assets(catalog: &Catalog) -> Result<Vec<Asset>, String> {
    catalog
        .query(&QuerySpec::default())
        .map_err(|error| error.to_string())
}

/// Reconcile the durable grant registry with the catalog. The grants are saved
/// first so an interruption can always be retried on next launch. An offline
/// legacy source remains in the registry until its bytes become accessible.
pub fn reconcile<P: Provider>(
    catalog: &Catalog,
    registry: &Registry,
    provider: &P,
    request: &Request,
) -> Result<Vec<String>, String>
where
    P::Lease: ReadableLease,
{
    let cancel = Arc::new(AtomicBool::new(false));
    request.bind_cancellation(&cancel);
    let mut failures = Vec::new();
    let mut import_id = None;
    for index in 0..registry.len() {
        if request.cancelled() {
            return Err("Import interrupted. Open the photos again to retry.".into());
        }
        let photo = registry.photo(index);
        if catalog
            .find_by_hash(&photo.hash)
            .map_err(|error| error.to_string())?
            .is_some_and(|asset| !asset.hidden)
        {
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
        let mut failure = "No readable source".to_owned();
        for source in registry.candidates(&photo.hash) {
            match acquire(provider, &source, request) {
                Ok(file) => match import_referenced_file(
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
    pub asset: Asset,
    location: Location,
    sources: Vec<PhotoSource>,
}

impl CatalogPhoto {
    pub fn new(catalog: &Catalog, asset: Asset, registry: &Registry) -> Result<Self, String> {
        let location = locations::location(catalog, asset.id).map_err(|error| error.to_string())?;
        let sources = registry.candidates(&asset.content_hash);
        Ok(Self {
            asset,
            location,
            sources,
        })
    }

    pub fn resolve<P: Provider + Send + Sync + 'static>(
        &self,
        provider: P,
        request: Request,
    ) -> Result<ResolvedFile, String>
    where
        P::Lease: ReadableLease,
    {
        let resolver = GrantResolver {
            provider,
            request,
            location: self.location.clone(),
            sources: self.sources.clone(),
        };
        locations::resolve_verified(&resolver, &self.location, &self.asset.content_hash)
            .map_err(|error| error.to_string())
    }
}

struct GrantResolver<P> {
    provider: P,
    request: Request,
    location: Location,
    sources: Vec<PhotoSource>,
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
            .map(|source| acquire(&self.provider, source, &self.request))
            .collect()
    }

    fn enumerate(&self, _: &Location, _: bool) -> Result<Vec<Location>, Unavailable> {
        Err(Unavailable::new(
            UnavailableKind::Permission,
            "choose a folder to enumerate",
        ))
    }
}

fn acquire<P: Provider>(provider: &P, source: &PhotoSource, request: &Request) -> Access
where
    P::Lease: ReadableLease,
{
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
