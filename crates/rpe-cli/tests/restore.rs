//! `rpe catalog restore` must not replace a catalog that is merely unreadable
//! to this build or to this process.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use rpe_catalog::{Catalog, MAX_READABLE_SCHEMA};
use rusqlite::Connection;
use tempfile::{tempdir, TempDir};

const NEWER: i32 = MAX_READABLE_SCHEMA + 1;

fn rpe(catalog: &Path) -> Command {
    let mut cmd = Command::cargo_bin("rpe").unwrap();
    cmd.arg("--catalog").arg(catalog);
    cmd
}

fn companion(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

fn catalog_with_backup() -> (TempDir, PathBuf) {
    let dir = tempdir().unwrap();
    let path = dir.path().join("t.rpedb");
    drop(Catalog::open(&path).unwrap());
    rpe(&path).args(["catalog", "backup"]).assert().success();
    (dir, path)
}

/// Every file beside the catalog, so a refusal can be shown to move nothing.
fn names(dir: &Path) -> Vec<OsString> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    names
}

fn assert_refuses_newer(path: &Path) {
    rpe(path)
        .args(["catalog", "restore"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("newer version").and(predicate::str::contains("--force")));
}

/// `--force` replaces it and keeps the newer database byte for byte.
fn assert_force_keeps_the_newer_file(dir: &Path, path: &Path) {
    let before = std::fs::read(path).unwrap();
    rpe(path)
        .args(["catalog", "restore", "--force"])
        .assert()
        .success()
        .stdout(predicate::str::contains("moved to"));
    let aside = names(dir)
        .into_iter()
        .find(|n| {
            let n = n.to_string_lossy();
            n.starts_with("t.corrupt-") && n.ends_with(".rpedb")
        })
        .expect("the replaced catalog is kept");
    assert_eq!(std::fs::read(dir.join(aside)).unwrap(), before);
    rpe(path).args(["catalog", "check"]).assert().success();
}

#[test]
fn restore_refuses_a_newer_catalog_without_force() {
    let (dir, path) = catalog_with_backup();
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", NEWER)
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    let listing = names(dir.path());

    assert_refuses_newer(&path);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(names(dir.path()), listing);

    assert_force_keeps_the_newer_file(dir.path(), &path);
}

#[test]
fn restore_leaves_a_newer_catalogs_write_ahead_log_alone() {
    let (dir, path) = catalog_with_backup();
    // Copy the files while the writer is still connected, as a killed app
    // leaves them: the newer version number is only in the log.
    let writer_dir = tempdir().unwrap();
    let source = writer_dir.path().join("t.rpedb");
    std::fs::copy(&path, &source).unwrap();
    let writer = Connection::open(&source).unwrap();
    writer
        .execute_batch(&format!(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; PRAGMA user_version={NEWER};"
        ))
        .unwrap();
    for suffix in ["", "-wal", "-shm"] {
        std::fs::copy(companion(&source, suffix), companion(&path, suffix)).unwrap();
    }
    drop(writer);
    let database = std::fs::read(&path).unwrap();
    let log = std::fs::read(companion(&path, "-wal")).unwrap();
    assert!(!log.is_empty());
    let listing = names(dir.path());

    assert_refuses_newer(&path);
    assert_eq!(std::fs::read(&path).unwrap(), database);
    assert_eq!(std::fs::read(companion(&path, "-wal")).unwrap(), log);
    assert_eq!(names(dir.path()), listing);
}

#[test]
fn restore_does_not_call_a_locked_catalog_corrupt() {
    let (dir, path) = catalog_with_backup();
    let holder = Connection::open(&path).unwrap();
    holder
        .execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
        .unwrap();
    let listing = names(dir.path());

    rpe(&path)
        .args(["catalog", "restore"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("may not be damaged").and(predicate::str::contains("locked")),
        );
    assert_eq!(names(dir.path()), listing);
}
