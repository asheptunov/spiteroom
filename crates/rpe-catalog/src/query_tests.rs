use super::*;

#[test]
fn sort_key_all_covers_every_variant_parse_maps_to() {
    // ALL is a hand-maintained list (Rust has no compiler-enforced
    // enum-exhaustive array); cross-check it against `parse`'s match arms
    // so a new SortKey variant is caught here even though ALL itself
    // isn't exhaustiveness-checked.
    for (text, key) in [
        ("capture", SortKey::CaptureTime),
        ("import", SortKey::ImportTime),
        ("rating", SortKey::Rating),
        ("filename", SortKey::Filename),
        ("iso", SortKey::Iso),
        ("focal", SortKey::FocalLength),
    ] {
        assert_eq!(SortKey::parse(text), Some(key));
        assert!(SortKey::ALL.contains(&key), "{key:?} missing from ALL");
    }
    assert_eq!(SortKey::ALL.len(), 6, "update ALL when adding a variant");
}

#[test]
fn sort_order_toggled_flips_and_is_its_own_inverse() {
    assert_eq!(SortOrder::Asc.toggled(), SortOrder::Desc);
    assert_eq!(SortOrder::Desc.toggled(), SortOrder::Asc);
    assert_eq!(SortOrder::Asc.toggled().toggled(), SortOrder::Asc);
}

#[test]
fn group_by_all_covers_every_variant_parse_maps_to() {
    // Mirrors `sort_key_all_covers_every_variant_parse_maps_to`: ALL is
    // hand-maintained, so cross-check it against `parse`'s match arms.
    for (text, key) in [
        ("date", GroupBy::Date),
        ("rating", GroupBy::Rating),
        ("label", GroupBy::Label),
        ("flag", GroupBy::Flag),
        ("make", GroupBy::Make),
        ("model", GroupBy::Model),
        ("lens", GroupBy::Lens),
        ("tag", GroupBy::Tag),
        ("folder", GroupBy::Folder),
        ("import", GroupBy::Import),
    ] {
        assert_eq!(GroupBy::parse(text), Some(key));
        assert!(GroupBy::ALL.contains(&key), "{key:?} missing from ALL");
    }
    assert_eq!(GroupBy::ALL.len(), 10, "update ALL when adding a variant");
}

