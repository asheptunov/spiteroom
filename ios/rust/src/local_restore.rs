//! Fixed-path restore with a durable intent. Neither store may open until
//! the intent has completed. The staged inputs survive every replacement,
//! allowing recovery to replay an interruption without trusting live files.
use super::*;

const INTENT: &str = "CatalogRestore";
const TRANSACTION: &str = "transaction.json";
const STORES: [(&str, &str); 2] = [("dcp-profiles", ".dcp"), ("xmp-looks", ".xmp")];

#[derive(Serialize, Deserialize)]
struct Transaction {
    format: u32,
    rollback: String,
    database_hash: String,
    registry_hash: String,
    resources: Vec<Vec<String>>,
}

/// Consumes the sole live catalog after the caller has drained every worker.
/// A failed preflight leaves the current catalog and registry untouched.
pub fn restore(catalog: Catalog, path: &Path, selected: &str) -> Result<Backup> {
    restore_with(catalog, path, selected, |_| Ok(()))
}

fn restore_with(
    catalog: Catalog,
    path: &Path,
    selected: &str,
    checkpoint: impl Fn(u8) -> Result<()>,
) -> Result<Backup> {
    let directory = root(path)?;
    if !valid_backup_name(selected) || directory.join(INTENT).try_exists()? {
        return Err(invalid(
            "A catalog restore is already pending or the backup is unavailable.",
        ));
    }
    let parent = directory.join(BACKUPS);
    require_directory(&parent)?;
    let chosen = parent.join(selected);
    let backup = read_record(&chosen)?;
    verify_backup(&chosen, &backup)?;
    let staged = tempfile::Builder::new()
        .prefix("restore-")
        .tempdir_in(directory)?;
    let database =
        portable_snapshot::import(&chosen.join(SNAPSHOT), &staged.path().join(SNAPSHOT))?;
    verify(&database, &backup.database_hash)?;
    check_format(&database)?;
    let registry = staged.path().join(REGISTRY);
    copy_new(&chosen.join(REGISTRY), &registry)?;
    verify(&registry, &backup.registry_hash)?;
    Registry::load(&registry)?;
    let resources = inventory(&staged.path().join(SNAPSHOT))?;
    merge_resources(directory, &staged.path().join(SNAPSHOT), &resources, false)?;

    let rollback = create(&catalog, path, true)?;
    let transaction = Transaction {
        format: FORMAT,
        rollback: rollback.name.clone(),
        database_hash: backup.database_hash,
        registry_hash: backup.registry_hash,
        resources,
    };
    write_new(
        &staged.path().join(TRANSACTION),
        &serde_json::to_vec(&transaction)?,
    )?;
    sync_directory(staged.path())?;
    drop(catalog);
    // SQLite's last connection has closed. Refuse any remaining sidecars,
    // since their contents must never be applied to another catalog.
    reject_sidecars(&catalog_session::catalog_path(path))?;
    fs::rename(staged.path(), directory.join(INTENT))?;
    sync_directory(directory)?;
    resume_with(path, checkpoint)?;
    Ok(rollback)
}

/// Must run before loading either store at startup or after a worker returns.
/// A malformed or inaccessible intent is an error, leaving the library closed.
pub fn resume_restore(path: &Path) -> Result<bool> {
    resume_with(path, |_| Ok(()))
}

