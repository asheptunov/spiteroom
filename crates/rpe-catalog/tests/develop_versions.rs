//! Alternative Develop version CRUD, ordering, isolation, and hazard coverage
//! (#276): create/select/rename/delete an alternative version, the active
//! (selected) version mapping, and the retargeted `ASSET_FROM` join it drives.

use super::common;

use rpe_catalog::{Catalog, CatalogError, DevelopAction, NewAsset};
use rpe_core::DevelopSettings;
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

fn insert(cat: &Catalog, key: &str) -> i64 {
    cat.insert_asset(&new_asset(key, DevelopSettings::default()))
        .unwrap()
}

#[test]
fn fresh_asset_selects_primary_and_has_one_version() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "fresh");

    let active = cat.active_develop_version(asset_id).unwrap();
    let primary = cat.primary_version(asset_id).unwrap();
    assert_eq!(active, primary);
    assert!(active.is_primary);
    assert_eq!(active.ordinal, 1);

    let versions = cat.develop_versions(asset_id).unwrap();
    assert_eq!(versions, vec![primary]);

    let asset = cat.get(asset_id).unwrap().unwrap();
    assert_eq!(asset.versions.version_count, 1);
    assert_eq!(asset.versions.active_version_id, active.id);
    assert_eq!(asset.versions.active_version_name, "Primary");
    assert!(asset.versions.active_is_primary);
    assert_eq!(asset.versions.active_ordinal, 1);
}

#[test]
fn create_copies_current_state_not_history_or_snapshots_and_selects_the_new_version() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "create");
    let primary = cat.primary_version(asset_id).unwrap();

    let edited = DevelopSettings {
        exposure: 0.8,
        ..Default::default()
    };
    cat.commit_develop(primary.id, &edited, DevelopAction::ExternalUpdate)
        .unwrap();
    cat.create_snapshot(
        primary.id,
        rpe_catalog::SnapshotSource::Current,
        "before alt",
    )
    .unwrap();

    let created = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(created.name, "Version 2");
    assert!(!created.is_primary);
    assert_eq!(created.ordinal, 2);
    assert_eq!(created.develop, edited, "copies current Develop state");

    // The new version is now selected.
    let active = cat.active_develop_version(asset_id).unwrap();
    assert_eq!(active.id, created.id);

    // History contains exactly one baseline entry, not the source's history.
    let history = cat.develop_history(created.id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].action_key, "create_version");
    assert_eq!(history[0].label, "Created from Primary");
    assert_eq!(history[0].develop, edited);

    // No snapshots copied.
    assert!(cat.develop_snapshots(created.id).unwrap().is_empty());

    // Source version and its own history/snapshots are untouched.
    assert_eq!(cat.develop_history(primary.id).unwrap().len(), 2);
    assert_eq!(cat.develop_snapshots(primary.id).unwrap().len(), 1);
    assert_eq!(cat.primary_version(asset_id).unwrap().develop, edited);

    let versions = cat.develop_versions(asset_id).unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].id, primary.id, "Primary sorts first");
    assert_eq!(versions[1].id, created.id);

    let asset = cat.get(asset_id).unwrap().unwrap();
    assert_eq!(asset.versions.version_count, 2);
    assert_eq!(asset.versions.active_version_id, created.id);
    assert!(!asset.versions.active_is_primary);
}

#[test]
fn create_from_a_non_primary_active_version_labels_its_own_source() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "chain");
    let second = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(second.name, "Version 2");

    let third = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(third.name, "Version 3", "ordinal keeps advancing");
    let history = cat.develop_history(third.id).unwrap();
    assert_eq!(history[0].label, "Created from Version 2");
}

#[test]
fn ordinal_is_monotonic_and_never_reused_after_delete() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "ordinals");

    let v2 = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(v2.ordinal, 2);
    cat.delete_develop_version(asset_id, v2.id).unwrap();

    let v3 = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(
        v3.ordinal, 3,
        "ordinal 2 must not be reused after deleting it"
    );
    assert_eq!(v3.name, "Version 3");
}

