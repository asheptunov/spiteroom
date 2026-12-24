//! Global tag management (#300): `rename_tag`, `delete_tag`, `list_tags`.
//!
//! `rename_tag`'s merge path is the hazard - `tags.name` is `UNIQUE`, so a
//! rename into an already-existing name can't be a plain `UPDATE`; it must
//! repoint `asset_tags` rows and drop the source tag instead.

use super::common;

use rpe_catalog::{Catalog, CatalogError, NewAsset};

fn new_asset(key: &str) -> NewAsset {
    NewAsset {
        path: format!("/photos/{key}.arw").into(),
        filename: format!("{key}.arw"),
        content_hash: format!("hash-{key}"),
        file_size: 1_000,
        captured_at: None,
        metadata: serde_json::from_str(common::V0_METADATA_JSON).unwrap(),
        develop: Default::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    }
}

fn insert(cat: &Catalog, key: &str) -> rpe_catalog::AssetId {
    cat.insert_asset(&new_asset(key)).unwrap()
}

#[test]
fn rename_tag_simple() {
    let cat = Catalog::open_in_memory().unwrap();
    let a = insert(&cat, "a");
    let b = insert(&cat, "b");
    cat.add_tag(a, "wip").unwrap();
    cat.add_tag(b, "wip").unwrap();

    cat.rename_tag("wip", "final").unwrap();

    assert_eq!(cat.tags_for(a).unwrap(), vec!["final".to_string()]);
    assert_eq!(cat.tags_for(b).unwrap(), vec!["final".to_string()]);
    assert_eq!(
        cat.list_tags().unwrap(),
        vec![("final".to_string(), 2)],
        "the old name must be gone, not just unreferenced"
    );
}

#[test]
fn rename_tag_into_existing_merges() {
    let cat = Catalog::open_in_memory().unwrap();
    let only_old = insert(&cat, "only_old");
    let only_target = insert(&cat, "only_target");
    let both = insert(&cat, "both");

    cat.add_tag(only_old, "old").unwrap();
    cat.add_tag(only_target, "target").unwrap();
    cat.add_tag(both, "old").unwrap();
    cat.add_tag(both, "target").unwrap();

    cat.rename_tag("old", "target").unwrap();

    assert_eq!(cat.tags_for(only_old).unwrap(), vec!["target".to_string()]);
    assert_eq!(
        cat.tags_for(only_target).unwrap(),
        vec!["target".to_string()]
    );
    // The asset that had both must end up with target exactly once - no
    // duplicate `asset_tags` row (the (asset_id, tag_id) primary key would
    // reject a literal duplicate, but a bug here could show up as two
    // separate tag rows in a case-sensitivity slip instead).
    assert_eq!(cat.tags_for(both).unwrap(), vec!["target".to_string()]);

    let tags = cat.list_tags().unwrap();
    assert_eq!(
        tags,
        vec![("target".to_string(), 3)],
        "old must be gone entirely and target's count reflects all three assets"
    );
}

#[test]
fn rename_tag_case_only() {
    let cat = Catalog::open_in_memory().unwrap();
    let a = insert(&cat, "a");
    cat.add_tag(a, "portrait").unwrap();

    cat.rename_tag("portrait", "Portrait").unwrap();

    assert_eq!(cat.tags_for(a).unwrap(), vec!["Portrait".to_string()]);
    assert_eq!(cat.list_tags().unwrap(), vec![("Portrait".to_string(), 1)]);
}

#[test]
fn rename_tag_empty_new_is_rejected() {
    let cat = Catalog::open_in_memory().unwrap();
    let a = insert(&cat, "a");
    cat.add_tag(a, "wip").unwrap();

    let err = cat.rename_tag("wip", "   ").unwrap_err();
    assert!(matches!(err, CatalogError::EmptyTagName));
    assert_eq!(cat.tags_for(a).unwrap(), vec!["wip".to_string()]);
}

#[test]
fn rename_tag_missing_source_errors() {
    let cat = Catalog::open_in_memory().unwrap();
    let err = cat.rename_tag("nonexistent", "whatever").unwrap_err();
    assert!(matches!(err, CatalogError::TagNotFound(name) if name == "nonexistent"));
}

#[test]
fn delete_tag_removes_from_all_assets() {
    let cat = Catalog::open_in_memory().unwrap();
    let a = insert(&cat, "a");
    let b = insert(&cat, "b");
    cat.add_tag(a, "wip").unwrap();
    cat.add_tag(a, "keep").unwrap();
    cat.add_tag(b, "wip").unwrap();

    cat.delete_tag("wip").unwrap();

    assert_eq!(cat.tags_for(a).unwrap(), vec!["keep".to_string()]);
    assert!(cat.tags_for(b).unwrap().is_empty());
    assert_eq!(cat.list_tags().unwrap(), vec![("keep".to_string(), 1)]);
}

#[test]
fn delete_tag_missing_errors() {
    let cat = Catalog::open_in_memory().unwrap();
    let err = cat.delete_tag("nonexistent").unwrap_err();
    assert!(matches!(err, CatalogError::TagNotFound(name) if name == "nonexistent"));
}

#[test]
fn list_tags_returns_names_with_counts() {
    let cat = Catalog::open_in_memory().unwrap();
    let a = insert(&cat, "a");
    let b = insert(&cat, "b");
    let c = insert(&cat, "c");
    cat.add_tag(a, "beach").unwrap();
    cat.add_tag(b, "beach").unwrap();
    cat.add_tag(c, "sunset").unwrap();
    cat.add_tag(a, "sunset").unwrap();

    assert_eq!(
        cat.list_tags().unwrap(),
        vec![("beach".to_string(), 2), ("sunset".to_string(), 2)]
    );
}

#[test]
fn list_tags_includes_zero_count_orphans() {
    // `remove_tag` only deletes the join row, leaving the `tags` row itself -
    // list_tags must surface that orphan so the manage-tags UI can offer to
    // clean it up rather than silently hiding it.
    let cat = Catalog::open_in_memory().unwrap();
    let a = insert(&cat, "a");
    cat.add_tag(a, "temp").unwrap();
    cat.remove_tag(a, "temp").unwrap();

    assert_eq!(cat.list_tags().unwrap(), vec![("temp".to_string(), 0)]);
}
