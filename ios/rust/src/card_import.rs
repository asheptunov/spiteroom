//! One verified card original at a time reaches the registry and catalog.
//! A terminated app can reuse published originals, and a registry entry saved
//! before its catalog row is recovered by ordinary launch reconciliation.
use crate::{
    card_copy, catalog_session,
    file_registry::{Grant, PhotoSource, Registry},
    source_scan,
};
use rpe_catalog::{
    import::{hash_file_until, import_referenced_file},
    organization::locations::ResolvedFile,
    ImportId, RollPolicy,
};
use spiteroom_ios_bridge::{resolver::ReadableLease, Provider, Request};
use std::{
    path::Path,
    sync::{atomic::AtomicBool, Arc},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Progress {
    #[default]
    Finding,
    Copying {
        completed: usize,
        total: usize,
        name: String,
    },
}

pub fn run<P: Provider>(
    path: &Path,
    mut registry: Registry,
    grants: Vec<Grant>,
    provider: &P,
    request: &Request,
    mut progress: impl FnMut(Progress),
) -> Result<Vec<String>, String>
where
    P::Lease: ReadableLease,
{
    let root = path
        .parent()
        .ok_or("Photo library storage is unavailable.")?;
    let mut candidates = Vec::new();
    let mut failures = Vec::new();
    progress(Progress::Finding);
    for grant in grants {
        check_request(request)?;
        match source_scan::discover(grant, provider, request) {
            Ok(photos) => candidates.extend(photos),
            Err(error) => failures.push(error),
        }
    }
    if candidates.is_empty() && failures.is_empty() {
        return Ok(vec!["No supported photos found.".into()]);
    }
    let catalog = rpe_catalog::v2_choice::connect(&catalog_session::catalog_path(path))
        .map_err(|error| error.to_string())?;
    let cancel = Arc::new(AtomicBool::new(false));
    request.bind_cancellation(&cancel);
    let mut import_id: Option<ImportId> = None;
    let total = candidates.len();
    for (index, candidate) in candidates.into_iter().enumerate() {
        check_request(request)?;
        progress(Progress::Copying {
            completed: index,
            total,
            name: candidate.name().into(),
        });
        let photo = (|| {
            let lease = candidate.acquire(provider, request)?;
            let hash = hash_file_until(lease.path(), || request.cancelled())
                .map_err(|error| error.to_string())?;
            let relative =
                card_copy::copy_to_library(root, lease.path(), &hash, || request.cancelled())?;
            Ok::<_, card_copy::CopyError>(PhotoSource::managed(relative, hash))
        })();
        let photo = match photo {
            Ok(photo) => photo,
            Err(card_copy::CopyError::StorageFull) => {
                return Err(card_copy::CopyError::StorageFull.to_string())
            }
            Err(error) => {
                check_request(request)?;
                failures.push(format!("{}: {error}", candidate.name()));
                continue;
            }
        };
        // The source lease is no longer required. A lost card cannot prevent
        // this photo from becoming part of the library.
        if !registry.candidates(&photo.hash).contains(&photo) {
            let updated = registry.prepare(path, vec![photo.clone()])?;
            let mut committed = Ok(());
            if !request.complete((), |_| committed = Registry::commit(path)) {
                let _ = std::fs::remove_file(path.with_extension("tmp"));
                return Err(interrupted());
            }
            committed?;
            Registry::sync_committed(path)?;
            registry = updated;
        }
        check_request(request)?;
        let id = match import_id {
            Some(id) => id,
            None => {
                let id = catalog
                    .begin_import(None)
                    .map_err(|error| error.to_string())?;
                import_id = Some(id);
                id
            }
        };
        let resolved = ResolvedFile::new(
            card_copy::managed_path(root, &photo.relative, &photo.hash)
                .map_err(|error| error.to_string())?,
            (),
        );
        match import_referenced_file(
            &catalog,
            &resolved,
            &photo.hash,
            id,
            RollPolicy::Unpack,
            &cancel,
        ) {
            Ok(report) => {
                check_request(request)?;
                if report.failed.is_empty()
                    && (!report.imported.is_empty()
                        || report.skipped_duplicates > 0
                        || report.restored > 0)
                {
                    card_copy::finish_import(root, &photo.hash)
                        .map_err(|error| error.to_string())?;
                }
                failures.extend(
                    report
                        .failed
                        .into_iter()
                        .map(|(_, error)| format!("{}: {error}", photo.name())),
                );
            }
            Err(error) => failures.push(format!("{}: {error}", photo.name())),
        }
    }
    check_request(request)?;
    Ok(failures)
}

/// Recover copies that reached durable publication before the registry was
/// committed. There is no dependency on the original card grant.
pub fn recover_published(
    path: &Path,
    registry: &Registry,
    request: &Request,
) -> Result<Vec<PhotoSource>, String> {
    let root = path
        .parent()
        .ok_or("Photo library storage is unavailable.")?;
    let sources = card_copy::recover_published(
        root,
        |hash, relative| {
            registry
                .candidates(hash)
                .iter()
                .any(|source| source.grant.managed && source.relative == relative)
        },
        || request.cancelled(),
    )
    .map_err(|error| error.to_string())?;
    Ok(sources
        .into_iter()
        .map(|(hash, relative)| PhotoSource::managed(relative, hash))
        .collect())
}

fn interrupted() -> String {
    "Copy interrupted. Choose the same source under Copy to library to continue.".into()
}

fn check_request(request: &Request) -> Result<(), String> {
    if request.cancelled() {
        Err(interrupted())
    } else {
        Ok(())
    }
}
