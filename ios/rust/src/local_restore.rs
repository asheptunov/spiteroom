//! Fixed-path catalog replacement with a durable intent. Neither store may open until
//! the intent has completed. Fully prepared files are installed by rename.
//! Recovery verifies the digest of whichever name holds each prepared file.
use super::*;
use rpe_catalog::AssetId;

#[path = "local_remove.rs"]
mod removal;
pub use removal::remove;
#[cfg(test)]
use removal::remove_with;

const INTENT: &str = "CatalogRestore";
const PREPARING: &str = "CatalogRestorePreparing";
// The finalizing marker still requires checksum verification on every launch.
// COMPLETE is only an acknowledged transaction awaiting disposable cleanup.
const FINALIZING: &str = "CatalogRestoreFinalizing";
const COMPLETE: &str = "CatalogRestoreCompleted";
const TRANSACTION: &str = "transaction.json";
const MAX_TRANSACTION_BYTES: usize = 16 * 1024 * 1024;
pub fn replacement_pending(path: &Path) -> std::result::Result<bool, String> {
    let directory = root(path).map_err(|error| error.to_string())?;
    for name in [INTENT, FINALIZING] {
        if transaction_directory(&directory.join(name)).map_err(|error| error.to_string())? {
            return Ok(true);
        }
    }
    Ok(false)
}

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
    CompletionRenamed,
    AcknowledgementRenamed,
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
    replace_with(catalog, path, Replacement::Restore(selected), checkpoint)
}

#[derive(Clone, Copy)]
enum Replacement<'a> {
    Restore(&'a str),
    Remove(&'a [AssetId]),
}

fn replace_with(
    catalog: Catalog,
    path: &Path,
    replacement: Replacement<'_>,
    checkpoint: impl Fn(Boundary) -> Result<()>,
) -> Result<Backup> {
    let directory = root(path)?;
    if crate::local_rename::pending(path)? {
        return Err(invalid(
            "Finish the interrupted original rename before changing your catalog.",
        ));
    }
    if transaction_directory(&directory.join(INTENT))?
        || transaction_directory(&directory.join(FINALIZING))?
    {
        return Err(invalid("A catalog change is already pending."));
    }
    let (selected, removal_backup) = match replacement {
        Replacement::Restore(name) => (name.to_owned(), None),
        Replacement::Remove(_) => {
            let backup = create_before_removal(&catalog, path)?;
            (backup.name.clone(), Some(backup))
        }
    };
    if !valid_backup_name(&selected) {
        return Err(invalid("The catalog backup is unavailable."));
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
    if let Replacement::Restore(_) = replacement {
        crate::local_rename::repair_archived(directory, &database, &registry)?;
    }
    let resources = inventory(&staged.join(SNAPSHOT))?;
    merge_resources(
        directory,
        &staged.join(SNAPSHOT),
        &resources,
        false,
        &checkpoint,
    )?;
    if let Replacement::Remove(ids) = replacement {
        removal::remove_staged(&database, &registry, ids)?;
    }
    // All space for both complete stores is allocated before publishing the
    // intent. No live row or grant has changed if staging or backup fails.
    let rollback = match removal_backup {
        Some(backup) => backup,
        None => create(&catalog, path, true)?,
    };
    let transaction = Transaction {
        format: FORMAT,
        rollback: rollback.name.clone(),
        database_hash: digest(&database)?,
        registry_hash: digest(&registry)?,
        resources,
    };
    let record = serde_json::to_vec(&transaction)?;
    if record.len() > MAX_TRANSACTION_BYTES {
        return Err(invalid("The catalog change record is too large."));
    }
    write_new(&staged.join(TRANSACTION), &record)?;
    sync_directory(&staged)?;
    checkpoint(Boundary::Prepared)?;
    drop(catalog);
    // SQLite's last connection has closed. Refuse any remaining sidecars,
    // since their contents must never be applied to another catalog.
    reject_sidecars(&catalog_session::catalog_path(path))?;
    fs::rename(&staged, directory.join(INTENT))?;
    // After this point the worker must resolve a published change before
    // reporting failure or allowing the user to retry the selected rows.
    sync_directory(directory)
        .and_then(|()| resume_with(path, checkpoint).map(|_| ()))
        .map_err(|error| {
            Box::new(PublishedChange {
                cause: error,
                rollback: rollback.name.clone(),
            }) as Box<dyn std::error::Error + Send + Sync>
        })?;
    Ok(rollback)
}

#[derive(Debug)]
struct PublishedChange {
    cause: Box<dyn std::error::Error + Send + Sync>,
    rollback: String,
}

impl std::fmt::Display for PublishedChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.cause.fmt(f)
    }
}

