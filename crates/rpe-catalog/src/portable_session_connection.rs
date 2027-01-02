//! Connection setup and storage-error classification for portable sessions.
use crate::{
    organization::locations::LocationResolver, Catalog, CatalogError, Result, MAX_READABLE_SCHEMA,
    SCHEMA_VERSION,
};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::{io, path::Path, sync::Arc, time::Duration};

pub(super) fn connect(
    path: &Path,
    resolver: &Arc<dyn LocationResolver>,
    main: bool,
) -> Result<Catalog> {
    // READ_WRITE without CREATE cannot silently replace a missing catalog.
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::from_secs(2))?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > MAX_READABLE_SCHEMA {
        return Err(CatalogError::SchemaTooNew(version, MAX_READABLE_SCHEMA));
    }
    if version < SCHEMA_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Open this older catalog in a compatible version before using it on a portable drive.",
        )
        .into());
    }
    if main {
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        if mode != "wal" {
            return Err(io::Error::other("The catalog drive cannot use SQLite WAL.").into());
        }
        let report = crate::integrity::check_quick(&conn)?;
        if !report.is_clean() {
            return Err(CatalogError::IntegrityFailed(report));
        }
        crate::schema::index_links(&conn)?;
    } else {
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        if mode != "wal" {
            return Err(io::Error::other(
                "The catalog journaling mode changed. Reopen the catalog.",
            )
            .into());
        }
    }
    crate::compatibility::attach(&conn, version)?;
    Ok(Catalog {
        conn,
        path: Some(path.to_owned()),
        resolver: Some(Arc::clone(resolver)),
    })
}

pub(super) fn contention(error: &CatalogError) -> bool {
    matches!(error, CatalogError::Db(rusqlite::Error::SqliteFailure(failure, _))
        if matches!(failure.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked))
}

pub(super) fn storage_fault(error: &CatalogError) -> bool {
    // A missing original, invalid setting, or ordinary contention must not
    // close the working catalog. Storage errors from SQLite require reopening.
    matches!(
        error,
        CatalogError::Db(rusqlite::Error::SqliteFailure(failure, _))
            if matches!(failure.code,
                ErrorCode::SystemIoFailure | ErrorCode::DiskFull | ErrorCode::CannotOpen |
                ErrorCode::ReadOnly | ErrorCode::PermissionDenied | ErrorCode::DatabaseCorrupt |
                ErrorCode::NotADatabase | ErrorCode::FileLockingProtocolFailed)
    ) || matches!(error, CatalogError::IntegrityFailed(_))
}
