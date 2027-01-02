//! Private, device-local catalog snapshots. Files grants are captured only in
//! Application Support; the shared portable SQLite package carries no grants.
use crate::{card_copy, catalog_session, file_registry::Registry};
use rpe_catalog::{
    compatibility::SHARED_WRITE_SCHEMA, import::hash_file, portable_snapshot, Catalog,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

#[path = "local_restore.rs"]
mod restore;
pub use restore::{remove, replacement_pending, restore, resume_after_failure, resume_restore};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
const BACKUPS: &str = "CatalogBackups";
const BACKUP_PREPARING: &str = "CatalogBackupPreparing";
const RECORD: &str = "local-backup.json";
const REGISTRY: &str = "registry.json";
const SNAPSHOT: &str = "catalog";
const DATABASE: &str = "Library.rpedb";
const FORMAT: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Backup {
    format: u32,
    pub name: String,
    pub created: i64,
    pub photos: i64,
    #[serde(default)]
    pub missing_sources: usize,
    pub before_restore: bool,
    #[serde(default)]
    pub before_removal: bool,
    snapshot_hash: String,
    database_hash: String,
    registry_hash: String,
}

fn invalid(message: &str) -> Box<dyn std::error::Error + Send + Sync> {
    io::Error::new(io::ErrorKind::InvalidData, message).into()
}

fn root(path: &Path) -> Result<&Path> {
    path.parent()
        .ok_or_else(|| invalid("Photo library storage is unavailable."))
}

fn check_catalog(catalog: &Catalog, registry: &Registry, path: &Path) -> Result<usize> {
    let database = catalog
        .path()
        .ok_or_else(|| invalid("Photo library storage is unavailable."))?;
    if database != catalog_session::catalog_path(path) {
        return Err(invalid("Choose the local photo library."));
    }
    require_file(database)?;
    check_format(database)?;
    if crate::local_rename::pending(path)? {
        return Err(invalid(
            "Finish the interrupted original rename before backing up your catalog.",
        ));
    }
    let hashes = catalog.hash_index()?;
    if !hashes.is_empty() && !path.exists() {
        return Err(invalid("Photo source access is missing. Reconnect your library photos before backing up or restoring."));
    }
    if registry.has_unmatched_hashes(&hashes) {
        return Err(invalid("Some selected photos haven't been imported. Reconnect these photos in the library before backing up or restoring."));
    }
    if card_copy::has_pending_published(root(path)?).map_err(|error| error.to_string())? {
        return Err(invalid(
            "Finish or retry interrupted imports before backing up or restoring your catalog.",
        ));
    }
    // A recovery candidate belongs to the old database inode. Never capture
    // or replace a catalog while its pending edit awaits a decision.
    match fs::symlink_metadata(crate::pending_journal::path(database)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
        Ok(_) => return Err(invalid("Resolve the pending edit recovery before backing up or restoring your catalog. Reopen Spiteroom if the recovery file could not be removed.")),
    }
    Ok(hashes
        .keys()
        .filter(|hash| registry.candidates(hash).is_empty())
        .count())
}

fn check_format(path: &Path) -> Result<i64> {
    let info = rpe_catalog::peek(path)?;
    if !(rpe_catalog::SCHEMA_VERSION..=SHARED_WRITE_SCHEMA).contains(&info.schema_version) {
        return Err(invalid(
            "This catalog format is unavailable in the current iPad release.",
        ));
    }
    info.asset_count
        .ok_or_else(|| invalid("The catalog's photos could not be counted."))
}

/// Take an online snapshot through a worker connection while the primary
/// catalog stays open. The Gallery has suspended writes and source changes.
pub fn create_online(registry_path: &Path) -> Result<Backup> {
    let catalog = rpe_catalog::management::connect(&catalog_session::catalog_path(registry_path))?;
    create(&catalog, registry_path, false)
}

pub fn create(catalog: &Catalog, registry_path: &Path, before_restore: bool) -> Result<Backup> {
    create_with_reason(catalog, registry_path, before_restore, false)
}

fn create_before_removal(catalog: &Catalog, registry_path: &Path) -> Result<Backup> {
    create_with_reason(catalog, registry_path, false, true)
}

fn create_with_reason(
    catalog: &Catalog,
    registry_path: &Path,
    before_restore: bool,
    before_removal: bool,
) -> Result<Backup> {
    match fs::symlink_metadata(registry_path) {
        Ok(_) => require_file(registry_path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    let registry = Registry::load(registry_path)?;
    let missing_sources = check_catalog(catalog, &registry, registry_path)?;
    let parent = root(registry_path)?.join(BACKUPS);
    fs::create_dir_all(&parent)?;
    require_directory(&parent)?;
    let preparing = root(registry_path)?.join(BACKUP_PREPARING);
    remove_transient(&preparing)?;
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&preparing)?;
    let directory = tempfile::Builder::new()
        .prefix("backup-")
        .tempdir_in(&preparing)?;
    let dir = directory.path();
    let database = portable_snapshot::export(catalog, &dir.join(SNAPSHOT))?;
    let registry_file = dir.join(REGISTRY);
    write_new(&registry_file, &serde_json::to_vec(&registry)?)?;
    let backup = Backup {
        format: FORMAT,
        name: dir.file_name().unwrap().to_str().unwrap().to_owned(),
        created: chrono::Local::now().timestamp_millis(),
        photos: check_format(&database)?,
        missing_sources,
        before_restore,
        before_removal,
        snapshot_hash: digest(&dir.join(SNAPSHOT).join("snapshot.json"))?,
        database_hash: digest(&database)?,
        registry_hash: digest(&registry_file)?,
    };
    let partial = dir.join("local-backup.partial");
    write_new(&partial, &serde_json::to_vec(&backup)?)?;
    fs::rename(partial, dir.join(RECORD))?;
    sync_directory(dir)?;
    let completed = parent.join(&backup.name);
    match fs::symlink_metadata(&completed) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
        Ok(_) => return Err(invalid("A backup with this storage name already exists.")),
    }
    fs::rename(dir, &completed)?;
    sync_directory(&preparing)?;
    sync_directory(&parent)?;
    sync_directory(root(registry_path)?)?;
    let _ = remove_transient(&preparing);
    Ok(backup)
}

pub fn list(path: &Path) -> Result<Vec<Backup>> {
    let parent = root(path)?.join(BACKUPS);
    let entries = match fs::read_dir(&parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    require_directory(&parent)?;
    let mut output = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if let Ok(backup) = read_record(&entry.path()) {
            output.push(backup);
        }
    }
    output.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.name.cmp(&a.name)));
    Ok(output)
}