impl std::error::Error for PublishedChange {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

/// Recover the result of this worker's failed operation. A known publication
/// can have reached the completed directory before the final sync failed.
pub fn resume_after_failure(
    path: &Path,
    error: &(dyn std::error::Error + 'static),
) -> Result<bool> {
    let expected = error
        .downcast_ref::<PublishedChange>()
        .map(|error| error.rollback.as_str());
    resume_internal(path, expected, |_| Ok(()))
}

/// Must run before loading either store at startup or after a worker returns.
/// A malformed or inaccessible intent is an error, leaving the library closed.
pub fn resume_restore(path: &Path) -> Result<bool> {
    resume_with(path, |_| Ok(()))
}

fn resume_with(path: &Path, checkpoint: impl Fn(Boundary) -> Result<()>) -> Result<bool> {
    resume_internal(path, None, checkpoint)
}

fn resume_internal(
    path: &Path,
    expected: Option<&str>,
    checkpoint: impl Fn(Boundary) -> Result<()>,
) -> Result<bool> {
    let directory = root(path)?;
    let intent = directory.join(INTENT);
    // Only the fixed, app-owned names are abandoned work. Never inspect or
    // delete an original, completed backup, or unrelated file during cleanup.
    let _ = remove_transient(&directory.join(PREPARING));
    let _ = remove_transient(&directory.join(BACKUP_PREPARING));
    if !transaction_directory(&intent)? {
        return finish_retired(path, directory, expected, &checkpoint);
    }
    if transaction_directory(&directory.join(FINALIZING))? {
        return Err(invalid(
            "Multiple unfinished catalog changes require recovery.",
        ));
    }
    let txn = read_transaction(&intent)?;
    verify_transaction_owner(&txn, expected)?;
    let rollback = directory.join(BACKUPS).join(&txn.rollback);
    let previous = read_record(&rollback)?;
    verify_backup(&rollback, &previous)?;
    let snapshot = intent.join(SNAPSHOT);
    require_directory(&snapshot)?;
    let database = snapshot.join(DATABASE);
    let registry = intent.join(REGISTRY);
    let target = catalog_session::catalog_path(path);
    reject_sidecars(&target)?;
    reject_sidecars(&database)?;
    check_format(prepared_or_installed(
        &database,
        &target,
        &txn.database_hash,
    )?)?;
    Registry::load(prepared_or_installed(&registry, path, &txn.registry_hash)?)?;
    if inventory(&snapshot)? != txn.resources {
        return Err(invalid(
            "The interrupted catalog change's editing resources failed verification.",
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
    // Retire the installation intent, retaining its verification record until
    // finalization itself is durable. No extra catalog copy is required.
    fs::rename(intent, directory.join(FINALIZING))?;
    checkpoint(Boundary::CompletionRenamed)?;
    finish_retired(path, directory, Some(&txn.rollback), &checkpoint)
}

fn read_transaction(directory: &Path) -> Result<Transaction> {
    let record = directory.join(TRANSACTION);
    require_file(&record)?;
    if fs::metadata(&record)?.len() > MAX_TRANSACTION_BYTES as u64 {
        return Err(invalid("The catalog change record is too large."));
    }
    let txn: Transaction = serde_json::from_reader(File::open(record)?)?;
    if txn.format != FORMAT || !valid_backup_name(&txn.rollback) {
        return Err(invalid(
            "The interrupted catalog change cannot be verified.",
        ));
    }
    Ok(txn)
}

fn transaction_directory(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
        Ok(_) => {
            require_directory(path)?;
            Ok(true)
        }
    }
}

fn verify_transaction_owner(txn: &Transaction, expected: Option<&str>) -> Result<()> {
    if expected.is_some_and(|name| name != txn.rollback) {
        return Err(invalid(
            "The recovery record belongs to another catalog change.",
        ));
    }
    Ok(())
}

fn finish_retired(
    path: &Path,
    directory: &Path,
    expected: Option<&str>,
    checkpoint: &impl Fn(Boundary) -> Result<()>,
) -> Result<bool> {
    let finalizing = directory.join(FINALIZING);
    let completed = directory.join(COMPLETE);
    if transaction_directory(&finalizing)? {
        // Verify on both worker recovery and startup. If either store is
        // damaged, keep the record and rollback backup for recovery, and do
        // not allow the caller to reopen or further modify the live stores.
        let txn = read_transaction(&finalizing)?;
        verify_transaction_owner(&txn, expected)?;
        let database = catalog_session::catalog_path(path);
        reject_sidecars(&database)?;
        verify(&database, &txn.database_hash)?;
        verify(path, &txn.registry_hash)?;
        sync_directory(directory)?;
        remove_transient(&completed)?;
        fs::rename(&finalizing, &completed)?;
        checkpoint(Boundary::AcknowledgementRenamed)?;
        sync_directory(directory)?;
        let _ = remove_transient(&completed);
        return Ok(true);
    }
    if transaction_directory(&completed)? {
        // Acknowledgement can outlive cleanup or its final directory sync.
        // A previous successful operation may have since received new edits.
        // Persist the acknowledged rename before opening either store again.
        if expected.is_some() {
            verify_transaction_owner(&read_transaction(&completed)?, expected)?;
        }
        sync_directory(directory)?;
        let _ = remove_transient(&completed);
        return Ok(expected.is_some());
    }
    if expected.is_some() {
        return Err(invalid(
            "The published catalog change's recovery record is missing.",
        ));
    }
    Ok(false)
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
    sync_directory(root(target)?)?;
    sync_directory(root(source)?)?;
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
                    "Close all catalog connections before changing the catalog.",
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
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
                Err(error) => return Err(error.into()),
                Ok(_) => require_directory(&path)?,
            }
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
        match fs::symlink_metadata(&destination) {
            Ok(_) => require_directory(&destination)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if publish {
                    fs::create_dir(&destination)?;
                }
            }
            Err(error) => return Err(error.into()),
        }
        for name in names {
            let hash = resource_hash(name, extension)?;
            let target = destination.join(name);
            match fs::symlink_metadata(&target) {
                Ok(_) => verify(&target, hash)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if publish {
                        // The verified resource is immutable and already durable in
                        // the staged snapshot on this filesystem. A collision never
                        // overwrites data, and no additional byte copy is needed.
                        fs::hard_link(snapshot.join(folder).join(name), &target)?;
                        checkpoint(Boundary::ResourceLinked)?;
                    }
                }
                Err(error) => return Err(error.into()),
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
