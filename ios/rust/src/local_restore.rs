//! Fixed-path restore with a durable intent. Neither store may open until
//! the intent has completed. Fully prepared files are installed by rename.
//! Recovery verifies the digest of whichever name holds each prepared file.
use super::*;

const INTENT: &str = "CatalogRestore";
const PREPARING: &str = "CatalogRestorePreparing";
const COMPLETE: &str = "CatalogRestoreCompleted";
const TRANSACTION: &str = "transaction.json";
const STORES: [(&str, &str); 2] = [("dcp-profiles", ".dcp"), ("xmp-looks", ".xmp")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    Prepared,
    ResourceLinked,
    ResourcesSynced,
    DatabaseRenamed,
    DatabaseSynced,
    RegistryRenamed,
    RegistrySynced,
}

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
    checkpoint: impl Fn(Boundary) -> Result<()>,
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
    let staged = directory.join(PREPARING);
    remove_transient(&staged)?;
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&staged)?;
    let database = portable_snapshot::import(&chosen.join(SNAPSHOT), &staged.join(SNAPSHOT))?;
    verify(&database, &backup.database_hash)?;
    check_format(&database)?;
    let registry = staged.join(REGISTRY);
    copy_new(&chosen.join(REGISTRY), &registry)?;
    verify(&registry, &backup.registry_hash)?;
    Registry::load(&registry)?;
    let resources = inventory(&staged.join(SNAPSHOT))?;
    merge_resources(
        directory,
        &staged.join(SNAPSHOT),
        &resources,
        false,
        &checkpoint,
    )?;

    let rollback = create(&catalog, path, true)?;
    let transaction = Transaction {
        format: FORMAT,
        rollback: rollback.name.clone(),
        database_hash: backup.database_hash,
        registry_hash: backup.registry_hash,
        resources,
    };
    write_new(
        &staged.join(TRANSACTION),
        &serde_json::to_vec(&transaction)?,
    )?;
    sync_directory(&staged)?;
    checkpoint(Boundary::Prepared)?;
    drop(catalog);
    // SQLite's last connection has closed. Refuse any remaining sidecars,
    // since their contents must never be applied to another catalog.
    reject_sidecars(&catalog_session::catalog_path(path))?;
    fs::rename(&staged, directory.join(INTENT))?;
    sync_directory(directory)?;
    resume_with(path, checkpoint)?;
    Ok(rollback)
}

/// Must run before loading either store at startup or after a worker returns.
/// A malformed or inaccessible intent is an error, leaving the library closed.
pub fn resume_restore(path: &Path) -> Result<bool> {
    resume_with(path, |_| Ok(()))
}

fn resume_with(path: &Path, checkpoint: impl Fn(Boundary) -> Result<()>) -> Result<bool> {
    let directory = root(path)?;
    let intent = directory.join(INTENT);
    // Only the fixed, app-owned names are abandoned work. Never inspect or
    // delete an original, completed backup, or unrelated file during cleanup.
    let _ = remove_transient(&directory.join(PREPARING));
    let _ = remove_transient(&directory.join(COMPLETE));
    cleanup_incomplete_backups(directory);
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
    let target = catalog_session::catalog_path(path);
    reject_sidecars(&target)?;
    check_format(prepared_or_installed(
        &database,
        &target,
        &txn.database_hash,
    )?)?;
    Registry::load(prepared_or_installed(&registry, path, &txn.registry_hash)?)?;
    if inventory(&snapshot)? != txn.resources {
        return Err(invalid(
            "The interrupted restore's editing resources failed verification.",
        ));
    }
    merge_resources(directory, &snapshot, &txn.resources, true, &checkpoint)?;
    checkpoint(Boundary::ResourcesSynced)?;
    install_prepared(&database, &target, &txn.database_hash, || {
        checkpoint(Boundary::DatabaseRenamed)
    })?;
    checkpoint(Boundary::DatabaseSynced)?;
    install_prepared(&registry, path, &txn.registry_hash, || {
        checkpoint(Boundary::RegistryRenamed)
    })?;
    checkpoint(Boundary::RegistrySynced)?;
    verify(&target, &txn.database_hash)?;
    verify(path, &txn.registry_hash)?;
    sync_directory(directory)?;
    // Retire the whole intent atomically. No additional full catalog copy or
    // allocation is required after publishing the intent.
    let completed = directory.join(COMPLETE);
    remove_transient(&completed)?;
    fs::rename(intent, &completed)?;
    sync_directory(directory)?;
    let _ = remove_transient(&completed);
    Ok(true)
}

fn remove_transient(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(path)?;
            Ok(())
        }
        Ok(_) => Err(invalid("Expected an app-owned restore folder.")),
    }
}

fn cleanup_incomplete_backups(directory: &Path) {
    let parent = directory.join(BACKUPS);
    if require_directory(&parent).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(valid_backup_name)
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let path = entry.path();
        if fs::symlink_metadata(path.join(RECORD))
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        {
            let _ = remove_transient(&path);
        }
    }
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

/// The rename can have happened before an interruption. Verify the stage if
/// present, or the installed file if the stage name has already disappeared.
fn prepared_or_installed<'a>(
    source: &'a Path,
    target: &'a Path,
    expected: &str,
) -> Result<&'a Path> {
    let path = match fs::symlink_metadata(source) {
        Ok(_) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => target,
        Err(error) => return Err(error.into()),
    };
    verify(path, expected)?;
    Ok(path)
}

fn install_prepared(
    source: &Path,
    target: &Path,
    expected: &str,
    renamed: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if prepared_or_installed(source, target, expected)? == source {
        match fs::symlink_metadata(target) {
            Ok(_) => require_file(target)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        fs::rename(source, target)?;
        renamed()?;
    }
    // Both directories may need to persist the rename even if it happened
    // during an earlier run. The staged file itself was synced pre-intent.
    sync_directory(root(source)?)?;
    sync_directory(root(target)?)?;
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
    checkpoint: &impl Fn(Boundary) -> Result<()>,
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
                // The verified resource is immutable and already durable in
                // the staged snapshot on this filesystem. No byte copy is
                // needed to install it, and a collision never overwrites data.
                fs::hard_link(snapshot.join(folder).join(name), &target)?;
                checkpoint(Boundary::ResourceLinked)?;
            }
        }
        if publish {
            // On replay, a verified file may be linked just before a crash
            // but its parent entry not yet durable. Sync even on reuse.
            sync_directory(&destination)?;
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
