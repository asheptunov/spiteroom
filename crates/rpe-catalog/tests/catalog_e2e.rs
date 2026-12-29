//! End-to-end catalog tests using synthetic metadata (no RAW file needed), plus
//! a real-decode test gated on the sample ARW being present.

use rpe_catalog::{
    filter, folder_tree, group, sort, Catalog, ColorLabel, Filter, Flag, FolderFilter, GroupBy,
    NewAsset, SortKey, SortOrder,
};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

/// Build a synthetic metadata record so catalog logic can be tested without
/// decoding a real RAW.
fn fake_metadata(make: &str, model: &str, iso: u32) -> ImageMetadata {
    ImageMetadata {
        make: make.to_string(),
        model: model.to_string(),
        lens: Some("Test 50mm".to_string()),
        iso: Some(iso),
        shutter_speed: Some(1.0 / 250.0),
        aperture: Some(4.0),
        focal_length: Some(50.0),
        captured_at: Some("2026-06-13T08:05:25".to_string()),
        orientation: Orientation::Normal,
        width: 8000,
        height: 5000,
        cfa_pattern: "RGGB".to_string(),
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

fn new_asset(path: &str, hash: &str, captured: &str, iso: u32) -> NewAsset {
    let mut md = fake_metadata("Sony", "ILCE-1M2", iso);
    md.captured_at = Some(captured.to_string());
    NewAsset {
        path: path.into(),
        filename: path.rsplit('/').next().unwrap().to_string(),
        content_hash: hash.to_string(),
        file_size: 50_000_000,
        captured_at: Some(captured.to_string()),
        metadata: md,
        develop: DevelopSettings::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    }
}

#[test]
fn insert_and_roundtrip() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat
        .insert_asset(&new_asset(
            "/photos/a.arw",
            "hash-a",
            "2026-06-13T08:05:25",
            100,
        ))
        .unwrap();

    let a = cat.get(id).unwrap().expect("asset exists");
    assert_eq!(a.filename, "a.arw");
    assert_eq!(a.metadata.iso, Some(100));
    assert!(a.develop.is_identity());
    assert_eq!(cat.count().unwrap(), 1);
}

#[test]
fn dedup_by_path_and_hash() {
    let cat = Catalog::open_in_memory().unwrap();
    cat.insert_asset(&new_asset(
        "/photos/a.arw",
        "hash-a",
        "2026-06-13T08:05:25",
        100,
    ))
    .unwrap();

    // Same path is found.
    assert!(cat.find_by_path("/photos/a.arw").unwrap().is_some());
    // Same content under a different path is found by hash (rename/move case).
    assert!(cat.find_by_hash("hash-a").unwrap().is_some());
    assert!(cat.find_by_path("/photos/renamed.arw").unwrap().is_none());
}

#[test]
fn cull_state_persists() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat
        .insert_asset(&new_asset(
            "/photos/a.arw",
            "hash-a",
            "2026-06-13T08:05:25",
            100,
        ))
        .unwrap();

    cat.set_rating(id, 4).unwrap();
    cat.set_flag(id, Flag::Pick).unwrap();
    cat.set_label(id, ColorLabel::Green).unwrap();
    cat.add_tag(id, "birds").unwrap();
    cat.add_tag(id, "wildlife").unwrap();
    cat.set_notes(id, Some("keeper")).unwrap();

    let a = cat.get(id).unwrap().unwrap();
    assert_eq!(a.cull.rating, 4);
    assert_eq!(a.cull.flag, Flag::Pick);
    assert_eq!(a.cull.label, ColorLabel::Green);
    assert_eq!(a.cull.tags, vec!["birds", "wildlife"]);
    assert_eq!(a.cull.notes.as_deref(), Some("keeper"));

    cat.remove_tag(id, "birds").unwrap();
    assert_eq!(cat.get(id).unwrap().unwrap().cull.tags, vec!["wildlife"]);

    // Rating is clamped to 0..=5.
    cat.set_rating(id, 9).unwrap();
    assert_eq!(cat.get(id).unwrap().unwrap().cull.rating, 5);
}

