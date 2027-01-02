use super::*;
use crate::Catalog;
#[test]
fn future_file_is_unchanged_and_metadata_is_optional() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("future.rpedb");
    let db = Connection::open(&path)?;
    db.execute_batch("PRAGMA user_version=999;")?;
    drop(db);
    let original = std::fs::read(&path)?;
    assert!(Catalog::open(&path).is_err());
    assert!(crate::management::open_existing(&path).is_err());
    let info = newer(&path).unwrap();
    assert_eq!(info.schema, 999);
    assert_eq!(info.minimum, None);
    assert_eq!(original, std::fs::read(&path)?);
    let db = Connection::open(&path)?;
    db.execute_batch("CREATE TABLE catalog_compatibility(id,format,schema_version,minimum_version,writer_version,writer_kind,writer_commit);
        INSERT INTO catalog_compatibility VALUES(1,1,999,'3.1.0','3.1.1','official','1234567');")?;
    let info = newer(&path).unwrap();
    assert_eq!(info.minimum.as_deref(), Some("3.1.0"));
    assert_eq!(info.writer.as_deref(), Some("3.1.1"));
    assert_eq!(info.kind.as_deref(), Some("official"));
    assert_eq!(info.commit.as_deref(), Some("1234567"));
    db.execute_batch("UPDATE catalog_compatibility SET format=2")?;
    assert_eq!(newer(&path).unwrap().minimum, None);
    Ok(())
}
#[test]
fn opening_preserves_writer_and_writes_are_atomic() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("real.rpedb");
    let cat = Catalog::open(&path)?;
    assert!(newer(&path).is_none());
    cat.conn
        .execute_batch("UPDATE catalog_compatibility SET writer_version='0.1.0'")?;
    drop(cat);
    let cat = Catalog::open(&path)?;
    let writer = || {
        cat.conn
            .query_row(
                "SELECT writer_version FROM catalog_compatibility",
                [],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
    };
    assert_eq!(writer(), "0.1.0");
    cat.conn
        .execute_batch("BEGIN;INSERT INTO collections(name) VALUES('Temporary');ROLLBACK;")?;
    assert_eq!(writer(), "0.1.0");
    crate::collections::create(&cat, "Saved", &[])?;
    assert_eq!(writer(), VERSION);
    Ok(())
}

#[test]
fn baseline_is_explicit() {
    for (schema, minimum) in [BASELINE, V2_BASELINE, V2_2_BASELINE] {
        if let Some(v) = minimum {
            assert!(valid_version(v));
            let parts = |s: &str| {
                s.split('.')
                    .map(|n| n.parse::<u64>().unwrap())
                    .collect::<Vec<_>>()
            };
            assert!(parts(v) > parts("0.5.0") && parts(v) <= parts(VERSION));
        } else {
            assert_eq!(
                VERSION, "0.6.1",
                "record the first release with schema {schema}"
            );
        }
    }
}

#[path = "../../build_kind.rs"]
mod build_kind;
#[test]
fn only_tagged_release_binaries_are_official() {
    let kind = |tag, release, actions, sha| {
        build_kind::classify(tag, "1.2.3", release, actions, Some("abc"), sha)
    };
    assert_eq!(kind(None, true, false, None), Ok("development"));
    assert_eq!(kind(None, true, true, Some("abc")), Ok("development"));
    assert_eq!(
        kind(Some("v1.2.3"), true, true, Some("abc")),
        Ok("official")
    );
    assert!(kind(Some("v1.2.4"), true, true, Some("abc")).is_err());
    assert!(kind(Some("v1.2.3"), true, true, Some("def")).is_err());
    assert!(kind(Some("v1.2.3"), false, true, Some("abc")).is_err());
    assert!(kind(Some("v1.2.3"), true, false, Some("abc")).is_err());
}

#[test]
fn official_upgrade_ceiling_preserves_existing_newer_catalogs() -> Result<()> {
    check_upgrade(8, 9, false)?;
    assert!(matches!(
        check_upgrade(9, 10, false),
        Err(CatalogError::SchemaNotReleased(10))
    ));
    assert!(check_upgrade(10, 11, false).is_err());
    check_upgrade(10, 10, false)?;
    check_upgrade(11, 11, false)?;
    check_upgrade(9, 10, true)?;
    check_upgrade(10, 11, true)?;
    Ok(())
}
