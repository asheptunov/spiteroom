//! Whether an existing catalog may be replaced by a backup without being
//! forced. Only a catalog that looks damaged may be.

use std::path::Path;

use rusqlite::ErrorCode;

use crate::{Catalog, CatalogError};

/// Why the catalog must stay in place unless the user forces the restore.
#[derive(Debug)]
pub enum RestoreBlocker {
    /// It opens, so there is nothing to recover.
    Healthy,
    /// A newer version saved it. A backup would lose the later work.
    Newer { found: i32, supported: i32 },
    /// It could not be opened for a reason that says nothing about damage,
    /// such as another process holding it or a denied permission.
    Unavailable(CatalogError),
}

/// `None` when there is no catalog at `path` or it looks damaged. A catalog
/// from a newer version is refused before any of its files are written.
pub fn restore_blocker(path: &Path) -> Option<RestoreBlocker> {
    if !path.exists() {
        return None;
    }
    // The connection closes here: Windows cannot move an open file.
    match Catalog::open(path) {
        Ok(_) => Some(RestoreBlocker::Healthy),
        Err(error) => classify(error),
    }
}

fn classify(error: CatalogError) -> Option<RestoreBlocker> {
    let unavailable = match &error {
        CatalogError::SchemaTooNew(found, supported) => {
            return Some(RestoreBlocker::Newer {
                found: *found,
                supported: *supported,
            })
        }
        CatalogError::Db(db) => matches!(
            db.sqlite_error_code(),
            Some(
                ErrorCode::DatabaseBusy
                    | ErrorCode::DatabaseLocked
                    | ErrorCode::PermissionDenied
                    | ErrorCode::AuthorizationForStatementDenied
                    | ErrorCode::CannotOpen
                    | ErrorCode::ReadOnly
                    | ErrorCode::SystemIoFailure
                    | ErrorCode::DiskFull
                    | ErrorCode::OutOfMemory
            )
        ),
        // Opening an older catalog writes a backup before upgrading it.
        CatalogError::Io(_) => true,
        _ => false,
    };
    unavailable.then_some(RestoreBlocker::Unavailable(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::ffi;

    fn sqlite(code: i32) -> CatalogError {
        rusqlite::Error::SqliteFailure(ffi::Error::new(code), None).into()
    }

    #[test]
    fn only_errors_that_suggest_damage_allow_a_restore() {
        for code in [
            ffi::SQLITE_BUSY,
            ffi::SQLITE_LOCKED,
            ffi::SQLITE_PERM,
            ffi::SQLITE_CANTOPEN,
            ffi::SQLITE_READONLY,
            ffi::SQLITE_IOERR,
            ffi::SQLITE_FULL,
        ] {
            let blocker = classify(sqlite(code));
            assert!(
                matches!(blocker, Some(RestoreBlocker::Unavailable(_))),
                "{code}: {blocker:?}"
            );
        }
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(classify(denied.into()).is_some());
        for code in [ffi::SQLITE_CORRUPT, ffi::SQLITE_NOTADB, ffi::SQLITE_ERROR] {
            assert!(classify(sqlite(code)).is_none(), "{code}");
        }
    }
}
