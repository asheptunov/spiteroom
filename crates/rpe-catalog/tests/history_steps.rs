//! Listing Develop History must not read the settings saved in each step (#529).

use super::common;

use rpe_catalog::{
    history_develop, history_steps, Catalog, CatalogError, DevelopAction, HistoryStep, NewAsset,
};
use rpe_core::DevelopSettings;
use rusqlite::{params, Connection};

fn insert(catalog: &Catalog, key: &str) -> i64 {
    let asset = catalog
        .insert_asset(&NewAsset {
            path: format!("/photos/{key}.arw").into(),
            filename: format!("{key}.arw"),
            content_hash: format!("hash-{key}"),
            file_size: 1_000,
            captured_at: None,
            metadata: serde_json::from_str(common::V0_METADATA_JSON).unwrap(),
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    catalog.primary_version(asset).unwrap().id
}

fn expose(catalog: &Catalog, version: i64, exposure: f32) -> DevelopSettings {
    let settings = DevelopSettings {
        exposure,
        ..Default::default()
    };
    catalog
        .commit_develop(version, &settings, DevelopAction::Auto)
        .unwrap()
        .unwrap();
    settings
}

#[test]
fn steps_match_the_full_history_and_each_opens_its_own_settings() {
    let catalog = Catalog::open_in_memory().unwrap();
    let version = insert(&catalog, "photo");
    let other = insert(&catalog, "other");
    expose(&catalog, version, 0.5);
    expose(&catalog, other, 2.0);
    expose(&catalog, version, 1.0);

    let full = catalog.develop_history(version).unwrap();
    let steps = history_steps(&catalog, version).unwrap();
    assert_eq!(steps.len(), 3);
    let expected: Vec<HistoryStep> = full.iter().cloned().map(Into::into).collect();
    assert_eq!(steps, expected);
    for entry in full {
        assert_eq!(
            history_develop(&catalog, version, entry.id).unwrap(),
            entry.develop
        );
        assert!(matches!(
            history_develop(&catalog, other, entry.id),
            Err(CatalogError::DevelopHistoryNotFound(id)) if id == entry.id
        ));
    }
    assert!(matches!(
        history_steps(&catalog, 999),
        Err(CatalogError::DevelopVersionNotFound(999))
    ));
}

#[test]
fn listing_steps_never_decodes_their_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    let version = insert(&catalog, "photo");
    let newest = expose(&catalog, version, 0.5);
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE develop_history SET develop_json = 'broken'
             WHERE id = (SELECT MIN(id) FROM develop_history WHERE version_id = ?1)",
            params![version],
        )
        .unwrap();

    assert!(catalog.develop_history(version).is_err());
    let steps = history_steps(&catalog, version).unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(
        history_develop(&catalog, version, steps[0].id).unwrap(),
        newest
    );
    assert!(history_develop(&catalog, version, steps[1].id).is_err());
}

/// Times the History list of a real catalog: `RPE_HISTORY_CATALOG` names a copy
/// and `RPE_HISTORY_VERSION` a Develop version in it. Prints, never judges.
#[cfg(not(all(target_os = "ios", target_abi = "sim")))]
#[test]
fn report_listing_time_for_a_given_catalog() {
    let (Some(path), Ok(version)) = (
        std::env::var_os("RPE_HISTORY_CATALOG"),
        std::env::var("RPE_HISTORY_VERSION"),
    ) else {
        return;
    };
    let catalog = Catalog::open(&path).unwrap();
    let started = std::time::Instant::now();
    let steps = history_steps(&catalog, version.parse().unwrap()).unwrap();
    println!("{} steps listed in {:?}", steps.len(), started.elapsed());
}
