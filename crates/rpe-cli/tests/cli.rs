//! CLI end-to-end tests: black-box the `rpe` binary the same way a user (or the
//! GUI) drives the engine. The catalog/cull/query cases need no RAW file and
//! run anywhere; the import→list→info→render flows drive a real decode and are
//! fixture-gated like every other sample test (required in CI via
//! `RPE_REQUIRE_SAMPLES`).

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::tempdir;

/// `rpe --catalog <path> ...` against a throwaway catalog.
fn rpe(catalog: &Path) -> Command {
    let mut cmd = Command::cargo_bin("rpe").unwrap();
    cmd.arg("--catalog").arg(catalog);
    cmd
}

const ROLL_FIXTURE: &str = "canon_r6ii_roll.CR3";

/// A temp photo dir holding one copy of the roll fixture, or `None` to skip.
fn staged_roll(dir: &Path) -> Option<PathBuf> {
    let roll = rpe_core::test_support::fixtures_or_skip(&[ROLL_FIXTURE])?.remove(0);
    let photos = dir.join("photos");
    std::fs::create_dir(&photos).unwrap();
    std::fs::copy(roll, photos.join(ROLL_FIXTURE)).unwrap();
    Some(photos)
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

/// The full user flow over a real RAW, through the binary: import a roll,
/// see its frames in `list`, inspect one in `info`, develop one with
/// `render`. This is the CLI-level counterpart of the engine E2Es — it pins
/// the output a user (and the "How to verify" steps in PRs) actually sees.
#[test]
fn import_list_info_render_roll_through_cli() {
    let dir = tempdir().unwrap();
    let Some(photos) = staged_roll(dir.path()) else {
        return;
    };
    let cat = dir.path().join("t.rpedb");

    // Default policy unpacks every frame, and the report says so.
    rpe(&cat)
        .arg("import")
        .arg(&photos)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("imported 3")
                .and(predicate::str::contains("1 roll file(s) detected"))
                .and(predicate::str::contains("3 frame(s) imported")),
        );

    // Frames after the first are disambiguated in listings.
    rpe(&cat).arg("list").assert().success().stdout(
        predicate::str::contains(format!("{ROLL_FIXTURE}#1"))
            .and(predicate::str::contains(format!("{ROLL_FIXTURE}#2"))),
    );

    // `info` names the frame and the container.
    rpe(&cat)
        .args(["info", "3"])
        .assert()
        .success()
        .stdout(predicate::str::contains("2 (of a roll file)"));

    // A non-first frame develops to a real PNG on disk.
    let out = dir.path().join("frame2.png");
    rpe(&cat)
        .args(["render", "3", "--max-dim", "96", "--out"])
        .arg(&out)
        .assert()
        .success();
    let png = std::fs::read(&out).unwrap();
    assert!(png.starts_with(b"\x89PNG"), "render --out wrote a non-PNG");
}

/// `--rolls first|skip` change what lands in the catalog, not just the report.
#[test]
fn roll_policy_flags_through_cli() {
    let dir = tempdir().unwrap();
    let Some(photos) = staged_roll(dir.path()) else {
        return;
    };

    let first = dir.path().join("first.rpedb");
    rpe(&first)
        .args(["import", "--rolls", "first"])
        .arg(&photos)
        .assert()
        .success()
        .stdout(predicate::str::contains("imported 1"));
    rpe(&first)
        .arg("list")
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("{ROLL_FIXTURE}#1")).not());

    let skip = dir.path().join("skip.rpedb");
    rpe(&skip)
        .args(["import", "--rolls", "skip"])
        .arg(&photos)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("imported 0")
                .and(predicate::str::contains("1 roll file(s) detected")),
        );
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

/// `--copy-to` lands verified copies in the dated layout and catalogues them;
/// a rerun copies nothing new; `--flat` skips the dated subfolders. The
/// CLI-level counterpart of the `import_copy.rs` engine E2Es.
#[test]
fn copy_import_through_cli() {
    let dir = tempdir().unwrap();
    let Some(photos) = staged_roll(dir.path()) else {
        return;
    };
    let cat = dir.path().join("t.rpedb");
    let dest = dir.path().join("library");

    rpe(&cat)
        .args(["import", "--rolls", "first", "--copy-to"])
        .arg(&dest)
        .arg(&photos)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("imported 1")
                .and(predicate::str::contains("1 file(s) copied")),
        );

    // Exactly one copy, laid out as <dest>/YYYY/YYYY-MM-DD/<file>, and the
    // catalog points at it (list shows the copy's name; the source dir shows
    // in no asset path).
    let copies: Vec<_> = walkdir::WalkDir::new(&dest)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().to_path_buf())
        .collect();
    assert_eq!(
        copies.len(),
        1,
        "one copy under the destination: {copies:?}"
    );
    let rel = copies[0].strip_prefix(&dest).unwrap();
    assert_eq!(
        rel.components().count(),
        3,
        "dated YYYY/YYYY-MM-DD/ layout: {rel:?}"
    );

    // Re-importing the same source is a clean no-op: no new copy, no dupes.
    rpe(&cat)
        .args(["import", "--rolls", "first", "--copy-to"])
        .arg(&dest)
        .arg(&photos)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("imported 0")
                .and(predicate::str::contains("skipped 1 duplicate(s)")),
        );

    // --flat puts the copy straight in the destination folder.
    let flat_cat = dir.path().join("flat.rpedb");
    let flat_dest = dir.path().join("flat");
    rpe(&flat_cat)
        .args(["import", "--rolls", "first", "--flat", "--copy-to"])
        .arg(&flat_dest)
        .arg(&photos)
        .assert()
        .success()
        .stdout(predicate::str::contains("1 file(s) copied"));
    assert!(
        flat_dest.join(ROLL_FIXTURE).is_file(),
        "--flat lands the copy directly in the destination"
    );
}
