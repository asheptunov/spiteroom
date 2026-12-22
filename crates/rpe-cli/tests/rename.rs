//! `rpe rename` on real files.
use assert_cmd::Command;
use predicates::prelude::*;
use rpe_catalog::{rename::journal_dir, Catalog, NewAsset};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn rpe(dir: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    let mut command = Command::cargo_bin("rpe").unwrap();
    command
        .arg("--catalog")
        .arg(dir.join("t.rpedb"))
        .args(args)
        .assert()
}

/// Photos with these names get the IDs 1, 2 and so on.
fn catalog(names: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("t.rpedb")).unwrap();
    for name in names {
        let path = dir.path().join(name);
        fs::write(&path, name).unwrap();
        fs::write(path.with_extension("xmp"), format!("xmp {name}")).unwrap();
        catalog
            .insert_asset(&NewAsset {
                path,
                filename: name.to_string(),
                content_hash: format!("{:x}", Sha256::digest(name)),
                file_size: 5,
                captured_at: None,
                metadata: metadata(),
                develop: DevelopSettings::default(),
                frame_index: 0,
                import_id: None,
                roll_origin: None,
            })
            .unwrap();
    }
    dir
}

fn metadata() -> ImageMetadata {
    ImageMetadata {
        make: "Test".into(),
        model: "Test".into(),
        lens: None,
        iso: None,
        shutter_speed: None,
        aperture: None,
        focal_length: None,
        captured_at: None,
        orientation: Orientation::Normal,
        width: 1,
        height: 1,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 16,
        white_level: 1,
        black_levels: vec![0.0; 4],
        wb_coeffs: [1.0; 4],
        color_matrix: [[0.0; 3]; 3],
        active_area: None,
        crop_area: None,
        gps: None,
        copyright: None,
        artist: None,
    }
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

#[test]
fn swaps_photos_with_their_sidecars() {
    let dir = catalog(&["a.arw", "b.arw"]);
    let dir = dir.path();
    rpe(dir, &["rename", "1=b", "2=a", "--check"])
        .success()
        .stdout("2 photos can be renamed\n");
    assert_eq!(read(dir, "a.arw"), "a.arw");
    rpe(dir, &["rename", "1=b", "2=a"])
        .success()
        .stdout(predicate::str::contains("b.arw"));
    assert_eq!(read(dir, "a.arw"), "b.arw");
    assert_eq!(read(dir, "a.xmp"), "xmp b.arw");
    assert_eq!(read(dir, "b.arw"), "a.arw");
    rpe(dir, &["info", "1"])
        .success()
        .stdout(predicate::str::contains("b.arw"));
}

#[test]
fn one_problem_stops_the_whole_batch() {
    let dir = catalog(&["a.arw", "b.arw"]);
    let dir = dir.path();
    fs::write(dir.join("taken.arw"), "other").unwrap();
    rpe(dir, &["rename", "1=taken", "2=free"])
        .failure()
        .stderr(predicate::str::contains("taken.arw already exists"))
        .stderr(predicate::str::contains("nothing was renamed"));
    assert_eq!(read(dir, "b.arw"), "b.arw");
    for bad in ["1", "x=y", "9=new", "1=a/b"] {
        rpe(dir, &["rename", bad]).failure();
    }
}

#[test]
fn a_changed_photo_needs_the_option() {
    let dir = catalog(&["a.arw"]);
    let dir = dir.path();
    fs::write(dir.join("a.arw"), "edited").unwrap();
    rpe(dir, &["rename", "1=b"])
        .failure()
        .stderr(predicate::str::contains("changed since import"))
        .stderr(predicate::str::contains("0 renamed, 1 not renamed"));
    rpe(dir, &["rename", "1=b", "--allow-changed"]).success();
    assert_eq!(read(dir, "b.arw"), "edited");
}

#[test]
fn an_unfinished_rename_is_reported_until_dismissed() {
    let dir = catalog(&["a.arw"]);
    let dir = dir.path();
    let records = journal_dir(&dir.join("t.rpedb"));
    fs::create_dir(&records).unwrap();
    fs::write(records.join("1.json"), "damaged").unwrap();
    for _ in 0..2 {
        rpe(dir, &["list"])
            .success()
            .stderr(predicate::str::contains("unfinished rename 1.json"));
    }
    rpe(dir, &["rename", "--dismiss", "1.json"]).success();
    rpe(dir, &["list"]).success().stderr("");
    rpe(dir, &["rename", "--dismiss", "1.json"]).failure();
}
