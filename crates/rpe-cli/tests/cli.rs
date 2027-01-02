//! CLI end-to-end tests: black-box the `rpe` binary the same way a user (or the
//! GUI) drives the engine. The catalog/cull/query cases need no RAW file and
//! run anywhere; the import→list→info→render flows drive a real decode and are
//! fixture-gated like every other sample test (required in CI via
//! `RPE_REQUIRE_SAMPLES`).

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use rpe_catalog::{Catalog, NewAsset, SCHEMA_VERSION};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};
use sha2::{Digest, Sha256};
use tempfile::tempdir;

/// `rpe --catalog <path> ...` against a throwaway catalog.
fn rpe(catalog: &Path) -> Command {
    let mut cmd = Command::cargo_bin("rpe").unwrap();
    cmd.arg("--catalog").arg(catalog);
    cmd
}

const ROLL_FIXTURE: &str = "canon_r6ii_roll.CR3";
fn fake_metadata(captured_at: &str) -> ImageMetadata {
    ImageMetadata {
        make: "Sony".into(),
        model: "ILCE-1M2".into(),
        lens: None,
        iso: Some(100),
        shutter_speed: Some(1.0 / 250.0),
        aperture: Some(4.0),
        focal_length: Some(50.0),
        captured_at: Some(captured_at.into()),
        orientation: Orientation::Normal,
        width: 8000,
        height: 5000,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 16,
        white_level: 15360,
        black_levels: vec![512.0; 4],
        wb_coeffs: [2.0, 1.0, 1.7, 1.0],
        color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        active_area: None,
        crop_area: None,
        gps: None,
        copyright: None,
        artist: None,
    }
}

fn write_raw(path: &Path, bytes: &[u8]) -> String {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
    format!("{:x}", Sha256::digest(bytes))
}

