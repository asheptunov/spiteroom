//! Import tracking (#77): each import run is recorded as an event
//! (`Catalog::begin_import`/`list_imports`/`count_untracked`), and every
//! asset a run catalogues points at it. Covers the store-level API directly
//! and the pipeline's threading of `import_id` end to end.

use std::path::PathBuf;

use rpe_catalog::{group, import_dir_with, import_files, Catalog, GroupBy, RollPolicy};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

fn fake_metadata() -> ImageMetadata {
    ImageMetadata {
        make: "Test".into(),
        model: "Cam".into(),
        lens: None,
        iso: Some(100),
        shutter_speed: Some(1.0 / 100.0),
        aperture: Some(2.8),
        focal_length: Some(35.0),
        captured_at: Some("2026-06-13T08:05:25".into()),
        orientation: Orientation::Normal,
        width: 100,
        height: 100,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 14,
        white_level: 16383,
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

fn insert_with_import(
    cat: &Catalog,
    path: &str,
    hash: &str,
    import_id: Option<rpe_catalog::ImportId>,
) {
    cat.insert_asset(&rpe_catalog::NewAsset {
        path: path.into(),
        filename: path.rsplit('/').next().unwrap().to_string(),
        content_hash: hash.to_string(),
        file_size: 1000,
        captured_at: None,
        metadata: fake_metadata(),
        develop: DevelopSettings::default(),
        frame_index: 0,
        import_id,
        roll_origin: None,
    })
    .unwrap();
}

#[test]
fn begin_import_creates_a_row_but_list_imports_hides_empty_ones() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat
        .begin_import(Some(std::path::Path::new("/cards/a")))
        .unwrap();

    // No assets reference it yet: invisible in the listing (decision 4/6).
    assert!(cat.list_imports().unwrap().is_empty());

    insert_with_import(&cat, "/photos/a.arw", "hash-a", Some(id));

    let imports = cat.list_imports().unwrap();
    assert_eq!(imports.len(), 1);
    assert_eq!(imports[0].id, id);
    assert_eq!(imports[0].asset_count, 1);
    assert_eq!(imports[0].source.as_deref(), Some("/cards/a"));
}

#[test]
fn list_imports_orders_by_id_even_with_a_same_second_timestamp_collision() {
    let cat = Catalog::open_in_memory().unwrap();

    // Two imports created back-to-back can share `started_at` down to the
    // second; identity must come from `id`, never from re-deriving order out
    // of the timestamp.
    let first = cat.begin_import(None).unwrap();
    let second = cat.begin_import(None).unwrap();
    assert_ne!(first, second, "distinct ids even under a timestamp tie");

    insert_with_import(&cat, "/photos/a.arw", "hash-a", Some(first));
    insert_with_import(&cat, "/photos/b.arw", "hash-b", Some(second));

    let imports = cat.list_imports().unwrap();
    assert_eq!(imports.len(), 2);
    assert_eq!(
        imports[0].id, second,
        "newest (highest id) first regardless of equal timestamps"
    );
    assert_eq!(imports[1].id, first);
}

#[test]
fn count_untracked_counts_null_import_id_assets() {
    let cat = Catalog::open_in_memory().unwrap();
    insert_with_import(&cat, "/photos/a.arw", "hash-a", None);
    assert_eq!(cat.count_untracked().unwrap(), 1);

    let id = cat.begin_import(None).unwrap();
    insert_with_import(&cat, "/photos/b.arw", "hash-b", Some(id));
    assert_eq!(
        cat.count_untracked().unwrap(),
        1,
        "the tracked asset doesn't count"
    );
}

#[test]
fn import_dir_with_stamps_every_asset_with_one_import_and_reports_it() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("bad1.arw"), b"not a real raw").unwrap();
    std::fs::write(tmp.path().join("bad2.arw"), b"also not real").unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_dir_with(&cat, tmp.path(), false, RollPolicy::Unpack).unwrap();

    // Both files fail to probe (not real RAWs), so nothing is imported, but
    // the run still recorded its event id in the report.
    assert!(report.import_id.is_some());
    assert_eq!(report.failed.len(), 2);
    assert!(
        cat.list_imports().unwrap().is_empty(),
        "an import that catalogued nothing stays invisible"
    );
}

