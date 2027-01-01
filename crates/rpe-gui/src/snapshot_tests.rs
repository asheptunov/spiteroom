use super::*;
use rpe_catalog::{Asset, Catalog, NewAsset};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

/// One real catalog row to clone test assets from. `Asset` is only ever
/// built by the store (there is no literal constructor and no `Default`),
/// so tests derive their rows from a genuine `all_assets()` result and vary
/// just the three fields this module cares about.
fn template() -> Asset {
    let metadata = ImageMetadata {
        make: "Sony".into(),
        model: "ILCE-1M2".into(),
        lens: None,
        iso: Some(125),
        shutter_speed: Some(1.0 / 250.0),
        aperture: Some(4.0),
        focal_length: Some(600.0),
        captured_at: Some("2026-06-13T08:05:25".into()),
        orientation: Orientation::Normal,
        width: 8672,
        height: 5784,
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
    };
    let cat = Catalog::open_in_memory().unwrap();
    cat.insert_asset(&NewAsset {
        path: "/photos/a.arw".into(),
        filename: "a.arw".into(),
        content_hash: "hash-a".into(),
        file_size: 54_000_000,
        captured_at: metadata.captured_at.clone(),
        metadata,
        develop: DevelopSettings::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    })
    .unwrap();
    cat.all_assets().unwrap().remove(0)
}

/// A test asset whose ordering keys are exactly `captured_at` and
/// `filename`, so tests can state the expected order literally.
fn asset_from(template: &Asset, id: AssetId, captured_at: Option<&str>, filename: &str) -> Asset {
    let mut a = template.clone();
    a.id = id;
    a.filename = filename.to_string();
    a.captured_at = captured_at.map(|s| s.to_string());
    a.path = format!("/photos/{filename}").into();
    a
}

/// [`asset_from`] against a freshly built template. Convenient for the small
/// tests; the large one reuses one template instead (a template costs an
/// in-memory catalog).
fn asset(id: AssetId, captured_at: Option<&str>, filename: &str) -> Asset {
    asset_from(&template(), id, captured_at, filename)
}

fn ids(snapshot: &AssetSnapshot) -> Vec<AssetId> {
    snapshot.iter().map(|a| a.id).collect()
}

#[test]
fn replace_all_rebuilds_the_index() {
    let mut s = AssetSnapshot::default();
    s.replace_all(vec![
        asset(1, Some("2020-01-01T00:00:00"), "a.cr3"),
        asset(2, Some("2020-01-02T00:00:00"), "b.cr3"),
    ]);
    assert_eq!(ids(&s), vec![1, 2]);
    assert_eq!(s.get(2).map(|a| a.filename.as_str()), Some("b.cr3"));

    // A second replace must not leave the previous ids behind.
    s.replace_all(vec![asset(7, Some("2021-01-01T00:00:00"), "z.cr3")]);
    assert_eq!(ids(&s), vec![7]);
    assert!(s.get(1).is_none(), "stale id must not resolve");
    assert_eq!(s.len(), 1);
}

#[test]
fn insert_sorted_keeps_order_and_index_at_front_middle_and_end() {
    let mut s = AssetSnapshot::default();
    s.replace_all(vec![
        asset(10, Some("2020-01-02T00:00:00"), "b.cr3"),
        asset(20, Some("2020-01-04T00:00:00"), "d.cr3"),
    ]);

    s.insert_sorted(asset(30, Some("2020-01-01T00:00:00"), "a.cr3")); // front
    s.insert_sorted(asset(40, Some("2020-01-03T00:00:00"), "c.cr3")); // middle
    s.insert_sorted(asset(50, Some("2020-01-05T00:00:00"), "e.cr3")); // end
    s.insert_sorted(asset(60, None, "n.cr3")); // nulls sort last

    assert_eq!(ids(&s), vec![30, 10, 40, 20, 50, 60]);
    for (i, id) in [30, 10, 40, 20, 50, 60].into_iter().enumerate() {
        assert_eq!(
            s.get(id).map(|a| a.id),
            Some(id),
            "id {id} must resolve after inserts"
        );
        assert_eq!(s[i].id, id, "position {i} must hold id {id}");
    }
}

#[test]
fn batch_insert_matches_sequential_inserts_and_preserves_revisions() {
    let same_time = Some("2020-01-02T00:00:00");
    let old = vec![
        asset(1, same_time, "same.cr3"),
        asset(2, Some("2020-01-03T00:00:00"), "later.cr3"),
        asset(3, None, "undated.cr3"),
    ];
    let new = vec![
        asset(4, None, "last.cr3"),
        asset(5, same_time, "same.cr3"),
        asset(6, Some("2020-01-01T00:00:00"), "early.cr3"),
        asset(7, same_time, "same.cr3"),
        asset(8, Some("2020-01-02T00:01:00"), "between.cr3"),
    ];

    let mut batch = AssetSnapshot::default();
    let mut sequential = AssetSnapshot::default();
    for snapshot in [&mut batch, &mut sequential] {
        snapshot.replace_all(old.clone());
        snapshot.get_mut(2).unwrap().cull.rating = 4;
    }
    let revision = batch.revision(2);
    batch.extend_sorted(new.clone());
    for asset in new {
        sequential.insert_sorted(asset);
    }

    assert_eq!(ids(&batch), ids(&sequential));
    assert_eq!(batch.revision(2), revision);
    assert_eq!(batch.get(2).unwrap().cull.rating, 4);
    for (i, asset) in sequential.iter().enumerate() {
        assert_eq!(batch[i].id, asset.id);
        assert_eq!(batch.get(asset.id).unwrap().id, asset.id);
        assert_eq!(batch.revision(asset.id), sequential.revision(asset.id));
    }
}

