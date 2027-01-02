use super::*;
use crate::{
    organization::locations::{Access, Location, Unavailable, UnavailableKind},
    Flag, NewAsset, MAX_READABLE_SCHEMA, SCHEMA_VERSION,
};
use rusqlite::Connection;
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

struct Offline;
impl LocationResolver for Offline {
    fn access(&self, _: &Location) -> Vec<Access> {
        vec![Err(Unavailable::new(
            UnavailableKind::Offline,
            "originals disconnected",
        ))]
    }
    fn enumerate(&self, _: &Location, _: bool) -> std::result::Result<Vec<Location>, Unavailable> {
        Err(Unavailable::new(
            UnavailableKind::Offline,
            "originals disconnected",
        ))
    }
}

fn resolver() -> Arc<dyn LocationResolver> {
    Arc::new(Offline)
}

fn seed(path: &Path) -> i64 {
    let catalog = Catalog::open(path).unwrap();
    catalog
        .insert_asset(&NewAsset {
            path: PathBuf::from("offline-originals/photo.dng"),
            filename: "photo.dng".into(),
            content_hash: "ab".repeat(32),
            file_size: 1000,
            captured_at: None,
            metadata: serde_json::from_value(serde_json::json!({
                "make":"Test","model":"Camera","orientation":"Normal","width":16,"height":16,
                "cfa_pattern":"RGGB","bits_per_sample":12,"white_level":4095,
                "black_levels":[0,0,0,0],"wb_coeffs":[1,1,1,1]
            }))
            .unwrap(),
            develop: rpe_core::DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap()
}

struct Grant(Arc<AtomicUsize>);
impl Drop for Grant {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn one_session_drains_all_workers_and_releases_grant_only_when_ready() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    let id = seed(&path);
    let released = Arc::new(AtomicUsize::new(0));
    let mut session =
        PortableSession::open(&path, None, Grant(released.clone()), resolver()).unwrap();
    assert!(PortableSession::open(&path, None, (), resolver()).is_err());
    let identity = session.identity().to_owned();
    // Originals being offline is not a failure of the catalog drive.
    assert!(matches!(
        session.with_catalog(|catalog| catalog.resolve_original(id)),
        Err(CatalogError::Location(_))
    ));
    session
        .with_catalog(|catalog| {
            let synchronous: i32 = catalog
                .conn
                .query_row("PRAGMA synchronous", [], |row| row.get(0))?;
            assert_eq!(synchronous, 2);
            catalog.set_rating(id, 4)
        })
        .unwrap();
    let permit = session.worker().unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (finish_tx, finish_rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        permit
            .run(|catalog| {
                let synchronous: i32 = catalog
                    .conn
                    .query_row("PRAGMA synchronous", [], |row| row.get(0))?;
                assert_eq!(synchronous, 2);
                started_tx.send(()).unwrap();
                finish_rx.recv().unwrap();
                catalog.set_flag(id, Flag::Pick)
            })
            .unwrap();
    });
    started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(session.close().unwrap(), CloseStatus::DrainingWorkers(1));
    assert_eq!(released.load(Ordering::SeqCst), 0);
    assert!(session.worker().is_err());
    assert!(session.with_catalog(|c| c.count()).is_err());
    finish_tx.send(()).unwrap();
    thread.join().unwrap();
    assert_eq!(session.close().unwrap(), CloseStatus::Ready);
    assert_eq!(released.load(Ordering::SeqCst), 1);
    assert!(!dir.path().join("Library.rpedb-wal").exists());
    assert!(!dir.path().join("Library.rpedb-shm").exists());
    let mut reopened = PortableSession::open(&path, Some(&identity), (), resolver()).unwrap();
    reopened
        .with_catalog(|catalog| {
            let asset = catalog.get(id)?.unwrap();
            assert_eq!(asset.cull.rating, 4);
            assert_eq!(asset.cull.flag, Flag::Pick);
            Ok(())
        })
        .unwrap();
    assert_eq!(reopened.close().unwrap(), CloseStatus::Ready);
}

#[test]
fn wrong_drive_or_lost_grant_freezes_operations_and_requires_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("mount-a");
    let second = dir.path().join("mount-b");
    fs::create_dir(&first).unwrap();
    let path = first.join("Library.rpedb");
    let id = seed(&path);
    let mut session = PortableSession::open(&path, None, (), resolver()).unwrap();
    let identity = session.identity().to_owned();
    let marker = first.join("Library.rpedb.portable-id");
    fs::write(&marker, "00".repeat(16)).unwrap();
    assert!(session
        .with_catalog(|catalog| catalog.set_rating(id, 5))
        .is_err());
    fs::write(&marker, &identity).unwrap();
    // Restoring the original token cannot revive a stale connection.
    assert!(session
        .with_catalog(|catalog| catalog.set_rating(id, 3))
        .is_err());
    assert!(session.close().is_err());
    drop(session);
    fs::rename(&first, &second).unwrap();
    let path = second.join("Library.rpedb");
    assert!(PortableSession::open(&path, Some(&"00".repeat(16)), (), resolver()).is_err());
    let mut reopened = PortableSession::open(&path, Some(&identity), (), resolver()).unwrap();
    assert_eq!(
        reopened
            .with_catalog(|catalog| Ok(catalog.get(id)?.unwrap().cull.rating))
            .unwrap(),
        0
    );
    reopened.invalidate();
    assert!(reopened.with_catalog(|catalog| catalog.count()).is_err());
    assert!(reopened.close().is_err());
}

