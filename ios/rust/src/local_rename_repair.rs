//! Restore-time source repair within a registered private hash directory.
use super::*;

/// Repair existing managed bindings in a mutable restore stage. Archived
/// snapshots and their checksums are never changed. Search strictly inside
/// the registered hash directory, only when its old filename has disappeared.
pub fn repair_archived(root: &Path, database: &Path, path: &Path) -> Result<()> {
    let catalog = rpe_catalog::management::connect(database).map_err(message)?;
    let mut registry = Registry::load(path)?;
    let changed = registry.map_managed_paths(|hash, old| {
        let Some(new) = unique_replacement(root, hash, old)? else {
            return Ok(None);
        };
        if let Some(stored) = check_catalog(&catalog, hash, old, &new, root)? {
            private_copy::relink_container(&catalog, hash, &stored, &root.join(&new))
                .map_err(message)?;
        }
        Ok(Some(new))
    })?;
    drop(catalog);
    if changed {
        registry.save_durable(path)?;
        sync(database)?;
    }
    Ok(())
}

fn unique_replacement(root: &Path, hash: &str, old: &Path) -> Result<Option<PathBuf>> {
    // A backup can include disconnected or damaged local files. Retain that
    // binding unchanged unless exactly one current file proves its identity.
    let old_path = match card_copy::managed_location(root, old, hash) {
        Ok(path) => path,
        Err(_) => return Ok(None),
    };
    match fs::symlink_metadata(&old_path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        _ => return Ok(None),
    }
    let directory = old_path.parent().unwrap();
    let mut found = None;
    for entry in fs::read_dir(directory).map_err(message)? {
        let entry = entry.map_err(message)?;
        let file = entry.path();
        if entry.file_type().map_err(message)?.is_file()
            && rpe_core::is_supported(&file)
            && identity(&file).is_ok_and(|id| id.sha256() == Some(hash))
        {
            let relative = relative(hash, &name(&file)?)?;
            if found.replace(relative).is_some() {
                return Err("Several private copies match an original in this backup.".into());
            }
        }
    }
    Ok(found)
}