#[test]
fn default_and_renamed_collisions_get_deterministic_suffixes_case_and_unicode_insensitively() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "names");

    // Manually claim the default name "Version 2" via rename so the next
    // create()'s default name collides.
    let alt = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(alt.name, "Version 2");
    let renamed_primary = cat
        .rename_develop_version(
            asset_id,
            cat.primary_version(asset_id).unwrap().id,
            "VERSION 3",
        )
        .unwrap();
    assert_eq!(renamed_primary.name, "VERSION 3");

    // create_develop_version's default name would be "Version 3" (ordinal 3
    // is next), colliding case-insensitively with "VERSION 3" on Primary.
    let third = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(third.name, "Version 3 (2)");

    // Explicit rename collisions also get the lowest available suffix.
    let renamed = cat
        .rename_develop_version(asset_id, alt.id, "  version 3  ")
        .unwrap();
    assert_eq!(renamed.name, "version 3 (3)");

    // Unicode case-folding: "İ" (U+0130 LATIN CAPITAL LETTER I WITH DOT ABOVE)
    // lowercases to "i̇" (i + combining dot above) under Rust's full Unicode
    // `to_lowercase`, matching the exact normalization `unique_snapshot_name`
    // already relies on for snapshot names (#275).
    let renamed_unicode = cat
        .rename_develop_version(asset_id, third.id, "İstanbul")
        .unwrap();
    assert_eq!(renamed_unicode.name, "İstanbul");
    let collide_unicode = cat
        .rename_develop_version(asset_id, alt.id, "i̇stanbul")
        .unwrap();
    assert_eq!(
        collide_unicode.name, "i̇stanbul (2)",
        "İ and i̇ share a name_key under Unicode lowercasing"
    );
}

#[test]
fn rename_to_the_same_name_key_is_a_noop_that_does_not_replace_the_row() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "rename-noop");
    let primary = cat.primary_version(asset_id).unwrap();

    let unchanged = cat
        .rename_develop_version(asset_id, primary.id, "  primary  ")
        .unwrap();
    assert_eq!(
        unchanged, primary,
        "trim+lowercase self-collision is a noop"
    );
}

#[test]
fn renaming_primary_never_changes_is_primary_and_primary_is_undeletable() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "primary-rules");
    let primary = cat.primary_version(asset_id).unwrap();

    let renamed = cat
        .rename_develop_version(asset_id, primary.id, "My Primary")
        .unwrap();
    assert!(renamed.is_primary, "renaming Primary keeps the flag");
    assert_eq!(renamed.name, "My Primary");

    assert!(matches!(
        cat.delete_develop_version(asset_id, primary.id),
        Err(CatalogError::CannotDeletePrimaryVersion(id)) if id == primary.id
    ));
    // No mutation: still present, unchanged.
    assert_eq!(cat.develop_versions(asset_id).unwrap().len(), 1);
    assert_eq!(cat.primary_version(asset_id).unwrap().name, "My Primary");
}

#[test]
fn deleting_primary_promotes_explicit_survivor_and_preserves_other_versions() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "remove-primary");
    let source_path = cat.get(asset_id).unwrap().unwrap().path;
    let primary = cat.primary_version(asset_id).unwrap();
    let survivor = cat.create_develop_version(asset_id).unwrap();
    let other = cat.create_develop_version(asset_id).unwrap();
    let survivor_edit = DevelopSettings {
        exposure: 1.25,
        ..Default::default()
    };
    cat.commit_develop(survivor.id, &survivor_edit, DevelopAction::ExternalUpdate)
        .unwrap();
    cat.create_snapshot(
        survivor.id,
        rpe_catalog::SnapshotSource::Current,
        "survivor marker",
    )
    .unwrap();
    cat.select_develop_version(asset_id, primary.id).unwrap();
    cat.delete_develop_version_with_primary(
        asset_id,
        primary.id,
        Some(primary.ordinal),
        Some((survivor.id, survivor.ordinal)),
    )
    .unwrap();

    let promoted = cat.primary_version(asset_id).unwrap();
    assert_eq!(promoted.id, survivor.id);
    assert_eq!(
        promoted.ordinal, 2,
        "promotion preserves immutable creation order"
    );
    assert_eq!(promoted.develop, survivor_edit);
    assert_eq!(
        cat.active_develop_version(asset_id).unwrap().id,
        survivor.id
    );
    assert!(matches!(
        cat.develop_history(primary.id),
        Err(CatalogError::DevelopVersionNotFound(id)) if id == primary.id
    ));
    assert_eq!(cat.develop_history(survivor.id).unwrap().len(), 2);
    assert_eq!(cat.develop_snapshots(survivor.id).unwrap().len(), 1);
    assert!(cat
        .develop_versions(asset_id)
        .unwrap()
        .iter()
        .any(|v| v.id == other.id));
    assert_eq!(cat.get(asset_id).unwrap().unwrap().path, source_path);
}