fn insert_missing_asset(cat: &Catalog, path: &Path, hash: &str, captured_at: &str) -> i64 {
    let id = cat
        .insert_asset(&NewAsset {
            path: path.into(),
            filename: path.file_name().unwrap().to_string_lossy().to_string(),
            content_hash: hash.into(),
            file_size: 10_000,
            captured_at: Some(captured_at.into()),
            metadata: fake_metadata(captured_at),
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    cat.set_missing(id, true).unwrap();
    id
}

fn insert_synthetic_asset(cat: &Catalog, path: &str, hash: &str, captured_at: &str) {
    insert_synthetic_asset_with_import(cat, path, hash, captured_at, None);
}

fn insert_synthetic_asset_with_import(
    cat: &Catalog,
    path: &str,
    hash: &str,
    captured_at: &str,
    import_id: Option<rpe_catalog::ImportId>,
) {
    cat.insert_asset(&NewAsset {
        path: path.into(),
        filename: path.rsplit('/').next().unwrap().to_string(),
        content_hash: hash.into(),
        file_size: 10_000,
        captured_at: Some(captured_at.into()),
        metadata: fake_metadata(captured_at),
        develop: DevelopSettings::default(),
        frame_index: 0,
        import_id,
        roll_origin: None,
    })
    .unwrap();
}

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

#[test]
fn develop_v2_requires_consent_and_round_trips_detail_settings() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("test.rpedb");
    let id = insert_missing_asset(
        &Catalog::open(&db).unwrap(),
        &dir.path().join("test.arw"),
        "detail-settings",
        "2026-07-16T10:00:00",
    );
    let settings = || {
        Catalog::open(&db)
            .unwrap()
            .get(id)
            .unwrap()
            .unwrap()
            .develop
    };
    let set = || {
        let mut command = rpe(&db);
        command.args(["develop", "set", &id.to_string()]);
        command
    };
    set()
        .args(["--exposure", "1", "--adaptive-tone", "true"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--upgrade-v2"));
    set()
        .args(["--smooth-vibrance", "true"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--upgrade-v2"));
    set()
        .args([
            "--upgrade-v2",
            "--profile",
            "linear",
            "--smooth-vibrance",
            "true",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--profile camera"));
    for value in ["-1", "101", "NaN", "inf"] {
        set()
            .args(["--upgrade-v2", "--color-detail", value])
            .assert()
            .failure();
    }
    assert_eq!(settings(), DevelopSettings::default());
    set()
        .args([
            "--upgrade-v2",
            "--adaptive-tone",
            "true",
            "--reduce-highlight-casts",
            "false",
            "--recover-fine-detail",
            "true",
            "--smooth-vibrance",
            "true",
            "--adaptive-dehaze",
            "true",
            "--precision-sharpening",
            "true",
            "--luma-detail",
            "0",
            "--luma-contrast",
            "12.5",
            "--color-detail",
            "32",
            "--color-smoothness",
            "100",
        ])
        .assert()
        .success();
    let mut expected = DevelopSettings::default();
    expected.upgrade_process();
    assert_eq!(settings().v2_minor, expected.v2_minor);
    assert_eq!(rpe_catalog::peek(&db).unwrap().schema_version, 10);
    assert!(expected.set_fixed_recovery(false));
    assert!(settings().uses_local_tone());
    assert_eq!(
        settings().adaptive_tone_version,
        rpe_core::AdaptiveToneVersion::LocalContrastV13
    );
    expected.edge_demosaic = true;
    rpe_core::develop::set_spatial_dehaze(&mut expected, true);
    assert!(settings().scene_haze);
    assert!(settings().scene_dehaze);
    expected.smooth_vibrance = true;
    expected.float_sharpen = true;
    expected.luma_detail = 0.;
    expected.luma_contrast = 12.5;
    expected.color_detail = 32.;
    expected.color_smoothness = 100.;
    assert!(settings().protect_color_fringes);
    assert!(settings().preserve_point_colors);
    assert!(settings().signed_color_guide);
    assert!(settings().smooth_mottling);
    assert!(settings().smooth_bayer_shadows);
    assert!(settings().signed_luminance);
    assert!(settings().match_xtrans_preview);
    assert!(settings().smooth_camera_highlights);
    assert!(settings().smooth_linear_highlights);
    assert!(settings().bounded_sharpen);
    assert!(settings().smooth_low_bit_edges);
    assert!(settings().sharpen_before_output);
    assert!(settings().limit_color_spread);
    assert!(settings().smooth_color_steps);
    assert!(settings().limit_edge_tint);
    assert!(settings().smooth_halo_guard);
    assert!(settings().normalize_short_neutral);
    assert!(settings().profile_xy_white);
    assert!(settings().dng_lens_correction);
    assert_eq!(settings(), expected);
    rpe(&db)
        .args(["develop", "show", &id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Smooth Vibrance on"))
        .stdout(predicate::str::contains("Recover fine detail on"))
        .stdout(predicate::str::contains("Luminance Contrast 12.5"))
        .stdout(predicate::str::contains("Color Smoothness 100"));
    set()
        .args(["--dng-lens-correction", "false"])
        .assert()
        .success()
        .stdout(predicate::str::contains("DNG lens correction off"));
    assert!(!settings().dng_lens_correction);
    set()
        .args(["--dng-lens-correction", "true"])
        .assert()
        .success();
    assert_eq!(settings(), expected);
    set()
        .args(["--reduce-highlight-casts", "true"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Reduce highlight casts on"));
    let mut full = expected.clone();
    assert!(full.set_fixed_recovery(true));
    assert_eq!(
        full.adaptive_tone_version,
        rpe_core::AdaptiveToneVersion::FixedRecoveryV13
    );
    assert_eq!(settings(), full);
    set()
        .args(["--reduce-highlight-casts", "false"])
        .assert()
        .success();
    assert_eq!(settings(), expected);
    set()
        .args([
            "--adaptive-tone",
            "false",
            "--reduce-highlight-casts",
            "true",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--adaptive-tone true"));
    assert_eq!(settings(), expected);
    // Reasserting an old edit while changing another slider must not upgrade it.
    use rpe_core::AdaptiveToneVersion as Rev;
    expected.smooth_camera_highlights = false;
    expected.smooth_linear_highlights = false;
    expected.linear_color_adjust = false;
    expected.bounded_sharpen = false;
    expected.smooth_low_bit_edges = false;
    expected.sharpen_before_output = false;
    expected.limit_color_spread = false;
    expected.smooth_color_steps = false;
    expected.limit_edge_tint = false;
    expected.smooth_halo_guard = false;
    expected.normalize_short_neutral = false;
    expected.profile_xy_white = false;
    for revision in [
        Rev::LocalContrast,
        Rev::LocalContrastV2,
        Rev::LocalContrastV3,
        Rev::LocalContrastV4,
        Rev::LocalContrastV5,
        Rev::LocalContrastV6,
        Rev::LocalContrastV7,
        Rev::FixedRecovery,
    ] {
        expected.exposure = 0.;
        expected.adaptive_tone_version = revision;
        {
            let cat = Catalog::open(&db).unwrap();
            let version = cat.primary_version(id).unwrap().id;
            cat.commit_develop(version, &expected, rpe_catalog::DevelopAction::Auto)
                .unwrap();
        }
        if matches!(revision, Rev::LocalContrastV7 | Rev::FixedRecovery) {
            for enabled in [true, false, revision == Rev::FixedRecovery] {
                set()
                    .args(["--reduce-highlight-casts", &enabled.to_string()])
                    .assert()
                    .success();
                assert_eq!(
                    settings().adaptive_tone_version,
                    if enabled {
                        Rev::FixedRecovery
                    } else {
                        Rev::LocalContrastV7
                    }
                );
            }
        } else {
            set()
                .args(["--reduce-highlight-casts", "true"])
                .assert()
                .failure()
                .stderr(predicate::str::contains("older adjustment"));
        }
        assert_eq!(settings(), expected);
        set()
            .args([
                "--upgrade-v2",
                "--adaptive-tone",
                "true",
                "--exposure",
                "0.5",
            ])
            .assert()
            .success();
        expected.exposure = 0.5;
        assert_eq!(settings(), expected);
    }
    set()
        .args(["--adaptive-tone", "false", "--color-detail", "50"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Adaptive tone on").not());
    expected.set_adaptive_tone(false);
    expected.color_detail = 50.;
    assert_eq!(settings(), expected);
    set().args(["--adaptive-tone", "true"]).assert().success();
    expected.set_adaptive_tone(true);
    assert_eq!(settings(), expected);
    assert!(!settings().smooth_camera_highlights);
    assert!(!settings().smooth_linear_highlights);
    assert!(!settings().linear_color_adjust);
    assert!(!settings().bounded_sharpen);
    assert!(!settings().smooth_low_bit_edges);
    assert!(!settings().sharpen_before_output);
    assert!(!settings().limit_color_spread);
    assert!(!settings().smooth_color_steps);
    assert!(!settings().limit_edge_tint);
    assert!(!settings().smooth_halo_guard);
    assert!(!settings().normalize_short_neutral);
    assert!(!settings().profile_xy_white);
}

#[test]
fn working_space_requires_v2_linear_and_round_trips() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("working-space.rpedb");
    let id = insert_missing_asset(
        &Catalog::open(&db).unwrap(),
        &dir.path().join("test.arw"),
        "linear",
        "2026-07-16T10:00:00",
    );
    let saved = || {
        Catalog::open(&db)
            .unwrap()
            .get(id)
            .unwrap()
            .unwrap()
            .develop
    };
    let set = || {
        let mut command = rpe(&db);
        command.args(["develop", "set", &id.to_string()]);
        command
    };
    set()
        .args(["--profile", "linear", "--working-space", "prophoto"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--upgrade-v2"));
    set()
        .args(["--upgrade-v2", "--working-space", "prophoto"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--profile linear"));
    set()
        .args([
            "--upgrade-v2",
            "--profile",
            "linear",
            "--working-space",
            "bogus",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("srgb or prophoto"));
    set()
        .args([
            "--upgrade-v2",
            "--dcp",
            "unused.dcp",
            "--working-space",
            "prophoto",
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be used"));
    assert_eq!(saved(), DevelopSettings::default());
    set()
        .args([
            "--working-space",
            "prophoto",
            "--upgrade-v2",
            "--profile",
            "linear",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Working space ProPhoto RGB"));
    assert!(saved().uses_wide_linear());
    set()
        .args(["--profile", "monochrome", "--working-space", "prophoto"])
        .assert()
        .failure();
    assert!(saved().uses_wide_linear());
    set()
        .args(["--profile", "linear", "--exposure", "0.5"])
        .assert()
        .success();
    rpe(&db)
        .args(["develop", "show", &id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Working space ProPhoto RGB"));
    set()
        .args(["--working-space", "srgb"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Working space sRGB"));
    assert_eq!(saved().version, 1);
    set()
        .args(["--working-space", "prophoto"])
        .assert()
        .success();
    set().args(["--profile", "camera"]).assert().success();
    set().args(["--profile", "linear"]).assert().success();
    assert_eq!(
        saved().working_space,
        rpe_core::color::WorkingSpace::LinearSrgb
    );
}

#[test]
fn develop_noise_reduction_set_show_and_catalog_reload() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();
    let id = insert_missing_asset(
        &cat,
        &dir.path().join("noisy.arw"),
        "nr-settings-hash",
        "2026-07-16T10:00:00",
    );
    drop(cat);

    rpe(&cat_path)
        .args([
            "develop",
            "set",
            &id.to_string(),
            "--color-nr",
            "60",
            "--luma-nr",
            "35",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("develop updated").and(predicate::str::contains(
                "noise reduce  : Color 60, Luminance 35",
            )),
        );

    rpe(&cat_path)
        .args(["develop", "show", &id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "noise reduce  : Color 60, Luminance 35",
        ));

    let reopened = Catalog::open(&cat_path).unwrap();
    let settings = reopened.get(id).unwrap().unwrap().develop;
    assert_eq!((settings.color_nr, settings.luma_nr), (60.0, 35.0));
}

#[test]
fn develop_color_grading_flags_set_show_and_catalog_reload() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();
    let id = insert_missing_asset(
        &cat,
        &dir.path().join("graded.arw"),
        "grade-settings-hash",
        "2026-07-27T10:00:00",
    );
    drop(cat);

    rpe(&cat_path)
        .args([
            "develop",
            "set",
            &id.to_string(),
            "--grade-shadows-hue",
            "205",
            "--grade-shadows-sat",
            "60",
            "--grade-shadows-luma",
            "-8",
            "--grade-blending",
            "35",
            "--grade-balance",
            "12",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("grade shadows : hue 205, saturation 60, luminance -8").and(
                predicate::str::contains("grade bands    : blending 35, balance +12"),
            ),
        );

    rpe(&cat_path)
        .args(["develop", "show", &id.to_string()])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "grade shadows : hue 205, saturation 60, luminance -8",
        ));

    let reopened = Catalog::open(&cat_path).unwrap();
    let grade = reopened.get(id).unwrap().unwrap().develop.color_grade;
    assert_eq!(
        (
            grade.shadows.hue,
            grade.shadows.sat,
            grade.shadows.luma,
            grade.blending,
            grade.balance,
        ),
        (205.0, 60.0, -8.0, 35.0, 12.0)
    );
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

/// Frames of a roll share one file, so `render` must follow the frame (#528).
/// The fixture's frames are pixel-identical, so ask for one that is not there.
#[test]
fn render_uses_the_assets_roll_frame() {
    let dir = tempdir().unwrap();
    let Some(photos) = staged_roll(dir.path()) else {
        return;
    };
    let db = dir.path().join("t.rpedb");
    let path = photos.join(ROLL_FIXTURE);
    let id = Catalog::open(&db)
        .unwrap()
        .insert_asset(&NewAsset {
            path: path.clone(),
            filename: ROLL_FIXTURE.into(),
            content_hash: "absent-frame".into(),
            file_size: 1,
            captured_at: None,
            metadata: fake_metadata("2026-07-16T10:00:00"),
            develop: DevelopSettings::default(),
            frame_index: 9,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    rpe(&db)
        .args(["render", &id.to_string(), "--max-dim", "96", "--out"])
        .arg(dir.path().join("out.png"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("decoding"));
}
/// A small RAW opens but can't be developed, so nothing may be written.
#[test]
fn render_refuses_a_small_raw_and_writes_nothing() {
    let dir = tempdir().unwrap();
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    let file = photos.join("linear.dng");
    std::fs::write(&file, rpe_core::test_support::linear_dng()).unwrap();
    let db = dir.path().join("t.rpedb");
    rpe(&db).arg("import").arg(&photos).assert().success();
    let out = dir.path().join("out.png");
    rpe(&db)
        .args(["render", "1", "--out"])
        .arg(&out)
        .assert()
        .failure()
        .stderr(predicate::str::contains("preview only"));
    assert!(!out.exists());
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
fn list_can_filter_by_folder_subtree_and_group_by_folder() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();
    insert_synthetic_asset(
        &cat,
        "/library/2026/birds/a.arw",
        "hash-a",
        "2026-06-13T08:00:00",
    );
    insert_synthetic_asset(
        &cat,
        "/library/2026/mammals/b.arw",
        "hash-b",
        "2026-06-14T09:00:00",
    );
    insert_synthetic_asset(&cat, "/library/2025/c.arw", "hash-c", "2025-06-14T09:00:00");
    drop(cat);

    rpe(&cat_path)
        .args(["list", "--folder", "/library/2026"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("a.arw")
                .and(predicate::str::contains("b.arw"))
                .and(predicate::str::contains("c.arw").not()),
        );

    rpe(&cat_path)
        .args(["groups", "folder"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("/library/2026/birds")
                .and(predicate::str::contains("/library/2026/mammals")),
        );
}
#[test]
fn imports_list_filter_and_group_by_import() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();
    let id = cat.begin_import(Some(Path::new("/cards/card1"))).unwrap();
    insert_synthetic_asset_with_import(
        &cat,
        "/library/a.arw",
        "hash-a",
        "2026-06-13T08:00:00",
        Some(id),
    );
    insert_synthetic_asset_with_import(
        &cat,
        "/library/b.arw",
        "hash-b",
        "2026-06-14T09:00:00",
        Some(id),
    );
    // Untracked: no import event, like a pre-tracking catalog.
    insert_synthetic_asset(&cat, "/library/c.arw", "hash-c", "2026-06-15T09:00:00");
    drop(cat);

    // `rpe imports`: lists the one event with its count, plus the
    // untracked line.
    rpe(&cat_path).arg("imports").assert().success().stdout(
        predicate::str::contains("card1")
            .and(predicate::str::contains("2"))
            .and(predicate::str::contains("(untracked): 1")),
    );

    // `rpe list --import <id>`: only that import's assets.
    rpe(&cat_path)
        .args(["list", "--import", &id.to_string()])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("a.arw")
                .and(predicate::str::contains("b.arw"))
                .and(predicate::str::contains("c.arw").not()),
        );

    // `rpe list --untracked`: only the untracked asset.
    rpe(&cat_path)
        .args(["list", "--untracked"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("c.arw")
                .and(predicate::str::contains("a.arw").not())
                .and(predicate::str::contains("b.arw").not()),
        );

    // `--import` and `--untracked` are mutually exclusive.
    rpe(&cat_path)
        .args(["list", "--import", &id.to_string(), "--untracked"])
        .assert()
        .failure();

    // `rpe groups import`: one tracked bucket, one untracked bucket.
    rpe(&cat_path)
        .args(["groups", "import"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains(format!("import {id}"))
                .and(predicate::str::contains("(untracked)")),
        );
}

#[test]
fn reimporting_a_directory_creates_no_new_visible_import_event() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let Some(photos) = staged_roll(dir.path()) else {
        return;
    };

    rpe(&cat_path)
        .args(["import", photos.to_str().unwrap(), "--no-recursive"])
        .assert()
        .success()
        .stdout(predicate::str::contains("import #1 recorded"));

    rpe(&cat_path)
        .arg("imports")
        .assert()
        .success()
        .stdout(predicate::str::contains("1").and(predicate::str::contains("(untracked)").not()));

    // Re-importing the same folder: every frame is already catalogued, so no
    // new import becomes visible (the event's row exists but owns no asset).
    rpe(&cat_path)
        .args(["import", photos.to_str().unwrap(), "--no-recursive"])
        .assert()
        .success();

    let cat = Catalog::open(&cat_path).unwrap();
    assert_eq!(
        cat.list_imports().unwrap().len(),
        1,
        "still exactly one visible import after re-importing"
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
/// #526: extracting a burst never removes it, and removal has to be asked for
/// in a form that cannot apply to anything else.
#[test]
fn extracting_keeps_the_original_burst_unless_told_otherwise() {
    let dir = tempdir().unwrap();
    let cat = dir.path().join("t.rpedb");
    for wrong in [
        &["--trash-originals"][..],
        &["--extract-frames", "--trash-originals", "--copy-to", "x"],
    ] {
        rpe(&cat)
            .arg("import")
            .args(wrong)
            .arg(dir.path())
            .assert()
            .failure()
            .stderr(predicate::str::contains("--trash-originals"));
    }
    let Some(photos) = staged_roll(dir.path()) else {
        return;
    };
    let original = photos.join(ROLL_FIXTURE);
    let before = std::fs::read(&original).unwrap();
    rpe(&cat)
        .args(["import", "--extract-frames"])
        .arg(&photos)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("1 roll(s) extracted")
                .and(predicate::str::contains("kept original")),
        );
    assert!(std::fs::read(&original).unwrap() == before);
}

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

#[test]
fn relink_cli_repairs_wsl_style_catalog_paths() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();

    let old_root = Path::new("/mnt/c/Users/andri/Documents/RawPhotoEditor/samples");
    let hash_a = format!("{:x}", Sha256::digest(b"a"));
    let hash_b = format!("{:x}", Sha256::digest(b"b"));
    let a = insert_missing_asset(
        &cat,
        &old_root.join("DSC00121.ARW"),
        &hash_a,
        "2026-06-13T08:00:00",
    );
    let b = insert_missing_asset(
        &cat,
        &old_root.join("DSC00122.ARW"),
        &hash_b,
        "2026-06-13T08:01:00",
    );
    drop(cat);

    let new_root = dir
        .path()
        .join("native/Users/andri/Documents/RawPhotoEditor/samples");
    let new_a = new_root.join("DSC00121.ARW");
    let new_b = new_root.join("DSC00122.ARW");
    write_raw(&new_a, b"a");
    write_raw(&new_b, b"b");

    rpe(&cat_path)
        .args(["relink", "--folder"])
        .arg(old_root)
        .arg(&new_root)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("2 re-pointed")
                .and(predicate::str::contains("0 still missing"))
                .and(predicate::str::contains(format!("asset {a} ->")))
                .and(predicate::str::contains(format!("asset {b} ->"))),
        );

    rpe(&cat_path)
        .args(["list", "--missing"])
        .assert()
        .success()
        .stdout(predicate::str::contains("no matching assets"));
}

#[test]
fn relink_cli_single_file_fans_out_to_sibling_photo() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();
    let hash_a = format!("{:x}", Sha256::digest(b"a"));
    let hash_b = format!("{:x}", Sha256::digest(b"b"));
    let a = insert_missing_asset(
        &cat,
        &dir.path().join("gone/a.arw"),
        &hash_a,
        "2026-06-13T08:00:00",
    );
    let b = insert_missing_asset(
        &cat,
        &dir.path().join("gone/b.arw"),
        &hash_b,
        "2026-06-13T08:01:00",
    );
    drop(cat);

    let found = dir.path().join("found");
    let new_a = found.join("renamed-a.arw");
    let new_b = found.join("renamed-b.arw");
    write_raw(&new_a, b"a");
    write_raw(&new_b, b"b");

    rpe(&cat_path)
        .args(["relink", "--asset", &a.to_string(), "--file"])
        .arg(&new_a)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("2 re-pointed")
                .and(predicate::str::contains(format!("asset {a} ->")))
                .and(predicate::str::contains(format!("asset {b} ->"))),
        );
}

#[test]
fn relink_cli_no_fan_out_leaves_sibling_missing() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();
    let hash_a = format!("{:x}", Sha256::digest(b"a"));
    let hash_b = format!("{:x}", Sha256::digest(b"b"));
    let a = insert_missing_asset(
        &cat,
        &dir.path().join("gone/a.arw"),
        &hash_a,
        "2026-06-13T08:00:00",
    );
    let _b = insert_missing_asset(
        &cat,
        &dir.path().join("gone/b.arw"),
        &hash_b,
        "2026-06-13T08:01:00",
    );
    drop(cat);

    let found = dir.path().join("found");
    let new_a = found.join("a.arw");
    let new_b = found.join("b.arw");
    write_raw(&new_a, b"a");
    write_raw(&new_b, b"b");

    rpe(&cat_path)
        .args([
            "relink",
            "--asset",
            &a.to_string(),
            "--no-fan-out",
            "--file",
        ])
        .arg(&new_a)
        .assert()
        .success()
        .stdout(predicate::str::contains("1 re-pointed"));

    rpe(&cat_path)
        .args(["list", "--missing"])
        .assert()
        .success()
        .stdout(predicate::str::contains("b.arw").and(predicate::str::contains("a.arw").not()));
}

/// Overwrite `path`'s bytes with garbage and drop any WAL sidecars, so it
/// fails to open cleanly no matter what committed data lived in the sidecar.
fn corrupt_catalog_file(path: &Path) {
    std::fs::write(path, vec![0xffu8; 4096]).unwrap();
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        let _ = std::fs::remove_file(sidecar);
    }
}

#[test]
fn catalog_info_reports_schema_version_and_backups() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    drop(Catalog::open(&cat_path).unwrap());

    rpe(&cat_path)
        .args(["catalog", "info"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains(format!("schema version : {SCHEMA_VERSION}"))
                .and(predicate::str::contains("assets         : 0")),
        );
}

#[test]
fn catalog_backup_then_backups_lists_it() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    drop(Catalog::open(&cat_path).unwrap());

    rpe(&cat_path)
        .args(["catalog", "backup"])
        .assert()
        .success()
        .stdout(predicate::str::contains("backed up to"));

    rpe(&cat_path)
        .args(["catalog", "backups"])
        .assert()
        .success()
        .stdout(predicate::str::contains("manual"));
}

#[test]
fn catalog_check_passes_clean_then_fails_on_corruption() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    drop(Catalog::open(&cat_path).unwrap());

    rpe(&cat_path)
        .args(["catalog", "check"])
        .assert()
        .success()
        .stdout(predicate::str::contains("catalog is clean"));

    corrupt_catalog_file(&cat_path);

    rpe(&cat_path).args(["catalog", "check"]).assert().failure();
}

#[test]
fn catalog_restore_refuses_a_clean_catalog_then_recovers_a_corrupt_one() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();
    insert_synthetic_asset(&cat, "/library/a.arw", "hash-a", "2026-06-13T08:00:00");
    drop(cat);

    rpe(&cat_path)
        .args(["catalog", "backup"])
        .assert()
        .success();

    // Refuses without --force while the catalog still opens clean.
    rpe(&cat_path)
        .args(["catalog", "restore"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--force"));

    corrupt_catalog_file(&cat_path);

    rpe(&cat_path)
        .args(["catalog", "restore"])
        .assert()
        .success()
        .stdout(predicate::str::contains("restored").and(predicate::str::contains("moved to")));

    rpe(&cat_path)
        .arg("list")
        .assert()
        .success()
        .stdout(predicate::str::contains("a.arw"));
}

#[test]
fn relink_cli_wrong_file_keeps_asset_missing() {
    let dir = tempdir().unwrap();
    let cat_path = dir.path().join("t.rpedb");
    let cat = Catalog::open(&cat_path).unwrap();
    let expected = format!("{:x}", Sha256::digest(b"expected"));
    let id = insert_missing_asset(
        &cat,
        &dir.path().join("gone/a.arw"),
        &expected,
        "2026-06-13T08:00:00",
    );
    drop(cat);

    let wrong = dir.path().join("wrong/a.arw");
    write_raw(&wrong, b"not expected");

    rpe(&cat_path)
        .args([
            "relink",
            "--asset",
            &id.to_string(),
            "--no-fan-out",
            "--file",
        ])
        .arg(&wrong)
        .assert()
        .success()
        .stdout(
            predicate::str::contains("0 re-pointed")
                .and(predicate::str::contains("1 still missing"))
                .and(predicate::str::contains(format!(
                    "still missing: asset {id}"
                ))),
        );
}