#[test]
fn refuses_incompatible_catalogs_without_upgrading_or_automatic_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    seed(&path);
    let conn = Connection::open(&path).unwrap();
    for schema in [SCHEMA_VERSION - 1, MAX_READABLE_SCHEMA + 1] {
        conn.pragma_update(None, "user_version", schema).unwrap();
        assert!(PortableSession::open(&path, None, (), resolver()).is_err());
        let unchanged: i32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(unchanged, schema);
    }
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)
        .unwrap();
    drop(conn);
    let journal = crate::rename::journal_dir(&path);
    fs::create_dir(&journal).unwrap();
    let record = journal.join("unfinished.json");
    fs::write(&record, b"untrusted originating-device record").unwrap();
    assert!(PortableSession::open(&path, None, (), resolver()).is_err());
    assert_eq!(
        fs::read(record).unwrap(),
        b"untrusted originating-device record"
    );
    assert!(!dir.path().join("Library.rpedb.portable-id").exists());
}

#[test]
fn sqlite_storage_error_freezes_but_original_error_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    let id = seed(&path);
    let mut session = PortableSession::open(&path, None, (), resolver()).unwrap();
    assert!(session.with_catalog(|c| c.resolve_original(id)).is_err());
    session.with_catalog(|c| c.set_rating(id, 2)).unwrap();
    let _: Result<()> = session.with_catalog(|_| {
        Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
            None,
        )
        .into())
    });
    assert!(session.worker().is_err());
    assert!(session.with_catalog(|c| c.set_rating(id, 3)).is_err());
    assert!(session.close().is_err());
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_sqlite_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    seed(&path);
    let unrelated = dir.path().join("keep");
    fs::write(&unrelated, b"user data").unwrap();
    std::os::unix::fs::symlink(&unrelated, dir.path().join("Library.rpedb-wal")).unwrap();
    assert!(PortableSession::open(&path, None, (), resolver()).is_err());
    assert_eq!(fs::read(unrelated).unwrap(), b"user data");
}

