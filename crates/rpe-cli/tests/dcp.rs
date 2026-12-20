//! CLI registration, persistence, rendering and recovery with a generated DNG.
use assert_cmd::Command;
use predicates::prelude::*;
use rpe_catalog::{Catalog, NewAsset};
use rpe_core::{ProcessVersion, Profile};
use std::{fs, path::Path};

fn cli(path: &Path) -> Command {
    let mut cmd = Command::cargo_bin("rpe").unwrap();
    cmd.arg("--catalog").arg(path);
    cmd
}

#[test]
fn local_camera_profile_requires_v2_and_never_falls_back_when_missing() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = dir.path().join("test.rpedb");
    let path = dir.path().join("raw.dng");
    let selected = dir.path().join("my file.dcp");
    let output = dir.path().join("output.png");
    let (dng, dcp) = rpe_core::test_support::dcp_pair();
    fs::write(&path, &dng).unwrap();
    fs::write(&selected, &dcp).unwrap();
    let db = Catalog::open(&catalog).unwrap();
    let asset = db
        .insert_asset(&NewAsset {
            path: path.clone(),
            filename: "raw.dng".into(),
            content_hash: "fixture".into(),
            file_size: dng.len() as u64,
            captured_at: None,
            metadata: rpe_core::probe(&path).unwrap(),
            develop: Default::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    drop(db);
    let id = asset.to_string();
    let settings = || {
        Catalog::open(&catalog)
            .unwrap()
            .get(asset)
            .unwrap()
            .unwrap()
            .develop
    };
    let set = || {
        let mut cmd = cli(&catalog);
        cmd.args(["develop", "set", &id]);
        cmd
    };
    set()
        .arg("--dcp")
        .arg(&selected)
        .assert()
        .failure()
        .stderr(predicate::str::contains("--upgrade-v2"));
    set()
        .args(["--profile", "camera", "--dcp"])
        .arg(&selected)
        .assert()
        .failure();
    assert_eq!(settings().process_version, ProcessVersion::V1);
    set()
        .args(["--upgrade-v2", "--dcp"])
        .arg(&selected)
        .assert()
        .success();
    let Profile::Dcp(profile) = settings().profile else {
        panic!("expected registered DCP")
    };
    cli(&catalog)
        .args(["develop", "show", &id])
        .assert()
        .success()
        .stdout(predicate::str::contains(profile.to_string()));
    let render = || {
        let mut cmd = cli(&catalog);
        cmd.args(["render", &id, "--out"]).arg(&output);
        cmd
    };
    fs::remove_file(&selected).unwrap();
    render().assert().success();
    let developed = fs::read(&output).unwrap();
    fs::remove_file(&output).unwrap();
    fs::remove_file(
        dir.path()
            .join("dcp-profiles")
            .join(format!("{profile}.dcp")),
    )
    .unwrap();
    render()
        .assert()
        .failure()
        .stderr(predicate::str::contains("missing"));
    assert!(!output.exists());
    fs::write(&selected, dcp).unwrap();
    set().arg("--dcp").arg(&selected).assert().success();
    render().assert().success();
    assert_eq!(fs::read(&output).unwrap(), developed);
    set().args(["--profile", "camera"]).assert().success();
    assert_eq!(settings().profile, Profile::Camera);
    assert_eq!(settings().process_version, ProcessVersion::V2);
    render().assert().success();
    assert_ne!(fs::read(&output).unwrap(), developed);
    cli(&catalog)
        .args(["develop", "reset", &id])
        .assert()
        .success();
    assert_eq!(settings().process_version, ProcessVersion::V2);
}
