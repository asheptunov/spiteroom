//! CLI end-to-end tests: black-box the `rpe` binary the same way a user (or the
//! GUI) drives the engine. These are the human-readable, runnable regression
//! surface — no RAW file required for the cases here (catalog/cull/query paths).
//! Decode-dependent CLI flows are covered once the fixture is fetched.

use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::tempdir;

/// `rpe --catalog <path> ...` against a throwaway catalog.
fn rpe(catalog: &Path) -> Command {
    let mut cmd = Command::cargo_bin("rpe").unwrap();
    cmd.arg("--catalog").arg(catalog);
    cmd
}

#[test]
fn stats_on_empty_catalog() {
    let dir = tempdir().unwrap();
    let cat = dir.path().join("t.rpedb");
    rpe(&cat)
        .arg("stats")
        .assert()
        .success()
        .stdout(predicate::str::contains("0 asset"));
}

#[test]
fn list_on_empty_catalog() {
    let dir = tempdir().unwrap();
    let cat = dir.path().join("t.rpedb");
    rpe(&cat)
        .arg("list")
        .assert()
        .success()
        .stdout(predicate::str::contains("no matching assets"));
}

#[test]
fn import_empty_dir_reports_zero() {
    let dir = tempdir().unwrap();
    let cat = dir.path().join("t.rpedb");
    let empty = dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    rpe(&cat)
        .arg("import")
        .arg(&empty)
        .assert()
        .success()
        .stdout(predicate::str::contains("imported 0"));
}

#[test]
fn info_missing_asset_fails() {
    let dir = tempdir().unwrap();
    let cat = dir.path().join("t.rpedb");
    rpe(&cat).args(["info", "999"]).assert().failure();
}

#[test]
fn groups_invalid_key_fails() {
    let dir = tempdir().unwrap();
    let cat = dir.path().join("t.rpedb");
    rpe(&cat)
        .args(["groups", "bogus"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid group key"));
}