#[test]
fn primary_delete_requires_a_valid_survivor_and_final_version_is_refused() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "remove-primary-guards");
    let primary = cat.primary_version(asset_id).unwrap();
    assert!(matches!(
        cat.delete_develop_version_with_primary(asset_id, primary.id, Some(primary.ordinal), None),
        Err(CatalogError::CannotDeleteFinalDevelopVersion)
    ));
    assert_eq!(cat.primary_version(asset_id).unwrap().id, primary.id);

    let alternative = cat.create_develop_version(asset_id).unwrap();
    assert!(matches!(
        cat.delete_develop_version_with_primary(
            asset_id,
            primary.id,
            None,
            Some((alternative.id, alternative.ordinal))
        ),
        Err(CatalogError::DevelopVersionChanged(id)) if id == primary.id
    ));
    assert!(matches!(
        cat.delete_develop_version_with_primary(
            asset_id,
            primary.id,
            Some(primary.ordinal),
            Some((alternative.id, alternative.ordinal + 1))
        ),
        Err(CatalogError::InvalidPrimaryReplacement)
    ));
    assert!(matches!(
        cat.delete_develop_version_with_primary(asset_id, primary.id, Some(primary.ordinal), None),
        Err(CatalogError::CannotDeletePrimaryVersion(id)) if id == primary.id
    ));
    let foreign_asset = insert(&cat, "remove-primary-foreign");
    let foreign = cat.create_develop_version(foreign_asset).unwrap();
    assert!(matches!(
        cat.delete_develop_version_with_primary(
            asset_id,
            primary.id,
            Some(primary.ordinal),
            Some((foreign.id, foreign.ordinal))
        ),
        Err(CatalogError::InvalidPrimaryReplacement)
    ));
    cat.delete_develop_version_with_primary(
        asset_id,
        primary.id,
        Some(primary.ordinal),
        Some((alternative.id, alternative.ordinal)),
    )
    .unwrap();
    assert!(matches!(
        cat.delete_develop_version_with_primary(
            asset_id,
            alternative.id,
            Some(alternative.ordinal),
            None,
        ),
        Err(CatalogError::CannotDeleteFinalDevelopVersion)
    ));
    assert_eq!(cat.primary_version(asset_id).unwrap().id, alternative.id);
}

#[test]
fn deleting_primary_preserves_a_different_active_survivor() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "remove-primary-active-alt");
    let primary = cat.primary_version(asset_id).unwrap();
    let replacement = cat.create_develop_version(asset_id).unwrap();
    let active = cat.create_develop_version(asset_id).unwrap();

    cat.delete_develop_version_with_primary(
        asset_id,
        primary.id,
        Some(primary.ordinal),
        Some((replacement.id, replacement.ordinal)),
    )
    .unwrap();

    assert_eq!(cat.primary_version(asset_id).unwrap().id, replacement.id);
    assert_eq!(cat.active_develop_version(asset_id).unwrap().id, active.id);
}

