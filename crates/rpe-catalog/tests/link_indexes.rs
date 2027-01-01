//! Deleting a row makes SQLite look for rows that refer to it. A link without an
//! index turns that into a read of the whole table for every deleted row (#529).

use super::common;

use rpe_catalog::{Catalog, DevelopAction, NewAsset};
use rpe_core::DevelopSettings;
use rusqlite::Connection;

fn strings(db: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = db.prepare(sql).unwrap();
    let rows = stmt.query_map([], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// Links that have no index starting with one of their own columns.
fn unindexed_links(db: &Connection) -> Vec<String> {
    let mut missing = Vec::new();
    for table in strings(db, "SELECT name FROM sqlite_master WHERE type = 'table'") {
        // A lone INTEGER PRIMARY KEY is the table's own order, not an index.
        let mut leading = strings(
            db,
            &format!(
                "SELECT name FROM pragma_table_info('{table}') WHERE pk = 1
                 AND (SELECT count(*) FROM pragma_table_info('{table}') WHERE pk > 0) = 1"
            ),
        );
        leading.extend(strings(
            db,
            &format!(
                "SELECT i.name FROM pragma_index_list('{table}') AS l, pragma_index_info(l.name) AS i
                 WHERE i.seqno = 0 AND l.partial = 0 AND i.name IS NOT NULL"
            ),
        ));
        for link in strings(
            db,
            &format!(
                "SELECT group_concat(\"from\") FROM pragma_foreign_key_list('{table}') GROUP BY id"
            ),
        ) {
            if !link
                .split(',')
                .any(|column| leading.iter().any(|l| l == column))
            {
                missing.push(format!("{table}({link})"));
            }
        }
    }
    missing
}

#[test]
fn every_link_between_tables_has_an_index() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("links.rpedb");
    drop(Catalog::open(&path).unwrap());
    let raw = Connection::open(&path).unwrap();
    assert_eq!(unindexed_links(&raw), Vec::<String>::new());

    // A catalog in the current format from before the indexes gets them on open.
    raw.execute_batch(
        "DROP INDEX idx_develop_history_source; DROP INDEX idx_develop_snapshots_source;
         DROP INDEX idx_asset_tags_tag;",
    )
    .unwrap();
    assert_eq!(unindexed_links(&raw).len(), 3);
    drop(Catalog::open(&path).unwrap());
    assert_eq!(unindexed_links(&raw), Vec::<String>::new());
}

#[test]
fn removing_a_photo_removes_only_its_own_history() {
    let catalog = Catalog::open_in_memory().unwrap();
    let mut versions = Vec::new();
    for key in ["gone", "kept"] {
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
        let version = catalog.primary_version(asset).unwrap().id;
        let settings = DevelopSettings {
            exposure: 1.0,
            ..Default::default()
        };
        catalog
            .commit_develop(version, &settings, DevelopAction::Auto)
            .unwrap();
        let first = catalog.develop_history(version).unwrap()[1].id;
        catalog.restore_history(version, first).unwrap();
        versions.push((asset, version));
    }
    let kept = catalog.develop_history(versions[1].1).unwrap();
    assert!(kept[0].source_history_id.is_some());

    catalog.remove_asset(versions[0].0).unwrap();
    assert!(catalog.develop_history(versions[0].1).is_err());
    assert_eq!(catalog.develop_history(versions[1].1).unwrap(), kept);
}

#[test]
fn existing_catalogs_index_folded_filenames_for_shared_original_checks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("existing.rpedb");
    drop(Catalog::open(&path).unwrap());
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch("DROP INDEX idx_assets_folded_filename")
        .unwrap();
    let schema: i64 = raw
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();

    drop(Catalog::open(&path).unwrap());
    let current: i64 = raw
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(schema, current);
    let definition: String = raw
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = 'idx_assets_folded_filename'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(definition.contains("lower(filename)"), "{definition}");
}
