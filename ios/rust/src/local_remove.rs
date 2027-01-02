//! Catalog-only removal through the same durable replacement used by restore.
use super::*;

/// Drop only the selected catalog rows, without moving or deleting any original.
pub fn remove(catalog: Catalog, path: &Path, ids: &[AssetId]) -> Result<Backup> {
    remove_with(catalog, path, ids, |_| Ok(()))
}

fn out_of_space(error: &(dyn std::error::Error + 'static)) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|error| error.raw_os_error() == Some(libc::ENOSPC))
        || error
            .to_string()
            .to_ascii_lowercase()
            .contains("database or disk is full")
        || error.source().is_some_and(out_of_space)
}

pub(super) fn remove_with(
    catalog: Catalog,
    path: &Path,
    ids: &[AssetId],
    checkpoint: impl Fn(Boundary) -> Result<()>,
) -> Result<Backup> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err(invalid("Select photos to remove."));
    }
    for id in &ids {
        if catalog.get(*id)?.is_none() {
            return Err(invalid("A selected photo is no longer in the catalog."));
        }
    }
    replace_with(catalog, path, Replacement::Remove(&ids), checkpoint).map_err(|error| {
        if !error.is::<PublishedChange>() && out_of_space(error.as_ref()) {
            invalid("Not enough free space to back up and remove these photos. Free space and try again.")
        } else {
            error
        }
    })
}

pub(super) fn remove_staged(database: &Path, registry: &Path, ids: &[AssetId]) -> Result<()> {
    let catalog = rpe_catalog::management::connect(database)?;
    for id in ids {
        catalog.remove_asset(*id)?;
    }
    // The hash index includes hidden rows and every frame of a roll, unlike
    // Gallery queries. Never revoke access to a surviving sibling.
    let mut bindings = Registry::load(registry)?;
    bindings.retain_hashes(&catalog.hash_index()?);
    drop(catalog);
    reject_sidecars(database)?;
    rpe_catalog::management::validate(database)?;
    File::open(database)?.sync_all()?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(registry)?;
    file.write_all(&serde_json::to_vec(&bindings)?)?;
    file.sync_all()?;
    // The directory sync also persists the deletion of SQLite's stage journal.
    sync_directory(root(database)?)?;
    Ok(())
}
