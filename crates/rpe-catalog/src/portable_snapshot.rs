//! Complete, separately named catalog backups. SQLite's
//! online backup includes committed WAL edits without upgrading the source.
//! Device grants, caches, recovery journals, and original files stay local.
//! Original path strings in the database are retained for catalog identity.
//! They confer no permission to read, move or delete a file on this device.
use crate::{backup, Catalog, CatalogError, Result};
use rusqlite::{backup::Backup, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[path = "portable_snapshot_resources.rs"]
mod resources;

const CATALOG: &str = "Library.rpedb";
const MANIFEST: &str = "snapshot.json";
const FORMAT: u32 = 1;
const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;

/// Completion record for an immutable transfer directory. Created only after
/// the database and all required editing resources have been written.
#[derive(Serialize, Deserialize)]
struct Manifest {
    format: u32,
    database_sha256: String,
    resources: resources::Inventory,
}

/// Write a snapshot to a new directory under a caller-selected location.
/// Existing directories, including incomplete transfers, are never replaced.
/// The returned database is a standalone SQLite file with no WAL sidecar.
/// Callers must finish pending edit gestures and hold native access to both
/// directories for the duration of the operation. The source is an open
/// catalog, never a path taken from a photo row. This is a backup operation,
/// independent of opening an authoritative portable catalog in place.
pub fn export(catalog: &Catalog, directory: &Path) -> Result<PathBuf> {
    let source = catalog.path().ok_or(CatalogError::NoBackupPath)?;
    fresh_directory(directory, |database| {
        {
            let mut destination = Connection::open(database)?;
            {
                let online = Backup::new(&catalog.conn, &mut destination)?;
                backup::copy_all(&online, None)?;
            }
            // The copied database header may have WAL journaling enabled.
            // Close it in DELETE mode so the published file is self-contained.
            destination.pragma_update(None, "journal_mode", "DELETE")?;
        }
        let db = validated_database(database)?;
        let inventory = resources::discover(source, &db)?;
        resources::transfer(source, database, &inventory)?;
        drop(db);
        let manifest = Manifest {
            format: FORMAT,
            database_sha256: crate::import::hash_file(database)?,
            resources: inventory,
        };
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(database)?
            .sync_all()?;
        let partial = directory.join("snapshot.partial");
        let bytes = serde_json::to_vec(&manifest)?;
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(invalid("The snapshot completion record is too large."));
        }
        write_new(&partial, &bytes)?;
        fs::rename(partial, directory.join(MANIFEST))?;
        Ok(())
    })
}

/// Import a completed export into a fresh local directory. Reads only the
/// source's fixed catalog and verified resource names. The incoming package
/// remains untouched. Both paths must be selected or app-owned, with native
/// grants held for the entire operation. The caller must still resolve original
/// files through its own grants and verify their hashes before any use. Neither
/// the manifest digest nor a stored absolute path grants authority to a file.
pub fn import(directory: &Path, destination: &Path) -> Result<PathBuf> {
    require_directory(directory)?;
    let manifest = read_manifest(directory)?;
    let source = directory.join(CATALOG);
    require_file(&source)?;
    reject_sidecars(&source)?;
    fresh_directory(destination, |database| {
        copy_new(&source, database)?;
        if crate::import::hash_file(database)? != manifest.database_sha256 {
            return Err(invalid(
                "The transferred catalog differs from its completed snapshot.",
            ));
        }
        let db = validated_database(database)?;
        resources::validate_references(&db, &manifest.resources)?;
        resources::transfer(&source, database, &manifest.resources)?;
        Ok(())
    })
}

fn read_manifest(directory: &Path) -> Result<Manifest> {
    let path = directory.join(MANIFEST);
    require_file(&path)?;
    // A malformed transfer cannot make the receiver allocate arbitrary memory.
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(invalid("The snapshot completion record is too large."));
    }
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    if manifest.format != FORMAT {
        return Err(invalid("Unsupported portable snapshot format."));
    }
    Ok(manifest)
}

fn validated_database(path: &Path) -> Result<Connection> {
    reject_sidecars(path)?;
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.pragma_update(None, "trusted_schema", false)?;
    let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > crate::MAX_READABLE_SCHEMA {
        return Err(CatalogError::SchemaTooNew(
            version,
            crate::MAX_READABLE_SCHEMA,
        ));
    }
    if version < crate::SCHEMA_VERSION {
        return Err(invalid(
            "Open this legacy catalog in a compatible desktop build before exporting it.",
        ));
    }
    let report = crate::integrity::check_deep(&db)?;
    if report
        .findings
        .iter()
        .any(|finding| finding.severity == crate::Severity::Error)
    {
        return Err(CatalogError::IntegrityFailed(report));
    }
    db.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get::<_, i64>(0))?;
    Ok(db)
}

fn fresh_directory(directory: &Path, write: impl FnOnce(&Path) -> Result<()>) -> Result<PathBuf> {
    fs::create_dir(directory)?;
    let database = directory.join(CATALOG);
    let completed = write(&database).and_then(|()| {
        sync_directory(directory)?;
        let parent = directory
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        sync_directory(parent)?;
        Ok(())
    });
    if let Err(error) = completed {
        // We own this newly created directory. No pre-existing user data is
        // ever removed. A failed cleanup leaves an incomplete transfer.
        let _ = fs::remove_file(directory.join(MANIFEST));
        let _ = fs::remove_dir_all(directory);
        return Err(error);
    }
    Ok(database)
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn reject_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        match fs::symlink_metadata(name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
            Ok(_) => {
                return Err(invalid(
                    "The snapshot contains SQLite sidecars. Export a fresh complete copy.",
                ))
            }
        }
    }
    Ok(())
}

fn require_directory(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(invalid("Choose a regular snapshot directory."));
    }
    Ok(())
}

fn require_file(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid("The snapshot resource must be a regular file."));
    }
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

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn invalid(message: impl Into<String>) -> CatalogError {
    io::Error::new(io::ErrorKind::InvalidData, message.into()).into()
}

#[cfg(test)]
#[path = "portable_snapshot_tests.rs"]
mod tests;