#[test]
fn develop_settings_persist() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat
        .insert_asset(&new_asset(
            "/photos/a.arw",
            "hash-a",
            "2026-06-13T08:05:25",
            100,
        ))
        .unwrap();

    let d = DevelopSettings {
        exposure: 0.5,
        contrast: 20.0,
        ..Default::default()
    };
    cat.update_develop(id, &d).unwrap();

    let a = cat.get(id).unwrap().unwrap();
    assert!(a.is_edited());
    assert_eq!(a.develop.exposure, 0.5);
    assert_eq!(a.develop.contrast, 20.0);
}

#[test]
fn filter_sort_group() {
    let cat = Catalog::open_in_memory().unwrap();
    let i1 = cat
        .insert_asset(&new_asset("/p/a.arw", "h-a", "2026-06-13T08:00:00", 100))
        .unwrap();
    let i2 = cat
        .insert_asset(&new_asset("/p/b.arw", "h-b", "2026-06-14T09:00:00", 800))
        .unwrap();
    let _i3 = cat
        .insert_asset(&new_asset("/p/c.arw", "h-c", "2026-06-14T10:00:00", 400))
        .unwrap();

    cat.set_rating(i1, 5).unwrap();
    cat.set_rating(i2, 2).unwrap();

    // Filter: only 4+ stars.
    let f = Filter {
        min_rating: Some(4),
        ..Default::default()
    };
    let filtered = filter(cat.all_assets().unwrap(), &f);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, i1);

    // Sort by ISO descending.
    let mut all = cat.all_assets().unwrap();
    sort(&mut all, SortKey::Iso, SortOrder::Desc);
    assert_eq!(all[0].metadata.iso, Some(800));

    // Group by date: two distinct days.
    let groups = group(cat.all_assets().unwrap(), GroupBy::Date);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups.iter().map(|g| g.assets.len()).sum::<usize>(), 3);
}

/// `group()` is defined in terms of `GroupBy::keys_for` (#8); this asserts the
/// refactor didn't change `group`'s output, and that the two agree per-asset
/// for every dimension, including the multi-tag case where one asset lands in
/// more than one group.
#[test]
fn group_matches_keys_for_every_dimension() {
    let cat = Catalog::open_in_memory().unwrap();
    let a = cat
        .insert_asset(&new_asset("/p/a.arw", "h-a", "2026-06-13T08:00:00", 100))
        .unwrap();
    let b = cat
        .insert_asset(&new_asset("/p/b.arw", "h-b", "2026-06-14T09:00:00", 800))
        .unwrap();

    cat.set_rating(a, 5).unwrap();
    cat.set_flag(a, Flag::Pick).unwrap();
    cat.set_label(a, ColorLabel::Red).unwrap();
    cat.add_tag(a, "birds").unwrap();
    cat.add_tag(a, "wildlife").unwrap();
    // b is left at defaults so the "(untagged)"/"0 star"/unset-label buckets
    // are exercised too.

    let assets = cat.all_assets().unwrap();
    for by in GroupBy::ALL {
        let groups = group(assets.clone(), by);
        // Reconstruct group()'s output from keys_for and assert they agree:
        // every (key, asset) pair `group` produced also appears in keys_for,
        // and vice versa.
        for asset in &assets {
            let keys = by.keys_for(asset);
            for k in &keys {
                let g = groups.iter().find(|g| &g.key == k).unwrap_or_else(|| {
                    panic!("group() missing key {k:?} for {by:?} that keys_for produced")
                });
                assert!(
                    g.assets.iter().any(|ga| ga.id == asset.id),
                    "group {k:?} under {by:?} missing asset {}",
                    asset.id
                );
            }
        }
        let total_keys: usize = assets.iter().map(|a| by.keys_for(a).len()).sum();
        let total_memberships: usize = groups.iter().map(|g| g.assets.len()).sum();
        assert_eq!(
            total_keys, total_memberships,
            "membership count mismatch for {by:?}"
        );
    }

    // The tag hazard: `a` has two tags, so it must appear in two Tag groups.
    let tag_groups = group(assets.clone(), GroupBy::Tag);
    let a_membership_count = tag_groups
        .iter()
        .filter(|g| g.assets.iter().any(|ga| ga.id == a))
        .count();
    assert_eq!(
        a_membership_count, 2,
        "multi-tag asset should join 2 groups"
    );
    assert_eq!(by_keys_for_tag_count(&cat, a), 2);
    assert_eq!(by_keys_for_tag_count(&cat, b), 1); // "(untagged)"
}

