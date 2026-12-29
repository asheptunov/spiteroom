//! Durable per-version Develop History integration and hazard coverage (#160).

use super::common;
use rpe_core::test_support::plain_v2;

use std::time::Instant;

use rpe_catalog::{Catalog, CatalogError, DevelopAction, NewAsset};
use rpe_core::{Crop, DevelopSettings, LocalAdjustments, Mask, MaskGeometry, Orientation};
use rusqlite::{params, Connection};

fn new_asset(key: &str, develop: DevelopSettings) -> NewAsset {
    NewAsset {
        path: format!("/photos/{key}.arw").into(),
        filename: format!("{key}.arw"),
        content_hash: format!("hash-{key}"),
        file_size: 1_000,
        captured_at: None,
        metadata: serde_json::from_str(common::V0_METADATA_JSON).unwrap(),
        develop,
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    }
}

fn insert(cat: &Catalog, key: &str) -> (i64, i64) {
    let asset_id = cat
        .insert_asset(&new_asset(key, DevelopSettings::default()))
        .unwrap();
    let version_id = cat.primary_version(asset_id).unwrap().id;
    (asset_id, version_id)
}

#[test]
fn reduce_highlight_casts_has_a_distinct_name_and_survives_history_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("repair.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let mut edit = DevelopSettings::default();
    plain_v2(&mut edit);
    edit.set_adaptive_tone(true);
    let asset = cat
        .insert_asset(&new_asset("repair", edit.clone()))
        .unwrap();
    let version = cat.primary_version(asset).unwrap().id;
    let mut full = edit.clone();
    assert!(full.set_fixed_recovery(true));
    let saved = cat
        .commit_develop(version, &full, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(saved.action_key, "reduce_highlight_casts");
    assert_eq!(saved.label, "Reduce highlight casts on");
    drop(cat);
    let cat = Catalog::open(&db).unwrap();
    assert_eq!(cat.primary_version(asset).unwrap().develop, full);
    let off = cat
        .commit_develop(version, &edit, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(off.label, "Reduce highlight casts off");
    assert_eq!(
        cat.restore_history(version, saved.id).unwrap().develop,
        full
    );
    let mut disabled = full.clone();
    disabled.set_adaptive_tone(false);
    let row = cat
        .commit_develop(version, &disabled, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(row.label, "Adaptive tone off");
}

#[test]
fn local_noise_saves_both_revisions_and_history_restores_old_v2() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("color.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let original = DevelopSettings {
        process_version: rpe_core::ProcessVersion::V2,
        color_nr: 60.,
        ..Default::default()
    };
    let asset = cat
        .insert_asset(&new_asset("color", original.clone()))
        .unwrap();
    let version = cat.primary_version(asset).unwrap().id;
    let start = cat.develop_history(version).unwrap()[0].id;
    let mut edited = original.clone();
    let mut mask = Mask::from_geometry(MaskGeometry::Linear {
        start: [0., 0.],
        end: [1., 1.],
    });
    mask.adjustments.noise = 60.;
    edited.masks.push(mask);
    edited.mark_color_nr_edit();
    edited.mark_luma_nr_edit();
    let saved = cat
        .commit_develop(version, &edited, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    drop(cat);
    let cat = Catalog::open(&db).unwrap();
    assert!(
        cat.primary_version(asset)
            .unwrap()
            .develop
            .protect_color_fringes
    );
    assert_eq!(
        cat.restore_history(version, start).unwrap().develop,
        original
    );
    let restored = cat.restore_history(version, saved.id).unwrap().develop;
    assert!(restored.protect_color_fringes);
    assert!(restored.preserve_point_colors);
    assert!(restored.signed_color_guide);
    assert!(restored.align_xtrans_color);
    assert!(restored.smooth_mottling);
    assert!(restored.smooth_bayer_shadows);
    assert!(restored.signed_luminance);
    assert!(restored.match_xtrans_preview);
    assert!(!restored.smooth_camera_highlights);
    assert!(!restored.smooth_linear_highlights);
    assert!(!restored.bounded_sharpen);
    assert!(!restored.sharpen_before_output);
    assert!(!restored.limit_color_spread);
    assert!(!restored.smooth_color_steps);
    assert!(!restored.limit_edge_tint);
    assert!(!restored.smooth_halo_guard);
    assert!(!restored.normalize_short_neutral);
    assert!(!restored.profile_xy_white);
    assert_eq!(restored.masks[0].adjustments.noise, 60.);
}

#[test]
fn color_history_restores_the_previous_continuous_filter() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("tint.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let mut old = DevelopSettings::default();
    old.upgrade_process();
    old.color_nr = 60.;
    old.limit_edge_tint = false;
    let asset = cat.insert_asset(&new_asset("tint", old.clone())).unwrap();
    let version = cat.primary_version(asset).unwrap().id;
    let start = cat.develop_history(version).unwrap()[0].id;
    let mut current = old.clone();
    assert!(current.set_slider("color_nr", 65.));
    assert!(current.limit_edge_tint);
    let saved = cat
        .commit_develop(version, &current, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    drop(cat);
    let cat = Catalog::open(&db).unwrap();
    assert_eq!(cat.primary_version(asset).unwrap().develop, current);
    assert_eq!(cat.restore_history(version, start).unwrap().develop, old);
    assert_eq!(
        cat.restore_history(version, saved.id).unwrap().develop,
        current
    );
}

#[test]
fn working_space_survives_reopen_copy_snapshot_and_history() {
    use rpe_core::{color::WorkingSpace, Profile};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("wide.rpedb");
    let cat = Catalog::open(&path).unwrap();
    let (asset, version) = insert(&cat, "wide");
    let mut edit = cat.upgrade_process(version).unwrap().unwrap().develop;
    edit.set_profile(Profile::Linear);
    let save = |edit: &DevelopSettings| {
        cat.commit_develop(version, edit, DevelopAction::Auto)
            .unwrap()
            .unwrap()
    };
    let linear = save(&edit);
    assert_eq!(linear.action_key, "profile");
    edit.set_working_space(WorkingSpace::LinearProPhoto);
    let wide = save(&edit);
    assert_eq!(wide.action_key, "working_space");
    assert_eq!(wide.label, "Working space changed to ProPhoto RGB");
    let snap = cat
        .create_snapshot(version, rpe_catalog::SnapshotSource::Current, "wide")
        .unwrap();
    let copy = cat.create_develop_version(asset).unwrap();
    drop(cat);
    let cat = Catalog::open(&path).unwrap();
    assert_eq!(cat.primary_version(asset).unwrap().develop, edit);
    assert_eq!(
        cat.develop_versions(asset)
            .unwrap()
            .into_iter()
            .find(|v| v.id == copy.id)
            .unwrap()
            .develop,
        edit
    );
    edit.set_working_space(WorkingSpace::LinearSrgb);
    let srgb = cat
        .commit_develop(version, &edit, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(srgb.action_key, "working_space");
    assert_eq!(srgb.label, "Working space changed to sRGB");
    let mut restored = cat.restore_snapshot(version, snap.id).unwrap().develop;
    assert!(restored.uses_wide_linear());
    restored.set_profile(Profile::Camera);
    let camera = cat
        .commit_develop(version, &restored, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(camera.action_key, "profile");
    assert_eq!(camera.develop.version, 1);
    assert!(cat
        .restore_history(version, wide.id)
        .unwrap()
        .develop
        .uses_wide_linear());
    assert_eq!(
        cat.restore_history(version, linear.id).unwrap().develop,
        edit
    );
}

#[test]
fn edge_demosaic_round_trips_through_history_reopen_and_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("detail.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset, version) = insert(&cat, "detail");
    let on = cat.upgrade_process(version).unwrap().unwrap().develop;
    let off = DevelopSettings {
        edge_demosaic: false,
        ..on.clone()
    };
    cat.commit_develop(version, &off, DevelopAction::Auto)
        .unwrap();
    let enabled = cat
        .commit_develop(version, &on, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(enabled.action_key, "edge_demosaic");
    assert_eq!(enabled.label, "Recover fine detail on");
    drop(cat);

    let cat = Catalog::open(&db).unwrap();
    assert_eq!(cat.primary_version(asset).unwrap().develop, on);
    let disabled = cat
        .commit_develop(version, &off, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(disabled.label, "Recover fine detail off");
    assert_eq!(
        cat.restore_history(version, enabled.id).unwrap().develop,
        on
    );
}

#[test]
fn legacy_process_survives_history_restore_copy_and_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("legacy.rpedb");
    common::build_v0_catalog(&db);
    let cat = Catalog::open(&db).unwrap();
    let primary = cat.primary_version(1).unwrap();
    assert_eq!(
        primary.develop.process_version,
        rpe_core::ProcessVersion::V1
    );
    let initial = cat.develop_history(primary.id).unwrap()[0].id;
    // Serializing an explicit process for the first time is not an edit.
    assert!(cat
        .commit_develop(primary.id, &primary.develop, DevelopAction::Auto)
        .unwrap()
        .is_none());
    let mut edited = primary.develop.clone();
    edited.shadows = 64.0;
    cat.commit_develop(primary.id, &edited, DevelopAction::Auto)
        .unwrap();
    let copy = cat.create_develop_version(1).unwrap();
    cat.restore_history(primary.id, initial).unwrap();
    drop(cat);

    let cat = Catalog::open(&db).unwrap();
    assert_eq!(cat.primary_version(1).unwrap().develop, primary.develop);
    assert_eq!(cat.active_develop_version(1).unwrap().develop, edited);
    assert_eq!(cat.develop_history(copy.id).unwrap()[0].develop, edited);
}

#[test]
fn unknown_process_cannot_be_overwritten_or_copied() {
    let mut future = serde_json::to_value(DevelopSettings::default()).unwrap();
    future["process_version"] = serde_json::json!("v999");
    verify_unsupported_recipe(future.to_string());
    let mut next = DevelopSettings::default();
    plain_v2(&mut next);
    next.set_adaptive_tone(true);
    verify_unsupported_recipe(next.to_json().unwrap().replace("local_contrast", "future"));
}

#[test]
fn unknown_v2_minor_version_cannot_be_overwritten_or_copied() {
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    let saved = edit.to_json().unwrap();
    let latest = format!(r#""v2_minor":{}"#, u8::from(edit.v2_minor));
    let newer = saved.replace(&latest, r#""v2_minor":99"#);
    assert_ne!(newer, saved);
    verify_unsupported_recipe(newer);
}

#[test]
fn saved_edits_and_their_copies_keep_the_v2_minor_version() {
    use rpe_catalog::SnapshotSource;
    use rpe_core::V2Minor;
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("minor.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (id, version) = insert(&cat, "from 0.6.0");
    let first = cat.upgrade_process(version).unwrap().unwrap();
    assert_eq!(first.develop.v2_minor, V2Minor::LATEST);
    // 0.6.0 saved no number.
    let mut old = first.develop;
    old.v2_minor = V2Minor::V2_0;
    old.luma_nr = 30.;
    let saved = cat
        .commit_develop(version, &old, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert!(cat.upgrade_process(version).unwrap().is_none());
    let copy = cat.create_develop_version(id).unwrap();
    assert_eq!(copy.develop.v2_minor, V2Minor::V2_0);
    let snapshot = cat
        .create_snapshot(version, SnapshotSource::Current, "first")
        .unwrap();
    drop(cat);
    let cat = Catalog::open(&db).unwrap();
    let mut new = old.clone();
    new.v2_minor = V2Minor::LATEST;
    for restore in [true, false] {
        cat.commit_develop(version, &new, DevelopAction::Auto)
            .unwrap();
        let entry = if restore {
            cat.restore_history(version, saved.id).unwrap()
        } else {
            cat.restore_snapshot(version, snapshot.id).unwrap()
        };
        assert_eq!(entry.develop, old);
    }
}

#[test]
fn working_space_unknown_or_incompatible_settings_cannot_be_overwritten() {
    let mut edit = DevelopSettings::default();
    edit.upgrade_process();
    edit.set_profile(rpe_core::Profile::Linear);
    edit.set_working_space(rpe_core::color::WorkingSpace::LinearProPhoto);
    let saved = edit.to_json().unwrap();
    verify_unsupported_recipe(saved.replace("linear_prophoto", "future_space"));
    verify_unsupported_recipe(saved.replace(r#""profile":"linear""#, r#""profile":"camera""#));
}

fn verify_unsupported_recipe(future: String) {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("future.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "future");
    let initial = cat.develop_history(version_id).unwrap()[0].id;
    let snapshot = cat
        .create_snapshot(version_id, rpe_catalog::SnapshotSource::Current, "original")
        .unwrap();
    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_versions SET current_develop_json = ?1",
        [&future],
    )
    .unwrap();

    assert!(cat.get(asset_id).is_err());
    assert!(cat.upgrade_process(version_id).is_err());
    assert!(cat.create_develop_version(asset_id).is_err());
    assert!(cat.restore_history(version_id, initial).is_err());
    assert!(cat.restore_snapshot(version_id, snapshot.id).is_err());
    assert!(cat
        .commit_develop(version_id, &DevelopSettings::default(), DevelopAction::Auto)
        .is_err());
    let saved: String = raw
        .query_row(
            "SELECT current_develop_json FROM develop_versions",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, future);
    assert_eq!(cat.develop_history(version_id).unwrap().len(), 1);
}

#[test]
fn process_upgrade_is_atomic_and_reversible_across_reopen() {
    use rpe_catalog::{list_backups, management, peek, BackupReason, SnapshotSource};
    use rpe_core::ProcessVersion;
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("process.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (id, version) = insert(&cat, "opt-in");
    assert!(rpe_catalog::compatibility::needs_process_upgrade(&cat).unwrap());
    let original = DevelopSettings {
        shadows: 73.,
        exposure: 0.8,
        ..Default::default()
    };
    let before = cat
        .commit_develop(version, &original, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    let snapshot = cat
        .create_snapshot(version, SnapshotSource::Current, "legacy")
        .unwrap();
    assert_eq!(peek(&db).unwrap().schema_version, 8);

    let upgrade = cat.upgrade_process(version).unwrap().unwrap();
    assert!(!rpe_catalog::compatibility::needs_process_upgrade(&cat).unwrap());
    assert_eq!(upgrade.action_key, "process_version");
    assert_eq!(
        upgrade.develop,
        DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: rpe_core::V2Minor::LATEST,
            adaptive_tone: true,
            adaptive_tone_version: rpe_core::AdaptiveToneVersion::FixedRecoveryV13,
            edge_demosaic: true,
            spatial_dehaze: true,
            scene_haze: true,
            scene_dehaze: true,
            smooth_vibrance: true,
            float_sharpen: true,
            protect_color_fringes: true,
            preserve_point_colors: true,
            noise_before_local: true,
            signed_color_guide: true,
            balance_xtrans_guide: true,
            align_xtrans_color: true,
            smooth_mottling: true,
            smooth_bayer_shadows: true,
            signed_luminance: true,
            match_xtrans_preview: true,
            smooth_camera_highlights: true,
            smooth_linear_highlights: true,
            dng_lens_correction: true,
            linear_color_adjust: true,
            bounded_sharpen: true,
            smooth_low_bit_edges: true,
            sharpen_before_output: true,
            limit_color_spread: true,
            smooth_color_steps: true,
            smooth_edge_support: true,
            limit_edge_tint: true,
            smooth_halo_guard: true,
            normalize_short_neutral: true,
            profile_xy_white: true,
            ..original.clone()
        }
    );
    assert!(cat.upgrade_process(version).unwrap().is_none());
    assert_eq!(cat.develop_history(version).unwrap().len(), 3);
    assert_eq!(peek(&db).unwrap().schema_version, 10);
    let backups = || {
        list_backups(&db)
            .unwrap()
            .into_iter()
            .filter(|b| b.reason == BackupReason::PreMigration)
            .collect::<Vec<_>>()
    };
    assert_eq!(backups().len(), 1);
    let backup = backups().remove(0).path;
    assert_eq!(peek(&backup).unwrap().schema_version, 8);
    assert_eq!(
        Catalog::open(&backup)
            .unwrap()
            .primary_version(id)
            .unwrap()
            .develop,
        original
    );

    // Undo and redo write full states using the regular settled-edit path.
    cat.commit_develop(version, &original, DevelopAction::Undo)
        .unwrap();
    assert_eq!(cat.primary_version(id).unwrap().develop, original);
    cat.commit_develop(version, &upgrade.develop, DevelopAction::Redo)
        .unwrap();
    drop(cat);
    let (cat, report) = management::open_existing(&db).unwrap();
    assert_eq!(report.migrated_from, None);
    assert!(rpe_catalog::compatibility::newer(&db).is_none());
    assert_eq!(cat.primary_version(id).unwrap().develop, upgrade.develop);
    let copy = cat.create_develop_version(id).unwrap();
    assert_eq!(copy.develop, upgrade.develop);
    assert_eq!(
        cat.restore_history(version, before.id).unwrap().develop,
        original
    );
    assert_eq!(
        cat.restore_history(version, upgrade.id).unwrap().develop,
        upgrade.develop
    );
    assert_eq!(
        cat.restore_snapshot(version, snapshot.id).unwrap().develop,
        original
    );
    assert_eq!(
        cat.active_develop_version(id).unwrap().develop,
        upgrade.develop
    );
    assert_eq!(backups().len(), 1);
    let raw = Connection::open(&db).unwrap();
    let schema: i32 = raw
        .query_row(
            "SELECT schema_version FROM catalog_compatibility",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(schema, 10);
}

#[test]
fn imported_tone_revision_requires_v2_and_survives_reopen_and_restore() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("tone-import.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let mut local = DevelopSettings {
        process_version: rpe_core::ProcessVersion::V2,
        v2_minor: rpe_core::V2Minor::LATEST,
        ..Default::default()
    };
    local.set_adaptive_tone(true);
    assert!(!local.smooth_camera_highlights);
    assert!(!local.smooth_linear_highlights);
    assert!(!local.bounded_sharpen);
    assert!(!local.sharpen_before_output);
    assert!(!local.limit_color_spread);
    assert!(!local.smooth_color_steps);
    assert!(!local.normalize_short_neutral);
    assert!(!local.profile_xy_white);
    let mut invalid = local.clone();
    invalid.process_version = rpe_core::ProcessVersion::V1;
    assert!(cat.insert_asset(&new_asset("invalid", invalid)).is_err());
    assert!(rpe_catalog::compatibility::needs_process_upgrade(&cat).unwrap());
    let asset = cat
        .insert_asset(&new_asset("valid", local.clone()))
        .unwrap();
    assert!(!rpe_catalog::compatibility::needs_process_upgrade(&cat).unwrap());
    let version = cat.primary_version(asset).unwrap().id;
    let initial = cat.develop_history(version).unwrap()[0].id;
    // Pasting an earlier version alters the revision alone.
    assert_eq!(
        local.adaptive_tone_version,
        rpe_core::AdaptiveToneVersion::LocalContrastV13
    );
    let mut joint = local.clone();
    joint.adaptive_tone_version = rpe_core::AdaptiveToneVersion::LocalContrastV4;
    let v4 = cat
        .commit_develop(version, &joint, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(v4.action_key, "adaptive_tone");
    let mut weighted = local.clone();
    weighted.adaptive_tone_version = rpe_core::AdaptiveToneVersion::LocalContrastV3;
    let v3 = cat
        .commit_develop(version, &weighted, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(v3.action_key, "adaptive_tone");
    let mut progressive = local.clone();
    progressive.adaptive_tone_version = rpe_core::AdaptiveToneVersion::LocalContrastV2;
    let saved = cat
        .commit_develop(version, &progressive, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(saved.action_key, "adaptive_tone");
    let mut previous = local.clone();
    previous.adaptive_tone_version = rpe_core::AdaptiveToneVersion::LocalContrast;
    let prior = cat
        .commit_develop(version, &previous, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(prior.action_key, "adaptive_tone");
    let mut legacy = local.clone();
    legacy.adaptive_tone_version = rpe_core::AdaptiveToneVersion::Global;
    let event = cat
        .commit_develop(version, &legacy, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(event.action_key, "adaptive_tone");
    drop(cat);
    let cat = Catalog::open(&db).unwrap();
    assert_eq!(cat.primary_version(asset).unwrap().develop, legacy);
    assert_eq!(
        cat.restore_history(version, prior.id).unwrap().develop,
        previous
    );
    assert_eq!(
        cat.restore_history(version, saved.id).unwrap().develop,
        progressive
    );
    assert_eq!(
        cat.restore_history(version, v3.id).unwrap().develop,
        weighted
    );
    assert_eq!(cat.restore_history(version, v4.id).unwrap().develop, joint);
    assert_eq!(
        cat.restore_history(version, initial).unwrap().develop,
        local
    );
}

#[test]
fn adaptive_tone_and_noise_controls_restore_as_independent_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("tone.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset, version) = insert(&cat, "tone");
    let original = cat.upgrade_process(version).unwrap().unwrap();
    let mut settings = original.develop.clone();
    settings.set_adaptive_tone(false);
    cat.commit_develop(version, &settings, DevelopAction::Auto)
        .unwrap();
    settings.luma_nr = 50.;
    let save = |settings: &DevelopSettings, key| {
        let event = cat
            .commit_develop(version, settings, DevelopAction::Auto)
            .unwrap()
            .unwrap();
        assert_eq!(event.action_key, key);
        event
    };
    save(&settings, "luminance_noise_reduction");
    settings.adaptive_tone = true;
    let tone = save(&settings, "adaptive_tone");
    settings.luma_detail = 70.;
    save(&settings, "luminance_detail");
    settings.luma_contrast = 35.;
    save(&settings, "luminance_contrast");
    drop(cat);

    let cat = Catalog::open(&db).unwrap();
    assert_eq!(cat.primary_version(asset).unwrap().develop, settings);
    let restored = cat.restore_history(version, tone.id).unwrap().develop;
    assert_eq!(restored, tone.develop);
    assert!(restored.adaptive_tone);
    assert_eq!(restored.luma_detail, original.develop.luma_detail);
    assert_eq!(restored.luma_contrast, original.develop.luma_contrast);
}

#[test]
fn process_upgrade_rolls_back_format_and_history_on_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("rollback.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (id, version) = insert(&cat, "rollback");
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER reject_process BEFORE UPDATE ON develop_versions
        BEGIN SELECT RAISE(ABORT, 'fail current update'); END;",
    )
    .unwrap();
    assert!(cat.upgrade_process(version).is_err());
    assert_eq!(rpe_catalog::peek(&db).unwrap().schema_version, 8);
    let schema: i32 = raw
        .query_row(
            "SELECT schema_version FROM catalog_compatibility",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(schema, 8);
    assert_eq!(
        cat.primary_version(id).unwrap().develop,
        DevelopSettings::default()
    );
    assert_eq!(cat.develop_history(version).unwrap().len(), 1);
}

#[test]
fn versioned_import_and_normal_edit_both_guard_against_older_readers() {
    for import in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("persist.rpedb");
        let cat = Catalog::open(&db).unwrap();
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        let id = if import {
            cat.insert_asset(&new_asset("versioned", settings.clone()))
                .unwrap()
        } else {
            let (id, version) = insert(&cat, "working");
            let event = cat
                .commit_develop(version, &settings, DevelopAction::Auto)
                .unwrap()
                .unwrap();
            assert_eq!(event.action_key, "process_version");
            id
        };
        assert_eq!(cat.primary_version(id).unwrap().develop, settings);
        assert_eq!(rpe_catalog::peek(&db).unwrap().schema_version, 10);
    }
}

#[test]
fn first_process_upgrade_requires_a_backup_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("no-backup.rpedb");
    let (cat, _) = rpe_catalog::management::create_catalog(&db).unwrap();
    let (_, version) = insert(&cat, "blocked");
    // Redirect the backup directory to a file without touching existing backups.
    let backups = rpe_catalog::backup::backups_dir(&db);
    if backups.exists() {
        std::fs::rename(&backups, tmp.path().join("scheduled")).unwrap();
    }
    std::fs::write(&backups, b"occupied").unwrap();
    assert!(cat.upgrade_process(version).is_err());
    assert_eq!(rpe_catalog::peek(&db).unwrap().schema_version, 8);
    assert_eq!(cat.develop_history(version).unwrap().len(), 1);
}

#[test]
fn fresh_insert_atomically_creates_primary_sequence_and_imported_baseline() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("fresh.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "fresh");

    let primary = cat.primary_version(asset_id).unwrap();
    assert_eq!(primary.id, version_id);
    assert_eq!(primary.name, "Primary");
    assert!(primary.is_primary);
    assert_eq!(primary.develop, DevelopSettings::default());

    let history = cat.develop_history(version_id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].action_key, "import");
    assert_eq!(history[0].label, "Imported");
    assert!(history[0].created_at.ends_with('Z'));
    let fractional = history[0]
        .created_at
        .split('.')
        .nth(1)
        .and_then(|part| part.strip_suffix('Z'))
        .unwrap();
    assert_eq!(fractional.len(), 3, "timestamp has millisecond precision");

    let raw = Connection::open(&db).unwrap();
    let next: i64 = raw
        .query_row(
            "SELECT next_ordinal FROM develop_version_sequences WHERE asset_id = ?1",
            params![asset_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(next, 2);
    let mut columns = raw.prepare("PRAGMA table_info(assets)").unwrap();
    let columns: Vec<String> = columns
        .query_map([], |row| row.get(1))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(!columns.iter().any(|name| name == "develop_json"));
}

#[test]
fn failed_fresh_insert_rolls_back_asset_and_all_develop_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("fresh-failure.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch(
        r#"CREATE TRIGGER fail_version_insert
           BEFORE INSERT ON develop_versions
           BEGIN SELECT RAISE(ABORT, 'forced version failure'); END;"#,
    )
    .unwrap();

    assert!(cat
        .insert_asset(&new_asset("broken", DevelopSettings::default()))
        .is_err());
    assert_eq!(cat.count().unwrap(), 0);
    for table in [
        "develop_versions",
        "develop_version_sequences",
        "develop_history",
    ] {
        let count: i64 = raw
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table} rolled back");
    }
}

#[test]
fn equal_timestamps_still_order_by_descending_id_and_identical_commits_noop() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("order.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (_, version_id) = insert(&cat, "order");

    let mut settings = DevelopSettings {
        exposure: 0.65,
        ..Default::default()
    };
    let first = cat
        .commit_develop(version_id, &settings, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(first.action_key, "exposure");
    assert_eq!(first.label, "Exposure +0.65");
    assert!(cat
        .commit_develop(version_id, &settings, DevelopAction::Auto)
        .unwrap()
        .is_none());

    settings.contrast = 20.0;
    let second = cat
        .commit_develop(version_id, &settings, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    assert_eq!(second.action_key, "contrast");
    assert_eq!(second.label, "Contrast +20");

    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_history SET created_at = '2026-07-23T12:00:00.000Z' WHERE version_id = ?1",
        params![version_id],
    )
    .unwrap();
    let history = cat.develop_history(version_id).unwrap();
    assert_eq!(history.len(), 3, "baseline plus two changes");
    assert_eq!(history[0].id, second.id);
    assert_eq!(history[1].id, first.id);
    assert!(history.windows(2).all(|pair| pair[0].id > pair[1].id));
}

#[test]
fn commit_failure_rolls_back_history_and_current_together() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("commit-failure.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "commit-failure");
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch(
        r#"CREATE TRIGGER fail_current_update
           BEFORE UPDATE OF current_develop_json ON develop_versions
           BEGIN SELECT RAISE(ABORT, 'forced current failure'); END;"#,
    )
    .unwrap();

    let changed = DevelopSettings {
        exposure: 1.0,
        ..Default::default()
    };
    assert!(cat
        .commit_develop(version_id, &changed, DevelopAction::Auto)
        .is_err());
    assert_eq!(cat.develop_history(version_id).unwrap().len(), 1);
    assert_eq!(
        cat.primary_version(asset_id).unwrap().develop,
        DevelopSettings::default()
    );
}

#[test]
fn restore_appends_repeated_distinct_events_and_restores_complete_state() {
    let cat = Catalog::open_in_memory().unwrap();
    let (asset_id, version_id) = insert(&cat, "restore");
    let baseline = cat.develop_history(version_id).unwrap()[0].clone();

    let complete = DevelopSettings {
        exposure: 0.75,
        crop: Some(Crop {
            x: 0.1,
            y: 0.2,
            width: 0.7,
            height: 0.6,
            angle: 1.25,
        }),
        orientation: Some(Orientation::Rotate90),
        masks: vec![Mask::from_geometry(MaskGeometry::Linear {
            start: [0.1, 0.2],
            end: [0.8, 0.9],
        })],
        ..Default::default()
    };
    cat.commit_develop(version_id, &complete, DevelopAction::ExternalUpdate)
        .unwrap();
    let later = DevelopSettings {
        contrast: 33.0,
        ..complete.clone()
    };
    let later_entry = cat
        .commit_develop(version_id, &later, DevelopAction::Auto)
        .unwrap()
        .unwrap();

    let restored_once = cat.restore_history(version_id, baseline.id).unwrap();
    let restored_twice = cat.restore_history(version_id, baseline.id).unwrap();
    assert!(restored_twice.id > restored_once.id);
    assert_eq!(restored_once.source_history_id, Some(baseline.id));
    assert_eq!(restored_twice.source_history_id, Some(baseline.id));
    assert_eq!(restored_once.label, "Restored: Imported");
    assert_eq!(
        cat.primary_version(asset_id).unwrap().develop,
        baseline.develop
    );

    let history = cat.develop_history(version_id).unwrap();
    assert_eq!(history.len(), 5);
    assert!(history.iter().any(|entry| entry.id == later_entry.id));
    assert_eq!(history[0].id, restored_twice.id);
    assert_eq!(history[1].id, restored_once.id);
}

#[test]
fn cross_version_restore_is_rejected() {
    let cat = Catalog::open_in_memory().unwrap();
    let (_, first_version) = insert(&cat, "first");
    let (_, second_version) = insert(&cat, "second");
    let source = cat.develop_history(first_version).unwrap()[0].id;
    assert!(matches!(
        cat.restore_history(second_version, source),
        Err(CatalogError::DevelopHistoryVersionMismatch { .. })
    ));
    assert_eq!(cat.develop_history(second_version).unwrap().len(), 1);
}

#[test]
fn second_primary_is_rejected_and_asset_removal_cascades_everything() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("constraints.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, _) = insert(&cat, "constraints");
    let raw = Connection::open(&db).unwrap();
    let json = DevelopSettings::default().to_json().unwrap();
    assert!(raw
        .execute(
            r#"INSERT INTO develop_versions
               (asset_id, ordinal, name, name_key, is_primary,
                current_develop_json, created_at)
               VALUES (?1, 2, 'Another', 'another', 1, ?2,
                       '2026-07-23T12:00:00.000Z')"#,
            params![asset_id, json],
        )
        .is_err());

    cat.remove_asset(asset_id).unwrap();
    for table in [
        "assets",
        "develop_versions",
        "develop_version_sequences",
        "develop_history",
    ] {
        let count: i64 = raw
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table} cascaded");
    }
}

#[test]
fn deep_integrity_reports_invalid_history_json_with_asset_id() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("integrity.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (asset_id, version_id) = insert(&cat, "integrity");
    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_history SET develop_json = 'broken' WHERE version_id = ?1",
        params![version_id],
    )
    .unwrap();
    let report = cat.check_deep().unwrap();
    assert!(report.findings.iter().any(|finding| {
        finding.asset_id == Some(asset_id) && finding.message.contains("History")
    }));
}

#[test]
fn large_mask_snapshot_round_trips_and_reports_storage_cost() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("large-mask.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let (_, version_id) = insert(&cat, "large-mask");

    let mut seed = 0x1234_5678_u32;
    let coverage: Vec<f32> = (0..512 * 512)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 24) as f32) / 255.0
        })
        .collect();
    let mut mask = Mask::from_geometry(MaskGeometry::raster_from_coverage(512, 512, &coverage));
    mask.adjustments = LocalAdjustments {
        exposure: 0.5,
        ..Default::default()
    };
    let settings = DevelopSettings {
        masks: vec![mask],
        ..Default::default()
    };
    let started = Instant::now();
    cat.commit_develop(version_id, &settings, DevelopAction::Mask)
        .unwrap();
    let elapsed = started.elapsed();
    drop(cat);

    let bytes = std::fs::metadata(&db).unwrap().len();
    eprintln!("large mask History snapshot: {bytes} bytes, commit {elapsed:?}");
    let reopened = Catalog::open(&db).unwrap();
    // Reading back goes through `DevelopSettings::from_json`, which back-fills
    // each component's anchor to the settings' own crop (#270) — here the
    // full-frame identity, since `settings` has no crop set.
    let mut expected = settings.clone();
    expected.masks[0].components[0].anchor = Some(Crop::default());
    assert_eq!(reopened.primary_version(1).unwrap().develop, expected);
    assert_eq!(reopened.develop_history(version_id).unwrap().len(), 2);
}
