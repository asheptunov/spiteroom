//! What a backup holds, read so a person can choose one before restoring it.
use crate::MAX_READABLE_SCHEMA;
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupSummary {
    Readable {
        photos: u64,
        format: i32,
    },
    /// Written by a newer build, which alone can count its photos.
    Newer,
    /// Not a catalog, damaged, or stopped partway through an upgrade.
    Unusable,
}

/// Looks at a backup without creating or changing any file. It reads the
/// format and counts photos; it does not run an integrity check.
pub fn summarize_backup(path: &Path) -> BackupSummary {
    read(path).unwrap_or(BackupSummary::Unusable)
}

fn read(path: &Path) -> rusqlite::Result<BackupSummary> {
    // `immutable` stops SQLite from taking locks or creating the `-shm` file
    // a write-ahead database otherwise needs, even to read.
    let db = Connection::open_with_flags(
        uri(path),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )?;
    let format: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if format > MAX_READABLE_SCHEMA {
        return Ok(BackupSummary::Newer);
    }
    // Releases before 0.6.0 could stop after upgrading format 3 and leave the
    // old number behind. No build can finish that upgrade (#543).
    let stuck: bool = db.query_row(
        "SELECT ?1 = 3 AND EXISTS(SELECT 1 FROM sqlite_master WHERE name='develop_versions')",
        [format],
        |r| r.get(0),
    )?;
    let photos: i64 = db.query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))?;
    Ok(if stuck {
        BackupSummary::Unusable
    } else {
        BackupSummary::Readable {
            photos: photos as u64,
            format,
        }
    })
}

fn uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let path = path
        .strip_prefix("//?/")
        .filter(|rest| !rest.starts_with("UNC/"))
        .unwrap_or(&path)
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    let root = if path.starts_with("//") {
        "file://"
    } else if path.starts_with('/') {
        "file:"
    } else {
        "file:///"
    };
    format!("{root}{path}?immutable=1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackupReason, Catalog};

    fn files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut all: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|p| (p.clone(), std::fs::read(p).unwrap()))
            .collect();
        all.sort();
        all
    }

    #[test]
    fn reading_a_backup_changes_nothing_and_flags_unusable_ones() {
        let dir = tempfile::tempdir().unwrap();
        // Characters that have their own meaning in a URI.
        let folder = dir.path().join("a #1 100%");
        std::fs::create_dir(&folder).unwrap();
        let catalog = Catalog::open(folder.join("catalog.rpedb")).unwrap();
        let backup = catalog.backup(BackupReason::Manual).unwrap().path;
        drop(catalog);
        let backups = backup.parent().unwrap();
        let before = files(backups);
        let format = crate::store::SCHEMA_VERSION;
        assert_eq!(
            summarize_backup(&backup),
            BackupSummary::Readable { photos: 0, format }
        );
        assert_eq!(files(backups), before);

        let set_format = |version: i32| {
            let mut bytes = std::fs::read(&backup).unwrap();
            bytes[60..64].copy_from_slice(&version.to_be_bytes());
            std::fs::write(&backup, bytes).unwrap();
        };
        set_format(3);
        assert_eq!(summarize_backup(&backup), BackupSummary::Unusable);
        set_format(999);
        assert_eq!(summarize_backup(&backup), BackupSummary::Newer);
        std::fs::write(&backup, "not a catalog").unwrap();
        assert_eq!(summarize_backup(&backup), BackupSummary::Unusable);
        assert_eq!(
            summarize_backup(&folder.join("missing.rpedb")),
            BackupSummary::Unusable
        );
        assert!(!folder.join("missing.rpedb").exists());
    }
}