#[test]
fn stale_primary_prompt_cannot_delete_reused_version_id_after_two_promotions() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "primary-prompt-aba");
    let original_primary = cat.primary_version(asset_id).unwrap();
    let second = cat.create_develop_version(asset_id).unwrap();
    let other = cat.create_develop_version(asset_id).unwrap();
    let high_primary = cat.create_develop_version(asset_id).unwrap();
    let stale_target_id = high_primary.id;
    let stale_target_ordinal = high_primary.ordinal;

    cat.delete_develop_version_with_primary(
        asset_id,
        original_primary.id,
        Some(original_primary.ordinal),
        Some((high_primary.id, high_primary.ordinal)),
    )
    .unwrap();
    cat.delete_develop_version_with_primary(
        asset_id,
        high_primary.id,
        Some(high_primary.ordinal),
        Some((second.id, second.ordinal)),
    )
    .unwrap();
    let reused = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(
        reused.id, stale_target_id,
        "SQLite reused the deleted row id"
    );
    assert_ne!(reused.ordinal, stale_target_ordinal);
    cat.delete_develop_version_with_primary(
        asset_id,
        second.id,
        Some(second.ordinal),
        Some((reused.id, reused.ordinal)),
    )
    .unwrap();

    assert!(matches!(
        cat.delete_develop_version_with_primary(
            asset_id,
            stale_target_id,
            Some(stale_target_ordinal),
            Some((other.id, other.ordinal))
        ),
        Err(CatalogError::DevelopVersionChanged(id)) if id == stale_target_id
    ));
    assert_eq!(cat.primary_version(asset_id).unwrap().id, reused.id);
    assert!(cat
        .develop_versions(asset_id)
        .unwrap()
        .iter()
        .any(|v| v.id == other.id));
}

#[test]
fn deleting_the_active_alternative_reselects_primary() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "delete-active");
    let alt = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(cat.active_develop_version(asset_id).unwrap().id, alt.id);

    cat.delete_develop_version(asset_id, alt.id).unwrap();

    let active = cat.active_develop_version(asset_id).unwrap();
    assert!(
        active.is_primary,
        "deleting the active alt reselects Primary"
    );
    assert_eq!(cat.develop_versions(asset_id).unwrap().len(), 1);
}

#[test]
fn deleting_a_non_active_alternative_leaves_the_current_selection_untouched() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "delete-inactive");
    let alt1 = cat.create_develop_version(asset_id).unwrap();
    let alt2 = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(cat.active_develop_version(asset_id).unwrap().id, alt2.id);

    // Switch selection to Primary, then delete the never-selected alt1.
    let primary_id = cat.primary_version(asset_id).unwrap().id;
    cat.select_develop_version(asset_id, primary_id).unwrap();
    cat.delete_develop_version(asset_id, alt1.id).unwrap();

    let active = cat.active_develop_version(asset_id).unwrap();
    assert_eq!(
        active.id, primary_id,
        "selection untouched by unrelated delete"
    );
    let remaining = cat.develop_versions(asset_id).unwrap();
    assert_eq!(remaining.len(), 2);
    assert!(remaining.iter().any(|v| v.id == alt2.id));
    assert!(!remaining.iter().any(|v| v.id == alt1.id));
}

#[test]
fn switching_selection_creates_no_history_entry() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "switch-no-history");
    let primary = cat.primary_version(asset_id).unwrap();
    let alt = cat.create_develop_version(asset_id).unwrap();
    let history_len_before = cat.develop_history(primary.id).unwrap().len();

    cat.select_develop_version(asset_id, primary.id).unwrap();
    cat.select_develop_version(asset_id, alt.id).unwrap();
    cat.select_develop_version(asset_id, primary.id).unwrap();

    assert_eq!(
        cat.develop_history(primary.id).unwrap().len(),
        history_len_before,
        "selection changes are not Develop-state changes"
    );
}

#[test]
fn selection_persists_across_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("persist.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let asset_id = insert(&cat, "persist");
    let alt = cat.create_develop_version(asset_id).unwrap();
    drop(cat);

    let reopened = Catalog::open(&db).unwrap();
    let active = reopened.active_develop_version(asset_id).unwrap();
    assert_eq!(active.id, alt.id, "selection survives a reopen");
}