fn read_record(directory: &Path) -> Result<Backup> {
    require_directory(directory)?;
    let record = directory.join(RECORD);
    require_file(&record)?;
    if fs::metadata(&record)?.len() > 64 * 1024 {
        return Err(invalid("The local backup record is too large."));
    }
    let backup: Backup = serde_json::from_reader(File::open(record)?)?;
    if backup.format != FORMAT
        || directory.file_name().and_then(|name| name.to_str()) != Some(&backup.name)
        || !valid_backup_name(&backup.name)
    {
        return Err(invalid("The local backup is incomplete or unsupported."));
    }
    Ok(backup)
}

fn valid_backup_name(name: &str) -> bool {
    name.strip_prefix("backup-").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

fn verify(path: &Path, expected: &str) -> Result<()> {
    if digest(path)? != expected {
        return Err(invalid("The local backup failed its integrity check."));
    }
    Ok(())
}

fn digest(path: &Path) -> Result<String> {
    require_file(path)?;
    Ok(hash_file(path)?)
}

fn require_file(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid("Expected a regular backup file."));
    }
    Ok(())
}

fn require_directory(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(invalid("Expected a regular backup folder."));
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn sync_directory(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}

/// Only called for fixed, app-owned transient directory names, never a
/// published backup or an original. Symlinks are not eligible for cleanup.
fn remove_transient(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(path)?;
            Ok(())
        }
        Ok(_) => Err(invalid("Expected an app-owned catalog staging folder.")),
    }
}
