use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::Boundary;
use crate::{list_backups, Catalog, CatalogError, SCHEMA_VERSION};

fn fixture(path: &Path, version: i32) {
    let sql =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/schema_v{version}.sql"));
    Connection::open(path)
        .unwrap()
        .execute_batch(&std::fs::read_to_string(sql).unwrap())
        .unwrap();
}

/// Opens `path` without upgrading it, then upgrades under `observe`.
fn upgrade(path: &Path, observe: &mut super::Observer<'_>) -> crate::Result<()> {
    let catalog = Catalog {
        conn: Connection::open(path)?,
        path: Some(path.to_path_buf()),
        resolver: None,
    };
    catalog.init_observed(None, observe).map(|_| ())
}

fn name(boundary: &Boundary<'_>) -> String {
    match boundary {
        Boundary::BackupDestination(_) => "destination".into(),
        Boundary::BackedUp => "backed up".into(),
        Boundary::Step(version) => format!("step {version}"),
        Boundary::CollectionsInstalled => "collections".into(),
        Boundary::Stamped => "stamped".into(),
    }
}

/// What a killed process would leave: the files as they are right now.
fn crash_image(path: &Path, into: &Path) -> PathBuf {
    std::fs::create_dir(into).unwrap();
    for suffix in ["", "-wal"] {
        let mut source = path.as_os_str().to_owned();
        source.push(suffix);
        let target = into.join(format!("catalog.rpedb{suffix}"));
        if Path::new(&source).exists() {
            std::fs::copy(source, target).unwrap();
        }
    }
    into.join("catalog.rpedb")
}

fn assert_recovers(path: &Path, context: &str) {
    let catalog = Catalog::open(path).unwrap_or_else(|e| panic!("{context}: retry failed: {e}"));
    assert_eq!(catalog.count().unwrap(), 2, "{context}");
    assert!(catalog.check_deep().unwrap().is_clean(), "{context}");
    let asset = catalog.get(1).unwrap().unwrap();
    assert_eq!(asset.cull.rating, 3, "{context}");
    assert_eq!(asset.cull.tags, ["trip"], "{context}");
    let version: i32 = catalog
        .conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION, "{context}");
}

#[test]
fn stopping_at_any_boundary_of_any_upgrade_allows_a_retry() {
    for from in 0..SCHEMA_VERSION {
        let mut boundaries = Vec::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.rpedb");
        fixture(&path, from);
        upgrade(&path, &mut |b| {
            boundaries.push(name(&b));
            Ok(())
        })
        .unwrap();
        assert_eq!(boundaries.len(), 4 + (7 - from) as usize, "from {from}");

        for stop in boundaries {
            let context = format!("from {from}, stopped at {stop}");
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("catalog.rpedb");
            fixture(&path, from);
            let image = dir.path().join("image");
            let mut killed = None;
            let result = upgrade(&path, &mut |b| {
                if name(&b) == stop {
                    killed = Some(crash_image(&path, &image));
                    return Err(CatalogError::NoBackupPath);
                }
                Ok(())
            });
            assert!(result.is_err(), "{context}");
            assert_recovers(&killed.unwrap(), &format!("{context} (killed)"));
            assert_recovers(&path, &context);
        }
    }
}

#[test]
fn a_new_catalog_interrupted_during_creation_opens_on_retry() {
    for stop in ["collections", "stamped"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("catalog.rpedb");
        let result = upgrade(&path, &mut |b| {
            if name(&b) == stop {
                return Err(CatalogError::NoBackupPath);
            }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(Catalog::open(&path).unwrap().count().unwrap(), 0, "{stop}");
    }
}

#[test]
fn a_full_disk_during_the_backup_leaves_no_backup_and_no_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("catalog.rpedb");
    fixture(&path, 7);

    let result = upgrade(&path, &mut |b| {
        if let Boundary::BackupDestination(copy) = b {
            // SQLite reports SQLITE_FULL, as it does when the disk fills.
            copy.execute_batch("PRAGMA max_page_count = 1")?;
        }
        Ok(())
    });

    assert!(
        matches!(&result, Err(CatalogError::Db(e))
            if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull)),
        "{result:?}"
    );
    let version: i32 = Connection::open(&path)
        .unwrap()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 7);
    assert_eq!(list_backups(&path).unwrap(), [], "no half-written backup");
    let left = std::fs::read_dir(dir.path().join("backups")).unwrap();
    assert_eq!(left.count(), 0, "nothing left in the backup folder");
    assert_recovers(&path, "after freeing space");
}