#[test]
fn cross_asset_select_rename_delete_are_rejected_and_mutate_nothing() {
    let cat = Catalog::open_in_memory().unwrap();
    let a = insert(&cat, "asset-a");
    let b = insert(&cat, "asset-b");
    let b_version = cat.primary_version(b).unwrap().id;

    assert!(matches!(
        cat.select_develop_version(a, b_version),
        Err(CatalogError::DevelopVersionAssetMismatch { version_id, requested_asset_id, actual_asset_id })
            if version_id == b_version && requested_asset_id == a && actual_asset_id == b
    ));
    assert_eq!(cat.active_develop_version(a).unwrap().asset_id, a);

    assert!(matches!(
        cat.rename_develop_version(a, b_version, "hijacked"),
        Err(CatalogError::DevelopVersionAssetMismatch { .. })
    ));
    assert_eq!(cat.primary_version(b).unwrap().name, "Primary");

    assert!(matches!(
        cat.delete_develop_version(a, b_version),
        Err(CatalogError::DevelopVersionAssetMismatch { .. })
    ));
    assert_eq!(cat.develop_versions(b).unwrap().len(), 1);
}

#[test]
fn unknown_version_id_reports_not_found_not_mismatch() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "unknown-version");
    let bogus = 999_999_i64;

    assert!(matches!(
        cat.select_develop_version(asset_id, bogus),
        Err(CatalogError::DevelopVersionNotFound(id)) if id == bogus
    ));
    assert!(matches!(
        cat.rename_develop_version(asset_id, bogus, "x"),
        Err(CatalogError::DevelopVersionNotFound(id)) if id == bogus
    ));
    assert!(matches!(
        cat.delete_develop_version(asset_id, bogus),
        Err(CatalogError::DevelopVersionNotFound(id)) if id == bogus
    ));
}

#[test]
fn unknown_asset_id_reports_asset_not_found() {
    let cat = Catalog::open_in_memory().unwrap();
    let bogus = 999_999_i64;
    assert!(matches!(
        cat.active_develop_version(bogus),
        Err(CatalogError::AssetNotFound(id)) if id == bogus
    ));
    assert!(matches!(
        cat.develop_versions(bogus),
        Err(CatalogError::AssetNotFound(id)) if id == bogus
    ));
    assert!(matches!(
        cat.create_develop_version(bogus),
        Err(CatalogError::AssetNotFound(id)) if id == bogus
    ));
}

#[test]
fn deleting_the_whole_asset_cascades_every_version_history_snapshot_and_active_mapping() {
    let db_dir = tempfile::tempdir().unwrap();
    let db = db_dir.path().join("cascade.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let asset_id = insert(&cat, "cascade");
    let alt = cat.create_develop_version(asset_id).unwrap();
    cat.create_snapshot(alt.id, rpe_catalog::SnapshotSource::Current, "snap")
        .unwrap();

    cat.remove_asset(asset_id).unwrap();

    let raw = Connection::open(&db).unwrap();
    for table in [
        "develop_versions",
        "develop_version_sequences",
        "develop_history",
        "develop_snapshots",
        "asset_active_versions",
    ] {
        let count: i64 = raw
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table} cascaded on asset delete");
    }
}

#[test]
fn ordering_is_primary_first_then_ordinal_ascending_stable_under_renames_and_equal_timestamps() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("ordering.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let asset_id = insert(&cat, "ordering");
    let v2 = cat.create_develop_version(asset_id).unwrap();
    let v3 = cat.create_develop_version(asset_id).unwrap();

    // Rename so names no longer sort the same as ordinals.
    cat.rename_develop_version(asset_id, v3.id, "Aaa first alphabetically")
        .unwrap();

    // Force identical created_at timestamps to prove ordering isn't
    // timestamp-derived.
    let raw = Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE develop_versions SET created_at = '2026-07-23T12:00:00.000Z' WHERE asset_id = ?1",
        params![asset_id],
    )
    .unwrap();

    let versions = cat.develop_versions(asset_id).unwrap();
    assert_eq!(versions.len(), 3);
    assert!(versions[0].is_primary, "Primary always sorts first");
    assert_eq!(versions[1].id, v2.id, "then ordinal 2");
    assert_eq!(versions[2].id, v3.id, "then ordinal 3, despite its name");
    assert!(versions[1].ordinal < versions[2].ordinal);
}