fn by_keys_for_tag_count(cat: &Catalog, id: rpe_catalog::AssetId) -> usize {
    let asset = cat.get(id).unwrap().unwrap();
    GroupBy::Tag.keys_for(&asset).len()
}

/// Photos are counted once per folder as spelled, then folders that are the
/// same path must still be merged.
#[test]
fn folder_tree_counts_many_photos_and_merges_spellings_of_one_folder() {
    let cat = Catalog::open_in_memory().unwrap();
    let paths = [
        "/library/a/1.arw",
        "/library/b/2.arw",
        "/library//a/3.arw",
        "/library/a/4.arw",
        "/library/5.arw",
    ];
    for (i, path) in paths.into_iter().enumerate() {
        let hash = format!("h-{i}");
        let id = cat
            .insert_asset(&new_asset(path, &hash, "2026-06-13T08:00:00", 100))
            .unwrap();
        cat.set_missing(id, i == 2).unwrap();
    }
    let folders = folder_tree(&cat.all_assets().unwrap());
    let counts: Vec<_> = folders
        .iter()
        .map(|f| {
            (
                f.label.as_str(),
                f.direct_assets,
                f.total_assets,
                f.missing_assets,
            )
        })
        .collect();
    assert_eq!(
        counts,
        [("library", 1, 5, 1), ("a", 3, 3, 1), ("b", 1, 1, 0)]
    );
}