#[test]
fn interrupted_process_wal_is_recovered_with_a_new_session() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    let id = seed(&path);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "portable_session::tests::interrupted_child",
            "--nocapture",
        ])
        .env("RPE_TEST_PORTABLE_CATALOG", &path)
        .env("RPE_TEST_PORTABLE_ASSET", id.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let ready = BufReader::new(stdout)
            .lines()
            .any(|line| line.unwrap().contains("portable edit committed"));
        ready_tx.send(ready).unwrap();
    });
    let ready = ready_rx.recv_timeout(Duration::from_secs(15)) == Ok(true);
    if child.try_wait().unwrap().is_none() {
        child.kill().unwrap();
    }
    assert!(!child.wait().unwrap().success());
    reader.join().unwrap();
    assert!(ready);
    let wal = dir.path().join("Library.rpedb-wal");
    assert!(fs::metadata(&wal).unwrap().len() > 0);
    let identity = fs::read_to_string(dir.path().join("Library.rpedb.portable-id")).unwrap();
    let mut reopened = PortableSession::open(&path, Some(&identity), (), resolver()).unwrap();
    assert_eq!(
        reopened
            .with_catalog(|catalog| Ok(catalog.get(id)?.unwrap().cull.rating))
            .unwrap(),
        5
    );
    assert_eq!(reopened.close().unwrap(), CloseStatus::Ready);
    assert!(!wal.exists());
}

#[test]
fn interrupted_child() {
    let Some(path) = std::env::var_os("RPE_TEST_PORTABLE_CATALOG") else {
        return;
    };
    let id: i64 = std::env::var("RPE_TEST_PORTABLE_ASSET")
        .unwrap()
        .parse()
        .unwrap();
    let mut session = PortableSession::open(Path::new(&path), None, (), resolver()).unwrap();
    session
        .with_catalog(|catalog| {
            catalog.conn.pragma_update(None, "wal_autocheckpoint", 0)?;
            catalog.set_rating(id, 5)
        })
        .unwrap();
    println!("portable edit committed");
    let mut byte = String::new();
    std::io::stdin().read_line(&mut byte).unwrap();
}

#[test]
fn refuses_ready_while_another_sqlite_reader_keeps_sidecars_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    seed(&path);
    let mut session = PortableSession::open(&path, None, (), resolver()).unwrap();
    // Simulate a legacy connection outside the session. Its idle connection
    // can keep the WAL/shm open even after a successful checkpoint.
    let other = Connection::open(&path).unwrap();
    other
        .query_row("SELECT COUNT(*) FROM assets", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(session.close().unwrap(), CloseStatus::WaitingForConnections);
    assert!(PortableSession::open(&path, None, (), resolver()).is_err());
    drop(other);
    assert_eq!(session.close().unwrap(), CloseStatus::Ready);
}

#[cfg(unix)]
#[test]
fn detects_database_replacement_even_when_the_directory_identity_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    seed(&path);
    let mut session = PortableSession::open(&path, None, (), resolver()).unwrap();
    let old = dir.path().join("old.rpedb");
    fs::rename(&path, &old).unwrap();
    // Keep the old SQLite files together again before dropping the connection.
    // Use a plain replacement file only to exercise the identity guard.
    fs::copy(&old, &path).unwrap();
    assert!(session.with_catalog(|c| c.count()).is_err());
    fs::remove_file(&path).unwrap();
    fs::rename(old, &path).unwrap();
    assert!(session.with_catalog(|c| c.count()).is_err());
    assert!(session.close().is_err());
}

#[test]
fn dropping_session_does_not_release_grant_while_a_worker_permit_exists() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    seed(&path);
    let released = Arc::new(AtomicUsize::new(0));
    let session = PortableSession::open(&path, None, Grant(released.clone()), resolver()).unwrap();
    let worker = session.worker().unwrap();
    drop(session);
    assert_eq!(released.load(Ordering::SeqCst), 0);
    assert!(worker.read_resources(|_| Ok(())).is_err());
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[test]
fn a_successful_operation_cannot_return_a_result_after_invalidation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Library.rpedb");
    seed(&path);
    let session = PortableSession::open(&path, None, (), resolver()).unwrap();
    let permit = session.worker().unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (finish_tx, finish_rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        permit.read_resources(|_| {
            started_tx.send(()).unwrap();
            finish_rx.recv().unwrap();
            Ok(42)
        })
    });
    started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    session.invalidate();
    finish_tx.send(()).unwrap();
    assert!(thread.join().unwrap().is_err());
}