#[test]
fn active_version_drives_asset_develop_and_is_edited_independently_per_version() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "is-edited");
    let primary = cat.primary_version(asset_id).unwrap();

    // Edit Primary, then branch an alternative from it and reset the
    // alternative back to identity — the two versions diverge.
    let edited = DevelopSettings {
        exposure: 1.2,
        ..Default::default()
    };
    cat.commit_develop(primary.id, &edited, DevelopAction::ExternalUpdate)
        .unwrap();
    let alt = cat.create_develop_version(asset_id).unwrap();
    assert!(
        alt.develop.exposure != 0.0,
        "alt copied Primary's edited state"
    );
    cat.commit_develop(alt.id, &DevelopSettings::default(), DevelopAction::Reset)
        .unwrap();

    // Active = alt (just created/selected): unedited.
    let asset = cat.get(asset_id).unwrap().unwrap();
    assert_eq!(asset.develop, DevelopSettings::default());
    assert!(!asset.is_edited(), "active alt is reset to identity");

    // Switch active back to Primary: edited.
    cat.select_develop_version(asset_id, primary.id).unwrap();
    let asset = cat.get(asset_id).unwrap().unwrap();
    assert_eq!(asset.develop, edited);
    assert!(asset.is_edited(), "active Primary is still edited");
}

#[test]
fn two_versions_never_duplicate_the_asset_row_in_query_results() {
    let cat = Catalog::open_in_memory().unwrap();
    let asset_id = insert(&cat, "no-dup");
    cat.create_develop_version(asset_id).unwrap();
    cat.create_develop_version(asset_id).unwrap();

    assert_eq!(cat.count().unwrap(), 1);
    let all = cat.all_assets().unwrap();
    assert_eq!(
        all.len(),
        1,
        "ASSET_FROM must yield exactly one row per asset"
    );
    assert_eq!(all[0].id, asset_id);

    let spec = rpe_catalog::QuerySpec::default();
    let queried = cat.query(&spec).unwrap();
    assert_eq!(queried.len(), 1);
}