#[test]
fn reimporting_the_same_directory_creates_no_new_visible_import() {
    let Some(roll) = rpe_core::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"])
        .map(|mut v| v.remove(0) as PathBuf)
    else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let staged = tmp.path().join("roll.CR3");
    std::fs::copy(&roll, &staged).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let first = import_dir_with(&cat, tmp.path(), false, RollPolicy::Unpack).unwrap();
    assert!(first.imported_count() > 0);
    assert_eq!(cat.list_imports().unwrap().len(), 1);
    let first_import_id = first.import_id.unwrap();

    // Re-running over the same directory: every frame is already catalogued
    // by (hash, frame), so nothing new is imported and no new import becomes
    // visible — even though `begin_import` runs again internally.
    let second = import_dir_with(&cat, tmp.path(), false, RollPolicy::Unpack).unwrap();
    assert_eq!(second.imported_count(), 0);
    assert!(second.skipped_duplicates > 0);
    assert_eq!(
        cat.list_imports().unwrap().len(),
        1,
        "the rerun's import stays invisible (it owns no assets)"
    );

    // Duplicates keep the import that first brought them in.
    let imports = cat.list_imports().unwrap();
    assert_eq!(imports[0].id, first_import_id);

    // Now add one genuinely new file alongside the roll and re-run: only the
    // new file attributes to the new import; the roll's frames keep the
    // original.
    std::fs::write(tmp.path().join("new.arw"), b"not decodable but new").unwrap();
    let third = import_dir_with(&cat, tmp.path(), false, RollPolicy::Unpack).unwrap();
    assert_ne!(third.import_id.unwrap(), first_import_id);
    // new.arw fails to probe (not a real RAW), so nothing new actually lands,
    // but the roll's frames are untouched: still attributed to `first`.
    let roll_frames: Vec<_> = cat
        .all_assets()
        .unwrap()
        .into_iter()
        .filter(|a| a.path == staged)
        .collect();
    assert!(!roll_frames.is_empty());
    for frame in roll_frames {
        assert_eq!(
            frame.import_id,
            Some(first_import_id),
            "re-imported duplicate frames are not reassigned to the new import"
        );
    }
}

#[test]
fn group_by_import_buckets_tracked_vs_untracked() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat.begin_import(None).unwrap();
    insert_with_import(&cat, "/photos/a.arw", "hash-a", Some(id));
    insert_with_import(&cat, "/photos/b.arw", "hash-b", Some(id));
    insert_with_import(&cat, "/photos/c.arw", "hash-c", None);

    let groups = group(cat.all_assets().unwrap(), GroupBy::Import);
    assert_eq!(groups.len(), 2);
    let tracked = groups
        .iter()
        .find(|g| g.key == format!("import {id}"))
        .expect("tracked group present");
    assert_eq!(tracked.assets.len(), 2);
    let untracked = groups
        .iter()
        .find(|g| g.key == "(untracked)")
        .expect("untracked group present");
    assert_eq!(untracked.assets.len(), 1);
}

#[test]
fn import_files_records_no_source_since_there_is_no_single_directory() {
    let Some(roll) = rpe_core::test_support::fixtures_or_skip(&["canon_r6ii_roll.CR3"])
        .map(|mut v| v.remove(0) as PathBuf)
    else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let staged = tmp.path().join("roll.CR3");
    std::fs::copy(&roll, &staged).unwrap();

    let cat = Catalog::open_in_memory().unwrap();
    let report = import_files(&cat, &[staged], RollPolicy::Unpack).unwrap();
    assert!(report.imported_count() > 0);

    let imports = cat.list_imports().unwrap();
    assert_eq!(imports.len(), 1);
    assert_eq!(
        imports[0].source, None,
        "an explicit file list has no single source directory"
    );
}
