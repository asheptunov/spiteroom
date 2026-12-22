//! Catalog lifecycle operations for callers that must not create missing files.
use crate::{Catalog, CatalogError, OpenReport, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::path::Path;

pub fn open_existing(path: &Path) -> Result<(Catalog, OpenReport)> {
    open_scheduled(path, Some(chrono::Duration::days(1)))
}
/// Only the periodic backup is configurable. Migration snapshots and quick checks always run.
pub fn open_scheduled(
    path: &Path,
    interval: Option<chrono::Duration>,
) -> Result<(Catalog, OpenReport)> {
    validate(path)?;
    // Opening without CREATE closes the missing-file race before schema setup.
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let catalog = Catalog {
        conn,
        path: Some(path.to_path_buf()),
    };
    let report = catalog.init_with_schedule(interval)?;
    // Opening a destination must not turn malformed photo rows into an empty
    // Library when the GUI builds its snapshot.
    catalog.all_assets()?;
    catalog.hidden_assets()?;
    Ok((catalog, report))
}

/// Open the same catalog again, for a worker thread. The schema is already
/// current, so nothing is migrated or backed up. `None` for an in-memory
/// catalog, which only its own connection can see.
pub fn connect_again(catalog: &Catalog) -> Result<Option<Catalog>> {
    let Some(path) = catalog.path() else {
        return Ok(None);
    };
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(Some(Catalog {
        conn,
        path: Some(path.to_path_buf()),
    }))
}

pub fn create_catalog(path: &Path) -> Result<(Catalog, OpenReport)> {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    drop(file);
    Catalog::open_with_report(path)
}

/// Read-only validation: never creates, migrates or backs up the source.
pub fn validate(path: &Path) -> Result<()> {
    crate::compatibility::refuse_newer(path)?;
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let report = crate::integrity::check_quick(&conn)?;
    if !report.is_clean() {
        return Err(CatalogError::IntegrityFailed(report));
    }
    // A random empty SQLite file is not an existing catalog.
    conn.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get::<_, i64>(0))?;
    Ok(())
}

/// Opaque GUI state travels with the database and is included in its backups.
/// This optional table is deliberately independent of the photo schema.
pub fn save_library_state(catalog: &Catalog, json: &str) -> Result<()> {
    catalog.conn.execute_batch("CREATE TABLE IF NOT EXISTS gui_library_state (id INTEGER PRIMARY KEY CHECK(id=1), json TEXT NOT NULL)")?;
    catalog.conn.execute("INSERT INTO gui_library_state VALUES(1, ?1) ON CONFLICT(id) DO UPDATE SET json=excluded.json", [json])?;
    Ok(())
}

pub fn load_library_state(catalog: &Catalog) -> Result<Option<String>> {
    let exists: bool = catalog.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='gui_library_state')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(None);
    }
    Ok(catalog
        .conn
        .query_row("SELECT json FROM gui_library_state WHERE id=1", [], |r| {
            r.get(0)
        })
        .optional()?)
}

#[test]
fn scheduled_open_respects_explicit_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("schedule.rpedb");
    drop(create_catalog(&path).unwrap());
    assert!(open_scheduled(&path, None)
        .unwrap()
        .1
        .scheduled_backup
        .is_none());
    assert!(open_scheduled(&path, Some(chrono::Duration::days(7)))
        .unwrap()
        .1
        .scheduled_backup
        .is_none());
    assert!(open_scheduled(&path, Some(chrono::Duration::zero()))
        .unwrap()
        .1
        .scheduled_backup
        .is_some());
}