#[test]
fn create_failure_leaves_no_orphaned_ordinal_version_row_or_active_mapping_change() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("create-failure.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let asset_id = insert(&cat, "create-failure");
    let primary_id = cat.primary_version(asset_id).unwrap().id;

    // Force a failure after the version insert (which consumes the ordinal)
    // but before the transaction commits, by rejecting the History insert.
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch(
        r#"CREATE TRIGGER fail_version_history_insert
           BEFORE INSERT ON develop_history
           WHEN NEW.action_key = 'create_version'
           BEGIN SELECT RAISE(ABORT, 'forced create-version failure'); END;"#,
    )
    .unwrap();

    assert!(cat.create_develop_version(asset_id).is_err());

    // Nothing partial persisted: still exactly one version (Primary), the
    // sequence's next_ordinal is back to (never advanced past) 2, and the
    // active mapping still points at Primary.
    assert_eq!(cat.develop_versions(asset_id).unwrap().len(), 1);
    let next_ordinal: i64 = raw
        .query_row(
            "SELECT next_ordinal FROM develop_version_sequences WHERE asset_id = ?1",
            params![asset_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        next_ordinal, 2,
        "the consumed ordinal must roll back with the rest of the transaction"
    );
    assert_eq!(cat.active_develop_version(asset_id).unwrap().id, primary_id);

    // A subsequent, unobstructed create still works and gets ordinal 2 (not
    // 3), proving nothing was silently consumed by the failed attempt.
    raw.execute_batch("DROP TRIGGER fail_version_history_insert;")
        .unwrap();
    drop(raw);
    let created = cat.create_develop_version(asset_id).unwrap();
    assert_eq!(created.ordinal, 2);
}

#[test]
fn delete_failure_leaves_selection_and_versions_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("delete-failure.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let asset_id = insert(&cat, "delete-failure");
    let alt = cat.create_develop_version(asset_id).unwrap();

    // Force the DELETE itself to fail after the active-mapping update already
    // ran within the same transaction, proving the whole transaction rolls
    // back together rather than leaving the mapping repointed at Primary
    // while the doomed-to-be-deleted version row still exists.
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch(
        r#"CREATE TRIGGER fail_version_delete
           BEFORE DELETE ON develop_versions
           BEGIN SELECT RAISE(ABORT, 'forced delete failure'); END;"#,
    )
    .unwrap();

    assert!(cat.delete_develop_version(asset_id, alt.id).is_err());

    // Nothing changed: the mapping update must have rolled back together with
    // the failed delete, so the alt is still selected and still exists.
    assert_eq!(cat.develop_versions(asset_id).unwrap().len(), 2);
    assert_eq!(cat.active_develop_version(asset_id).unwrap().id, alt.id);
}

#[test]
fn deep_integrity_reports_orphaned_and_missing_active_version_mappings() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("orphan.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let dangling_asset = insert(&cat, "dangling");
    let missing_asset = insert(&cat, "missing-mapping");

    // Bypass the API entirely: point `dangling_asset`'s mapping at a
    // version_id that doesn't exist, and delete `missing_asset`'s mapping row
    // outright (foreign_keys is OFF on this raw connection so both are
    // allowed to land, simulating on-disk corruption rather than an API bug).
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
    raw.execute(
        "UPDATE asset_active_versions SET version_id = 999999 WHERE asset_id = ?1",
        params![dangling_asset],
    )
    .unwrap();
    raw.execute(
        "DELETE FROM asset_active_versions WHERE asset_id = ?1",
        params![missing_asset],
    )
    .unwrap();
    drop(raw);

    let report = cat.check_deep().unwrap();
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.asset_id == Some(dangling_asset)
                && f.message
                    .contains("doesn't exist or belongs to a different asset")),
        "a dangling active-version mapping must be a reported integrity error: {:?}",
        report.findings
    );
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.asset_id == Some(missing_asset)
                && f.message.contains("no active Develop version mapping")),
        "a missing active-version mapping must be a reported integrity error: {:?}",
        report.findings
    );

    // Ordinary query paths must not panic and must not silently produce wrong
    // data for the *other*, healthy asset — the dangling/missing rows simply
    // vanish from the inner-joined view (a safe, non-corrupting outcome) while
    // the deep check above is what actually surfaces the fault.
    let healthy = insert(&cat, "healthy");
    let all = cat.all_assets().unwrap();
    assert!(all.iter().any(|a| a.id == healthy));
    assert!(
        !all.iter().any(|a| a.id == dangling_asset),
        "an asset with a dangling mapping is excluded, not returned with wrong data"
    );
    assert!(!all.iter().any(|a| a.id == missing_asset));
}

#[test]
fn broken_active_mapping_surfaces_a_diagnosable_error_not_asset_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("broken-mapping.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let asset_id = insert(&cat, "broken-mapping");

    // The asset itself is present and fine; only its active-version mapping
    // is gone (on-disk corruption, not reachable through the API).
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
    raw.execute(
        "DELETE FROM asset_active_versions WHERE asset_id = ?1",
        params![asset_id],
    )
    .unwrap();
    drop(raw);

    // Every accessor that resolves the active version must say so clearly —
    // not claim the (perfectly real) asset doesn't exist, and not leak a raw
    // rusqlite "query returned no rows" error.
    assert!(matches!(
        cat.active_develop_version(asset_id),
        Err(CatalogError::NoActiveDevelopVersion(id)) if id == asset_id
    ));
    assert!(matches!(
        cat.create_develop_version(asset_id),
        Err(CatalogError::NoActiveDevelopVersion(id)) if id == asset_id
    ));

    // create_develop_version must not have partially mutated anything despite
    // the broken mapping: still exactly one (Primary) version, sequence
    // untouched.
    assert_eq!(cat.develop_versions(asset_id).unwrap().len(), 1);

    // delete_develop_version on a (non-Primary, so reachable) version also
    // reports the same typed error rather than an opaque one, when it reaches
    // the point of consulting the (missing) active mapping. Create an
    // alternative through raw SQL directly (bypassing the API, since the
    // catalog API itself can't create one while the mapping is broken) to
    // exercise that specific path.
    let raw = Connection::open(&db).unwrap();
    let primary_id: i64 = raw
        .query_row(
            "SELECT id FROM develop_versions WHERE asset_id = ?1 AND is_primary = 1",
            params![asset_id],
            |row| row.get(0),
        )
        .unwrap();
    let json = DevelopSettings::default().to_json().unwrap();
    raw.execute(
        r#"INSERT INTO develop_versions
           (asset_id, ordinal, name, name_key, is_primary, current_develop_json, created_at)
           VALUES (?1, 2, 'Alt', 'alt', 0, ?2, '2026-07-23T12:00:00.000Z')"#,
        params![asset_id, json],
    )
    .unwrap();
    let alt_id = raw.last_insert_rowid();
    drop(raw);

    assert!(matches!(
        cat.delete_develop_version(asset_id, alt_id),
        Err(CatalogError::NoActiveDevelopVersion(id)) if id == asset_id
    ));
    // Nothing was deleted: the alt version and Primary both remain.
    assert_eq!(cat.develop_versions(asset_id).unwrap().len(), 2);
    let _ = primary_id;
}