#[test]
fn folder_tree_and_filtering_are_derived_from_asset_paths() {
    let cat = Catalog::open_in_memory().unwrap();
    let birds = cat
        .insert_asset(&new_asset(
            "/library/2026/birds/a.arw",
            "h-a",
            "2026-06-13T08:00:00",
            100,
        ))
        .unwrap();
    let _mammals = cat
        .insert_asset(&new_asset(
            "/library/2026/mammals/b.arw",
            "h-b",
            "2026-06-14T09:00:00",
            800,
        ))
        .unwrap();
    let missing = cat
        .insert_asset(&new_asset(
            "/offline/card/c.arw",
            "h-c",
            "2026-06-15T10:00:00",
            400,
        ))
        .unwrap();
    let unknown = cat
        .insert_asset(&new_asset("loose.arw", "h-d", "2026-06-16T11:00:00", 200))
        .unwrap();
    cat.set_missing(missing, true).unwrap();

    let assets = cat.all_assets().unwrap();
    let folders = folder_tree(&assets);
    let library = folders
        .iter()
        .find(|f| f.path.as_deref() == Some(std::path::Path::new("/library")))
        .expect("root library folder is represented");
    assert_eq!(library.total_assets, 2, "parent folders count descendants");
    assert_eq!(
        library.direct_assets, 0,
        "only direct photos count as direct"
    );
    assert!(!library.contains_missing());

    let offline = folders
        .iter()
        .find(|f| f.path.as_deref() == Some(std::path::Path::new("/offline")))
        .expect("missing folder ancestor is represented");
    assert_eq!(offline.missing_assets, 1);
    assert!(offline.contains_missing());

    let unknown_folder = folders
        .iter()
        .find(|f| f.path.is_none())
        .expect("assets without a parent path are grouped separately");
    assert_eq!(unknown_folder.total_assets, 1);
    assert!(!unknown_folder.contains_missing());

    let by_parent = filter(
        assets.clone(),
        &Filter {
            folder: Some(FolderFilter::known("/library/2026")),
            ..Default::default()
        },
    );
    assert_eq!(by_parent.len(), 2, "folder filters include descendants");

    let by_leaf = filter(
        assets.clone(),
        &Filter {
            folder: Some(FolderFilter::known("/library/2026/birds")),
            ..Default::default()
        },
    );
    assert_eq!(by_leaf.len(), 1);
    assert_eq!(by_leaf[0].id, birds);

    let unknown_only = filter(
        assets,
        &Filter {
            folder: Some(FolderFilter::Unknown),
            ..Default::default()
        },
    );
    assert_eq!(unknown_only.len(), 1);
    assert_eq!(unknown_only[0].id, unknown);
}
/// Decodes the real sample if it is present (skips when the gitignored fixture
/// is absent; `RPE_REQUIRE_SAMPLES` — set in CI, which fetches it — makes
/// absence a failure instead, so a broken fetch can't silently pass).
#[test]
fn decode_real_sample_if_present() {
    let Some(paths) = rpe_core::test_support::fixtures_or_skip(&["DSC00121.ARW"]) else {
        return;
    };
    let path = &paths[0];
    let md = rpe_core::probe(path).expect("probe sample");
    assert_eq!(md.make, "Sony");
    assert_eq!(md.model, "ILCE-1M2");
    assert!(md.width > 8000 && md.height > 5000);
    assert!(md.wb_coeffs.iter().all(|c| c.is_finite()));

    let decoded = rpe_core::decode(path).expect("decode sample");
    assert_eq!(decoded.samples.len(), decoded.width * decoded.height);
}

#[test]
fn remove_asset_drops_the_row_and_its_tags() {
    let cat = Catalog::open_in_memory().unwrap();
    let id = cat
        .insert_asset(&new_asset(
            "/photos/a.arw",
            "hash-a",
            "2026-06-13T08:05:25",
            100,
        ))
        .unwrap();
    cat.add_tag(id, "keeper").unwrap();
    assert_eq!(cat.count().unwrap(), 1);

    let removed = cat.remove_asset(id).unwrap();
    assert_eq!(removed.path, std::path::PathBuf::from("/photos/a.arw"));
    assert_eq!(removed.other_refs, 0, "nothing else shares the file");
    assert_eq!(cat.count().unwrap(), 0);
    assert!(cat.get(id).unwrap().is_none(), "row is gone");
    assert!(cat.tags_for(id).unwrap().is_empty(), "tag links cascaded");

    // Removing an already-gone asset errors rather than silently succeeding.
    assert!(cat.remove_asset(id).is_err());
}

#[test]
fn removing_roll_frames_keeps_the_shared_file_until_the_last_frame() {
    let cat = Catalog::open_in_memory().unwrap();
    // Three frames of one roll: same path on disk, distinct frame_index.
    let mut ids = Vec::new();
    for f in 0..3u32 {
        let mut a = new_asset("/photos/roll.cr3", "hash-roll", "2026-06-13T08:05:25", 100);
        a.frame_index = f;
        ids.push(cat.insert_asset(&a).unwrap());
    }

    // Each removal reports how many frames still reference the shared file, so
    // the caller only deletes it from disk once the last frame is gone.
    let r0 = cat.remove_asset(ids[0]).unwrap();
    assert_eq!(r0.other_refs, 2, "two frames still reference the file");
    let r1 = cat.remove_asset(ids[1]).unwrap();
    assert_eq!(r1.other_refs, 1);
    let r2 = cat.remove_asset(ids[2]).unwrap();
    assert_eq!(r2.other_refs, 0, "file is now orphaned and safe to delete");
    assert_eq!(cat.count().unwrap(), 0);
}
