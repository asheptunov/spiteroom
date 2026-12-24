//! One save for many small changes (#529).

use super::common;

use rpe_catalog::{batch, Catalog, Flag, NewAsset};
use rpe_core::DevelopSettings;
use rusqlite::Connection;

fn photo(catalog: &Catalog, n: usize) -> i64 {
    catalog
        .insert_asset(&NewAsset {
            path: format!("/photos/{n}.arw").into(),
            filename: format!("{n}.arw"),
            content_hash: format!("hash-{n}"),
            file_size: 1_000,
            captured_at: None,
            metadata: serde_json::from_str(common::V0_METADATA_JSON).unwrap(),
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap()
}

#[test]
fn a_batch_is_saved_together_and_reaches_other_connections_at_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    let ids = [photo(&catalog, 1), photo(&catalog, 2)];
    let other = Connection::open(&path).unwrap();
    let rated = || -> i64 {
        let sql = "SELECT count(*) FROM assets WHERE rating = 4";
        other.query_row(sql, [], |row| row.get(0)).unwrap()
    };

    batch::begin(&catalog).unwrap();
    for id in ids {
        catalog.set_rating(id, 4).unwrap();
        catalog.set_flag(id, Flag::Pick).unwrap();
        catalog.add_tag(id, "trip").unwrap();
    }
    assert_eq!(rated(), 0);
    batch::commit(&catalog).unwrap();
    assert_eq!(rated(), 2);
    assert_eq!(catalog.tags_for(ids[1]).unwrap(), ["trip"]);
}

#[test]
fn a_lost_batch_reports_an_error_and_the_catalog_still_works() {
    let catalog = Catalog::open_in_memory().unwrap();
    let id = photo(&catalog, 1);
    // No batch is open here, as after an error that made SQLite drop it.
    assert!(batch::commit(&catalog).is_err());
    batch::begin(&catalog).unwrap();
    assert!(batch::begin(&catalog).is_err(), "batches do not nest");
    catalog.set_rating(id, 3).unwrap();
    batch::commit(&catalog).unwrap();
    assert_eq!(catalog.get(id).unwrap().unwrap().cull.rating, 3);
}