#[test]
fn prepared_paste_rejects_relinked_or_reselected_destination_atomically() {
    let cat = Catalog::open_in_memory().unwrap();
    let first = insert(&cat, "prepared-paste-first");
    let second = insert(&cat, "prepared-paste-second");
    let version = cat.active_develop_version(first).unwrap();
    let before = version.develop;
    let history = cat.develop_history(version.id).unwrap();
    let proposed = DevelopSettings {
        exposure: 0.8,
        ..before.clone()
    };
    for relink in [true, false] {
        let a = cat.develop_paste_target(first).unwrap();
        let b = cat.develop_paste_target(second).unwrap();
        if relink {
            cat.relink_path(second, std::path::Path::new("/photos/moved.arw"))
                .unwrap();
        } else {
            cat.create_develop_version(second).unwrap();
        }
        assert!(matches!(
            cat.commit_prepared_develop_paste(&[(a, proposed.clone()), (b, proposed.clone())]),
            Err(CatalogError::DevelopPasteChanged)
        ));
        let version = cat.active_develop_version(first).unwrap();
        assert_eq!(version.develop, before);
        assert_eq!(cat.develop_history(version.id).unwrap(), history);
    }
}

#[test]
fn version_from_history_leaves_source_and_active_state_untouched_on_invalid_owner() {
    let catalog = Catalog::open_in_memory().unwrap();
    let asset = insert(&catalog, "derive");
    let other = insert(&catalog, "other");
    let primary = catalog.primary_version(asset).unwrap();
    let origin = catalog.develop_history(primary.id).unwrap()[0].id;
    let edited = DevelopSettings {
        exposure: 1.0,
        ..Default::default()
    };
    catalog
        .commit_develop(primary.id, &edited, DevelopAction::Auto)
        .unwrap();
    assert!(rpe_catalog::create_version_from_history(&catalog, other, primary.id, origin).is_err());
    assert_eq!(catalog.develop_versions(other).unwrap().len(), 1);
    let alternate =
        rpe_catalog::create_version_from_history(&catalog, asset, primary.id, origin).unwrap();
    assert_eq!(alternate.develop, primary.develop);
    assert_eq!(
        catalog.active_develop_version(asset).unwrap().id,
        alternate.id
    );
    assert_eq!(catalog.primary_version(asset).unwrap().develop, edited);
    assert_eq!(catalog.develop_history(primary.id).unwrap().len(), 2);
    let metadata = rpe_catalog::version_names(&catalog, asset).unwrap();
    assert_eq!(
        metadata
            .iter()
            .map(|version| version.id)
            .collect::<Vec<_>>(),
        [primary.id, alternate.id]
    );
    assert_eq!(
        rpe_catalog::version_reference(&catalog, asset, primary.id)
            .unwrap()
            .1,
        edited
    );
}
