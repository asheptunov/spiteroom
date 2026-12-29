//! CLI registration, persistence, rendering and recovery with a generated DNG.
use assert_cmd::Command;
use predicates::prelude::*;
use rpe_catalog::{Catalog, NewAsset};
use rpe_core::{ProcessVersion, Profile};
use std::{fs, path::Path};

#[path = "../../rpe-catalog/tests/support/dcp_fixture.rs"]
mod synthetic;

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
        .args(["--upgrade-v2", "--camera-tone", "true"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Select a local camera profile"));
    for (bytes, reason) in [
        (synthetic::fixture(true, "Other Camera"), "for this camera"),
        (
            synthetic::build(true, "Test Camera", false, Some(1), None),
            "Choose an SDR profile",
        ),
        (
            synthetic::build(true, "Test Camera", false, Some(0), Some(52544)),
            "Choose another camera profile",
        ),
        (
            synthetic::with_curve("Test Camera"),
            "already has a tone curve",
        ),
    ] {
        let invalid = dir.path().join("unsuitable.dcp");
        fs::write(&invalid, bytes).unwrap();
        set()
            .args(["--upgrade-v2", "--camera-tone", "true", "--dcp"])
            .arg(&invalid)
            .assert()
            .failure()
            .stderr(predicate::str::contains(reason));
    }
    assert_eq!(settings().process_version, ProcessVersion::V1);
    assert!(!dir.path().join("dcp-profiles").exists());
    set()
        .args(["--upgrade-v2", "--dcp"])
        .arg(&selected)
        .assert()
        .success();
    assert!(settings().dcp_highlights);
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
    assert!(!settings().dcp_camera_tone);
    set().args(["--camera-tone", "true"]).assert().success();
    assert!(settings().dcp_camera_tone);
    cli(&catalog)
        .args(["develop", "show", &id])
        .assert()
        .success()
        .stdout(predicate::str::contains("camera tone   : on"));
    render().assert().success();
    let toned = fs::read(&output).unwrap();
    assert_ne!(toned, developed);
    set()
        .args(["--camera-tone", "false", "--preserve-profile-hue", "true"])
        .assert()
        .failure();
    assert!(settings().dcp_camera_tone);
    assert!(!settings().dcp_preserve_hue);
    set().args(["--camera-tone", "false"]).assert().success();
    set()
        .args(["--preserve-profile-hue", "true"])
        .assert()
        .success();
    assert!(settings().dcp_camera_tone);
    assert!(settings().dcp_preserve_hue);
    cli(&catalog)
        .args(["develop", "show", &id])
        .assert()
        .success()
        // The current Camera tone places hues itself.
        .stdout(predicate::str::contains("preserve hue").not());
    render().assert().success();
    set()
        .args(["--preserve-profile-hue", "false"])
        .assert()
        .success();
    render().assert().success();
    assert_eq!(fs::read(&output).unwrap(), toned);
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
    fs::remove_file(&path).unwrap();
    set().args(["--camera-tone", "false"]).assert().success();
    assert!(!settings().dcp_camera_tone);
    fs::write(&path, dng).unwrap();
    set()
        .args(["--camera-tone", "true"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("missing"));
    assert!(!settings().dcp_camera_tone);
    fs::write(&selected, dcp).unwrap();
    set().arg("--dcp").arg(&selected).assert().success();
    render().assert().success();
    assert_eq!(fs::read(&output).unwrap(), developed);
    set()
        .args(["--camera-tone", "true", "--dcp"])
        .arg(&selected)
        .assert()
        .success();
    render().assert().success();
    assert_eq!(fs::read(&output).unwrap(), toned);
    const SYNTH_LOOK: &str = concat!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
        r#"<r:Description xmlns:c="http://ns.adobe.com/camera-raw-settings/1.0/" r:about="" "#,
        r#"c:PresetType="Look" c:UUID="0123456789abcdef0123456789abcdef" "#,
        r#"c:CameraProfile="Adobe Standard" c:SupportsAmount="False" c:SupportsColor="True" "#,
        r#"c:SupportsMonochrome="False" c:SupportsNormalDynamicRange="True" "#,
        r#"c:SupportsSceneReferred="True" c:SupportsOutputReferred="False" c:HasSettings="True" "#,
        r#"c:LookTable="ACCD0147DEBEDA3BD685F6F8A552ABB8" "#,
        r#"c:Table_ACCD0147DEBEDA3BD685F6F8A552ABB8="z1000KZk$uBRLy1efW)3=X0ezsWAg4hUF71D9e[5P1">"#,
        r#"<c:Name><r:Alt><r:li xml:lang="x-default">Synthetic Look</r:li></r:Alt></c:Name>"#,
        r#"<c:ToneCurvePV2012><r:Seq><r:li>0, 0</r:li><r:li>128, 118</r:li><r:li>255, 255</r:li></r:Seq></c:ToneCurvePV2012>"#,
        r#"</r:Description></r:RDF></x:xmpmeta>"#,
    );
    let look_path = dir.path().join("synthetic-look.xmp");
    fs::write(&look_path, SYNTH_LOOK).unwrap();
    set().arg("--look").arg(&look_path).assert().success();
    assert!(settings().creative_look.is_some());
    render().assert().success();
    let with_look = fs::read(&output).unwrap();
    assert_ne!(with_look, toned);
    set().arg("--clear-look").assert().success();
    assert!(settings().creative_look.is_none());
    render().assert().success();
    assert_eq!(fs::read(&output).unwrap(), toned);
    set().args(["--profile", "camera"]).assert().success();
    assert!(!settings().dcp_camera_tone);
    assert_eq!(settings().profile, Profile::Camera);
    assert!(!settings().dcp_highlights);
    assert_eq!(settings().process_version, ProcessVersion::V2);
    render().assert().success();
    assert_ne!(fs::read(&output).unwrap(), developed);
    cli(&catalog)
        .args(["develop", "reset", &id])
        .assert()
        .success();
    assert_eq!(settings().process_version, ProcessVersion::V2);
}