fn resume_with(path: &Path, checkpoint: impl Fn(u8) -> Result<()>) -> Result<bool> {
    let directory = root(path)?;
    let intent = directory.join(INTENT);
    match fs::symlink_metadata(&intent) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
        Ok(_) => require_directory(&intent)?,
    }
    let record = intent.join(TRANSACTION);
    require_file(&record)?;
    let txn: Transaction = serde_json::from_reader(File::open(record)?)?;
    if txn.format != FORMAT || !valid_backup_name(&txn.rollback) {
        return Err(invalid(
            "The interrupted catalog restore cannot be verified.",
        ));
    }
    let rollback = directory.join(BACKUPS).join(&txn.rollback);
    let previous = read_record(&rollback)?;
    verify_backup(&rollback, &previous)?;
    let snapshot = intent.join(SNAPSHOT);
    require_directory(&snapshot)?;
    let database = snapshot.join(DATABASE);
    let registry = intent.join(REGISTRY);
    verify(&database, &txn.database_hash)?;
    verify(&registry, &txn.registry_hash)?;
    check_format(&database)?;
    Registry::load(&registry)?;
    if inventory(&snapshot)? != txn.resources {
        return Err(invalid(
            "The interrupted restore's editing resources failed verification.",
        ));
    }
    let target = catalog_session::catalog_path(path);
    reject_sidecars(&target)?;
    merge_resources(directory, &snapshot, &txn.resources, true)?;
    checkpoint(1)?;
    replace_verified(&database, &target, &txn.database_hash)?;
    checkpoint(2)?;
    replace_verified(&registry, path, &txn.registry_hash)?;
    checkpoint(3)?;
    verify(&target, &txn.database_hash)?;
    verify(path, &txn.registry_hash)?;
    sync_directory(directory)?;
    // Retire the whole intent atomically. Failure before this point leaves
    // the inputs available for another idempotent startup recovery.
    let completed = tempfile::Builder::new()
        .prefix("restore-completed-")
        .tempdir_in(directory)?;
    let completed_path = completed.keep();
    fs::remove_dir(&completed_path)?;
    fs::rename(intent, &completed_path)?;
    sync_directory(directory)?;
    let _ = fs::remove_dir_all(completed_path);
    Ok(true)
}

fn verify_backup(directory: &Path, backup: &Backup) -> Result<()> {
    let snapshot = directory.join(SNAPSHOT);
    require_directory(&snapshot)?;
    verify(&snapshot.join("snapshot.json"), &backup.snapshot_hash)?;
    verify(&snapshot.join(DATABASE), &backup.database_hash)?;
    verify(&directory.join(REGISTRY), &backup.registry_hash)?;
    Ok(())
}

fn copy_new(source: &Path, destination: &Path) -> Result<()> {
    require_file(source)?;
    let mut input = File::open(source)?;
    let mut output = File::create_new(destination)?;
    io::copy(&mut input, &mut output)?;
    output.sync_all()?;
    Ok(())
}

fn replace_verified(source: &Path, target: &Path, expected: &str) -> Result<()> {
    if target.try_exists()? {
        require_file(target)?;
        if digest(target)? == expected {
            return Ok(());
        }
    }
    let parent = root(target)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    io::copy(&mut File::open(source)?, staged.as_file_mut())?;
    staged.as_file().sync_all()?;
    verify(staged.path(), expected)?;
    staged.persist(target)?;
    sync_directory(parent)?;
    Ok(())
}

fn reject_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::symlink_metadata(name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
            Ok(_) => {
                return Err(invalid(
                    "Close all catalog connections before restoring the backup.",
                ))
            }
        }
    }
    Ok(())
}

fn inventory(snapshot: &Path) -> Result<Vec<Vec<String>>> {
    STORES
        .iter()
        .map(|(folder, extension)| {
            let path = snapshot.join(folder);
            if !path.try_exists()? {
                return Ok(Vec::new());
            }
            require_directory(&path)?;
            let mut names = Vec::new();
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| invalid("Invalid editing resource name."))?;
                let hash = resource_hash(&name, extension)?;
                verify(&entry.path(), hash)?;
                names.push(name);
            }
            names.sort();
            Ok(names)
        })
        .collect()
}

fn resource_hash<'a>(name: &'a str, extension: &str) -> Result<&'a str> {
    name.strip_suffix(extension)
        .filter(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        .ok_or_else(|| invalid("Invalid editing resource identity."))
}

fn merge_resources(
    root: &Path,
    snapshot: &Path,
    resources: &[Vec<String>],
    publish: bool,
) -> Result<()> {
    for ((folder, extension), names) in STORES.iter().zip(resources) {
        if names.is_empty() {
            continue;
        }
        let destination = root.join(folder);
        if publish {
            fs::create_dir_all(&destination)?;
        }
        if destination.try_exists()? {
            require_directory(&destination)?;
        }
        for name in names {
            let hash = resource_hash(name, extension)?;
            let target = destination.join(name);
            if target.try_exists()? {
                verify(&target, hash)?;
            } else if publish {
                let mut partial = tempfile::NamedTempFile::new_in(&destination)?;
                io::copy(
                    &mut File::open(snapshot.join(folder).join(name))?,
                    partial.as_file_mut(),
                )?;
                partial.as_file().sync_all()?;
                verify(partial.path(), hash)?;
                partial.persist_noclobber(&target)?;
                sync_directory(&destination)?;
            }
        }
    }
    if publish {
        sync_directory(root)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "local_restore_tests.rs"]
mod tests;