#[test]
fn removing_committed_ids_keeps_survivor_order_and_revisions() {
    let mut s = AssetSnapshot::default();
    s.replace_all(vec![
        asset(1, Some("2020-01-01T00:00:00"), "a.cr3"),
        asset(2, Some("2020-01-02T00:00:00"), "b.cr3"),
        asset(3, Some("2020-01-03T00:00:00"), "c.cr3"),
    ]);
    s.get_mut(3).unwrap().cull.rating = 4;
    let revision = s.revision(3);

    s.remove_ids(&[1, 2].into_iter().collect());

    assert_eq!(ids(&s), [3]);
    assert!(s.get(1).is_none() && s.get(2).is_none());
    assert_eq!(s.get(3).unwrap().cull.rating, 4);
    assert_eq!(s.revision(3), revision);
}

#[test]
fn ties_on_captured_at_break_by_filename() {
    let mut s = AssetSnapshot::default();
    s.replace_all(vec![asset(1, Some("2020-01-01T00:00:00"), "b.cr3")]);
    s.insert_sorted(asset(2, Some("2020-01-01T00:00:00"), "a.cr3"));
    s.insert_sorted(asset(3, Some("2020-01-01T00:00:00"), "c.cr3"));
    assert_eq!(ids(&s), vec![2, 1, 3]);
}

#[test]
fn get_agrees_with_a_linear_scan_over_a_shuffled_snapshot() {
    // Deterministic pseudo-shuffle: ids and capture times are permuted by a
    // multiplicative step coprime with the length, so positions and ids
    // don't correlate.
    const N: usize = 1000;
    let template = template();
    let mut assets = Vec::with_capacity(N);
    for k in 0..N {
        let n = (k * 577) % N;
        assets.push(asset_from(
            &template,
            (n as AssetId) + 1,
            Some(&format!("2020-01-01T00:00:{n:04}")),
            &format!("f{n:04}.cr3"),
        ));
    }
    // Half via replace_all, half merged in one at a time, so the index has
    // been through both repair paths.
    let (bulk, incremental) = assets.split_at(N / 2);
    let mut s = AssetSnapshot::default();
    let mut bulk = bulk.to_vec();
    bulk.sort_by(|a, b| {
        (a.captured_at.is_none(), &a.captured_at, &a.filename).cmp(&(
            b.captured_at.is_none(),
            &b.captured_at,
            &b.filename,
        ))
    });
    s.replace_all(bulk);
    for a in incremental {
        s.insert_sorted(a.clone());
    }

    assert_eq!(s.len(), N);
    for a in &assets {
        let linear = s.iter().find(|x| x.id == a.id);
        assert_eq!(
            s.get(a.id).map(|x| x.id),
            linear.map(|x| x.id),
            "indexed lookup must agree with a linear scan for id {}",
            a.id
        );
    }
    assert!(s.get(0).is_none(), "absent id must not resolve");
    assert!(
        s.iter()
            .zip(s.iter().skip(1))
            .all(|(a, b)| asset_order_key(a) <= asset_order_key(b)),
        "snapshot must stay in all_assets() order"
    );
}

#[test]
fn get_mut_edits_in_place_and_stays_indexed() {
    let mut s = AssetSnapshot::default();
    s.replace_all(vec![
        asset(1, Some("2020-01-01T00:00:00"), "a.cr3"),
        asset(2, Some("2020-01-02T00:00:00"), "b.cr3"),
    ]);
    s.get_mut(2).expect("asset 2 exists").cull.rating = 5;
    assert_eq!(s.get(2).map(|a| a.cull.rating), Some(5));
    assert_eq!(s[1].cull.rating, 5);
}

#[test]
fn clear_empties_both_halves() {
    let mut s = AssetSnapshot::default();
    s.replace_all(vec![asset(1, Some("2020-01-01T00:00:00"), "a.cr3")]);
    s.clear();
    assert!(s.is_empty());
    assert_eq!(s.len(), 0);
    assert!(s.get(1).is_none());
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "asset index")]
fn assert_consistent_catches_a_corrupted_index() {
    let mut s = AssetSnapshot::default();
    s.replace_all(vec![
        asset(1, Some("2020-01-01T00:00:00"), "a.cr3"),
        asset(2, Some("2020-01-02T00:00:00"), "b.cr3"),
    ]);
    s.index.insert(2, 0); // now points at asset 1's slot
    s.assert_consistent();
}