fn fake_metadata() -> rpe_core::ImageMetadata {
    rpe_core::ImageMetadata {
        make: String::new(),
        model: String::new(),
        lens: None,
        iso: None,
        shutter_speed: None,
        aperture: None,
        focal_length: None,
        captured_at: None,
        orientation: rpe_core::Orientation::Normal,
        width: 100,
        height: 100,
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

/// Inserts one asset with the given path (used for a unique content hash
/// and filename) and returns its id, so callers can then set rating/flag/
/// label/import via the `Catalog` setters they actually care about.
fn insert(cat: &crate::store::Catalog, path: &str) -> AssetId {
    let na = crate::store::NewAsset {
        path: path.into(),
        filename: path.rsplit('/').next().unwrap().to_string(),
        content_hash: format!("hash-{path}"),
        file_size: 1,
        captured_at: None,
        metadata: fake_metadata(),
        develop: Default::default(),
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    };
    cat.insert_asset(&na).unwrap()
}

#[test]
fn group_order_label_follows_enum_not_alphabetical() {
    // Regression guard for the reported bug: bucketing "blue"/"green"/
    // "none"/"purple"/"red"/"yellow" by `BTreeMap` key order put them
    // alphabetically instead of Lightroom's Red/Yellow/Green/Blue/Purple,
    // with Unlabeled last.
    let cat = crate::store::Catalog::open_in_memory().unwrap();
    for (path, label) in [
        ("/a", ColorLabel::Blue),
        ("/b", ColorLabel::None),
        ("/c", ColorLabel::Red),
        ("/d", ColorLabel::Purple),
        ("/e", ColorLabel::Green),
        ("/f", ColorLabel::Yellow),
    ] {
        let id = insert(&cat, path);
        if label != ColorLabel::None {
            cat.set_label(id, label).unwrap();
        }
    }
    let assets = cat.all_assets().unwrap();
    let groups = group(assets, GroupBy::Label);
    let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
    assert_eq!(
        keys,
        vec!["red", "yellow", "green", "blue", "purple", "none"]
    );
}

#[test]
fn group_order_flag_is_pick_unflagged_reject() {
    let cat = crate::store::Catalog::open_in_memory().unwrap();
    for (path, flag) in [
        ("/a", Flag::Reject),
        ("/b", Flag::Unflagged),
        ("/c", Flag::Pick),
    ] {
        let id = insert(&cat, path);
        cat.set_flag(id, flag).unwrap();
    }
    let assets = cat.all_assets().unwrap();
    let groups = group(assets, GroupBy::Flag);
    let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
    assert_eq!(keys, vec!["pick", "unflagged", "reject"]);
}

#[test]
fn group_order_import_is_numeric_not_lexical() {
    // "import 10" sorts before "import 2" lexically; the fix orders by
    // the numeric import id instead. Run ten imports so the second id
    // is double-digit, then assert the single-digit one sorts first.
    let cat = crate::store::Catalog::open_in_memory().unwrap();
    let mut import_ids = Vec::new();
    for _ in 0..10 {
        import_ids.push(cat.begin_import(None).unwrap());
    }
    let import_2 = import_ids[1];
    let import_10 = import_ids[9];
    assert!(import_10 > import_2, "fixture assumes ascending import ids");
    let na_a = crate::store::NewAsset {
        path: "/x".into(),
        filename: "x".into(),
        content_hash: "hash-x".into(),
        file_size: 1,
        captured_at: None,
        metadata: fake_metadata(),
        develop: Default::default(),
        frame_index: 0,
        import_id: Some(import_10),
        roll_origin: None,
    };
    let na_b = crate::store::NewAsset {
        path: "/y".into(),
        filename: "y".into(),
        content_hash: "hash-y".into(),
        file_size: 1,
        captured_at: None,
        metadata: fake_metadata(),
        develop: Default::default(),
        frame_index: 0,
        import_id: Some(import_2),
        roll_origin: None,
    };
    cat.insert_asset(&na_a).unwrap();
    cat.insert_asset(&na_b).unwrap();
    let assets = cat.all_assets().unwrap();
    let groups = group(assets, GroupBy::Import);
    let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
    assert_eq!(
        keys,
        vec![format!("import {import_2}"), format!("import {import_10}")]
    );
}

#[test]
fn group_order_sentinels_sort_last() {
    let cat = crate::store::Catalog::open_in_memory().unwrap();
    insert(&cat, "/a"); // untracked import, no rating/label/flag set beyond defaults
    let tracked_id = insert(&cat, "/b");
    cat.add_tag(tracked_id, "birds").unwrap();

    let assets = cat.all_assets().unwrap();
    let groups = group(assets, GroupBy::Tag);
    assert_eq!(groups.last().unwrap().key, "(untagged)");

    let assets = cat.all_assets().unwrap();
    let groups = group(assets, GroupBy::Import);
    assert_eq!(groups.last().unwrap().key, "(untracked)");
}

#[test]
fn group_order_sentinel_match_is_exact_not_a_prefix_heuristic() {
    // A real tag/folder that happens to start with '(' must not be
    // mistaken for the "(untagged)"/"(unknown folder)" sentinel and
    // pushed last — `order_key` matches the exact sentinel string per
    // dimension, not a `starts_with('(')` heuristic.
    let cat = crate::store::Catalog::open_in_memory().unwrap();
    let paren_id = insert(&cat, "/a");
    cat.add_tag(paren_id, "(favorites)").unwrap();
    insert(&cat, "/b"); // untagged

    let assets = cat.all_assets().unwrap();
    let groups = group(assets, GroupBy::Tag);
    let keys: Vec<&str> = groups.iter().map(|g| g.key.as_str()).collect();
    // "(favorites)" is real data and sorts alphabetically among tags;
    // only the actual "(untagged)" sentinel goes last.
    assert_eq!(keys, vec!["(favorites)", "(untagged)"]);
}

#[test]
fn group_ids_and_group_agree_on_order() {
    // `group` and `group_ids` share `partition`; assert they produce the
    // same section order over the same fixture so the two orderings
    // (owned assets vs ids) can't drift.
    let cat = crate::store::Catalog::open_in_memory().unwrap();
    for (path, label) in [
        ("/a", ColorLabel::Blue),
        ("/b", ColorLabel::None),
        ("/c", ColorLabel::Red),
    ] {
        let id = insert(&cat, path);
        if label != ColorLabel::None {
            cat.set_label(id, label).unwrap();
        }
    }
    let assets = cat.all_assets().unwrap();
    let by_group: Vec<String> = group(assets.clone(), GroupBy::Label)
        .into_iter()
        .map(|g| g.key)
        .collect();
    let by_group_ids: Vec<String> = group_ids(&assets, GroupBy::Label)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(by_group, by_group_ids);
}

#[test]
fn group_ids_ordered_desc_reverses_section_order() {
    let cat = crate::store::Catalog::open_in_memory().unwrap();
    for (path, label) in [
        ("/a", ColorLabel::Blue),
        ("/b", ColorLabel::Red),
        ("/c", ColorLabel::Green),
    ] {
        let id = insert(&cat, path);
        cat.set_label(id, label).unwrap();
    }
    let assets = cat.all_assets().unwrap();
    let asc: Vec<String> = group_ids_ordered(&assets, GroupBy::Label, SortOrder::Asc)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    let mut desc: Vec<String> = group_ids_ordered(&assets, GroupBy::Label, SortOrder::Desc)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    desc.reverse();
    assert_eq!(asc, desc);
}
