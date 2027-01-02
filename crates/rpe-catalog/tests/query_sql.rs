//! Equivalence tests for the SQL-backed [`Catalog::query`] (issue #12).
//!
//! The contract is: `catalog.query(spec)` returns exactly what the in-memory
//! reference `spec.apply(catalog.all_assets())` returns — same assets, same
//! order — across every filter, sort, and page. These tests seed a deliberately
//! varied catalog (null capture times, tie-break filenames, every flag/label,
//! tags, mixed cameras, edited/missing) and cross-check the two over a matrix of
//! specs, so both the SQL fast path (WHERE + ORDER BY + LIMIT pushdown) and the
//! in-memory general path (folder/edited/filename/ISO sorts) are exercised.

use rpe_catalog::{
    Asset, AssetId, Catalog, ColorLabel, Filter, Flag, FolderFilter, ImportFilter, NewAsset, Page,
    QuerySpec, SortKey, SortOrder,
};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};

fn fake_metadata(make: &str, model: &str, iso: Option<u32>, focal: Option<f64>) -> ImageMetadata {
    ImageMetadata {
        make: make.to_string(),
        model: model.to_string(),
        lens: Some("Test 50mm".to_string()),
        iso,
        shutter_speed: Some(1.0 / 250.0),
        aperture: Some(4.0),
        focal_length: focal,
        captured_at: None,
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

/// One seed row's culling/organization state.
#[derive(Default, Clone)]
struct Seed {
    path: &'static str,
    captured: Option<&'static str>,
    make: &'static str,
    model: &'static str,
    iso: Option<u32>,
    focal: Option<f64>,
    rating: u8,
    flag: Flag,
    label: ColorLabel,
    tags: &'static [&'static str],
    edited: bool,
    missing: bool,
}

fn insert(cat: &Catalog, s: &Seed) -> AssetId {
    let mut md = fake_metadata(s.make, s.model, s.iso, s.focal);
    md.captured_at = s.captured.map(str::to_string);
    let mut develop = DevelopSettings::default();
    if s.edited {
        develop.exposure = 0.75; // any non-default => is_edited()
    }
    let na = NewAsset {
        path: s.path.into(),
        filename: s.path.rsplit('/').next().unwrap().to_string(),
        content_hash: format!("hash-{}", s.path),
        file_size: 50_000_000,
        captured_at: s.captured.map(str::to_string),
        metadata: md,
        develop,
        frame_index: 0,
        import_id: None,
        roll_origin: None,
    };
    let id = cat.insert_asset(&na).unwrap();
    if s.rating > 0 {
        cat.set_rating(id, s.rating).unwrap();
    }
    if s.flag != Flag::Unflagged {
        cat.set_flag(id, s.flag).unwrap();
    }
    if s.label != ColorLabel::None {
        cat.set_label(id, s.label).unwrap();
    }
    for t in s.tags {
        cat.add_tag(id, t).unwrap();
    }
    if s.missing {
        cat.set_missing(id, true).unwrap();
    }
    id
}

/// A varied catalog. Note the deliberate collisions: identical capture times
/// with different filenames (capture-sort tie-break), null capture times
/// (null ordering), and a shared rating (rating-sort tie-break).
fn seeded_catalog() -> Catalog {
    let cat = Catalog::open_in_memory().unwrap();
    let seeds = [
        Seed {
            path: "/a/img_02.arw",
            captured: Some("2026-06-13T08:00:00"),
            make: "Sony",
            model: "ILCE-1",
            iso: Some(100),
            focal: Some(35.0),
            rating: 5,
            flag: Flag::Pick,
            label: ColorLabel::Red,
            tags: &["portrait", "keep"],
            ..Default::default()
        },
        Seed {
            path: "/a/img_01.arw",
            captured: Some("2026-06-13T08:00:00"), // same capture as img_02 → tie-break
            make: "Sony",
            model: "ILCE-1",
            iso: Some(400),
            focal: Some(85.0),
            rating: 3,
            flag: Flag::Reject,
            label: ColorLabel::Yellow,
            tags: &["landscape"],
            edited: true,
            ..Default::default()
        },
        Seed {
            path: "/b/canon_a.cr3",
            captured: Some("2026-06-10T12:00:00"),
            make: "Canon",
            model: "EOS R5",
            iso: Some(200),
            focal: None,
            rating: 3, // shares rating with img_01 → rating tie-break
            label: ColorLabel::Green,
            tags: &["portrait"],
            missing: true,
            ..Default::default()
        },
        Seed {
            path: "/b/canon_b.cr3",
            captured: None, // null capture time
            make: "Canon",
            model: "EOS R6",
            iso: None,
            focal: Some(50.0),
            rating: 0,
            edited: true,
            ..Default::default()
        },
        Seed {
            path: "/c/nikon.nef",
            captured: None, // second null → null tie-break by filename
            make: "Nikon",
            model: "Z9",
            iso: Some(64),
            focal: Some(24.0),
            rating: 1,
            flag: Flag::Pick,
            label: ColorLabel::Blue,
            tags: &["keep", "landscape"],
            ..Default::default()
        },
        Seed {
            path: "/c/fuji.raf",
            captured: Some("2026-06-11T09:30:00"),
            make: "Fujifilm",
            model: "X-T5",
            iso: Some(160),
            focal: Some(23.0),
            rating: 4,
            label: ColorLabel::Purple,
            ..Default::default()
        },
    ];
    for s in &seeds {
        insert(&cat, s);
    }
    cat
}

fn ids(v: &[Asset]) -> Vec<AssetId> {
    v.iter().map(|a| a.id).collect()
}

/// Assert the SQL query equals the in-memory oracle for `spec`.
fn check(cat: &Catalog, spec: &QuerySpec) {
    let got = cat.query(spec).unwrap();
    let want = spec.apply(cat.all_assets().unwrap());
    assert_eq!(
        ids(&got),
        ids(&want),
        "query != apply for filter={:?} sort={:?} page={:?}",
        spec.filter,
        spec.sort,
        spec.page
    );
}

fn spec(filter: Filter, sort: Option<(SortKey, SortOrder)>, page: Option<Page>) -> QuerySpec {
    QuerySpec { filter, sort, page }
}

const SORTS: &[Option<(SortKey, SortOrder)>] = &[
    None,
    Some((SortKey::CaptureTime, SortOrder::Asc)),
    Some((SortKey::CaptureTime, SortOrder::Desc)),
    Some((SortKey::ImportTime, SortOrder::Asc)),
    Some((SortKey::ImportTime, SortOrder::Desc)),
    Some((SortKey::Rating, SortOrder::Asc)),
    Some((SortKey::Rating, SortOrder::Desc)),
    Some((SortKey::Filename, SortOrder::Asc)),
    Some((SortKey::Filename, SortOrder::Desc)),
    Some((SortKey::Iso, SortOrder::Asc)),
    Some((SortKey::Iso, SortOrder::Desc)),
    Some((SortKey::FocalLength, SortOrder::Asc)),
    Some((SortKey::FocalLength, SortOrder::Desc)),
];

#[test]
fn every_sort_matches_in_memory() {
    let cat = seeded_catalog();
    for sort in SORTS {
        check(&cat, &spec(Filter::default(), *sort, None));
    }
}

#[test]
fn each_filter_predicate_matches_in_memory() {
    let cat = seeded_catalog();
    let filters = vec![
        Filter {
            min_rating: Some(3),
            ..Default::default()
        },
        Filter {
            flag: Some(Flag::Pick),
            ..Default::default()
        },
        Filter {
            flag: Some(Flag::Reject),
            ..Default::default()
        },
        Filter {
            label: Some(ColorLabel::Red),
            ..Default::default()
        },
        Filter {
            tag: Some("KEEP".to_string()), // case-insensitive
            ..Default::default()
        },
        Filter {
            make: Some("canon".to_string()), // case-insensitive
            ..Default::default()
        },
        Filter {
            model: Some("EOS R5".to_string()),
            ..Default::default()
        },
        Filter {
            missing: Some(true),
            ..Default::default()
        },
        Filter {
            missing: Some(false),
            ..Default::default()
        },
        Filter {
            edited: Some(true),
            ..Default::default()
        },
        Filter {
            edited: Some(false),
            ..Default::default()
        },
        Filter {
            folder: Some(FolderFilter::Known("/b".into())),
            ..Default::default()
        },
        // Combination spanning columnar + in-memory predicates.
        Filter {
            min_rating: Some(1),
            make: Some("Sony".to_string()),
            edited: Some(true),
            ..Default::default()
        },
    ];
    for f in filters {
        for sort in SORTS {
            check(&cat, &spec(f.clone(), *sort, None));
        }
    }
}

#[test]
fn pagination_matches_in_memory() {
    let cat = seeded_catalog();
    let pages = [
        Page {
            offset: 0,
            limit: 2,
        },
        Page {
            offset: 2,
            limit: 3,
        },
        Page {
            offset: 5,
            limit: 10,
        }, // past the end
        Page {
            offset: 100,
            limit: 10,
        }, // entirely past the end
    ];
    for sort in SORTS {
        for p in pages {
            check(&cat, &spec(Filter::default(), *sort, Some(p)));
            check(
                &cat,
                &spec(
                    Filter {
                        min_rating: Some(1),
                        ..Default::default()
                    },
                    *sort,
                    Some(p),
                ),
            );
        }
    }
}

#[test]
fn pagination_with_in_memory_predicate_matches() {
    // `edited`/`folder` can't push into SQL, so paging must happen after the
    // in-memory pass — the case most likely to mis-slice.
    let cat = seeded_catalog();
    for sort in SORTS {
        for p in [
            Page {
                offset: 0,
                limit: 1,
            },
            Page {
                offset: 1,
                limit: 1,
            },
        ] {
            check(
                &cat,
                &spec(
                    Filter {
                        edited: Some(true),
                        ..Default::default()
                    },
                    *sort,
                    Some(p),
                ),
            );
        }
    }
}

#[test]
fn query_attaches_tags_and_full_fields() {
    // Cross-checks compare ids; this pins that the returned assets are fully
    // hydrated (tags included), matching all_assets.
    let cat = seeded_catalog();
    let got = cat
        .query(&spec(
            Filter {
                tag: Some("keep".to_string()),
                ..Default::default()
            },
            Some((SortKey::Filename, SortOrder::Asc)),
            None,
        ))
        .unwrap();
    let want = spec(
        Filter {
            tag: Some("keep".to_string()),
            ..Default::default()
        },
        Some((SortKey::Filename, SortOrder::Asc)),
        None,
    )
    .apply(cat.all_assets().unwrap());
    // Asset has no PartialEq; compare identity + the hydrated fields explicitly.
    assert_eq!(ids(&got), ids(&want));
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g.filename, w.filename);
        assert_eq!(
            g.cull.tags, w.cull.tags,
            "tags must be attached like all_assets"
        );
        assert!(g.cull.tags.contains(&"keep".to_string()));
    }
}

#[test]
fn explicit_expected_results() {
    // A few hard-coded expectations so the suite isn't purely self-referential.
    let cat = seeded_catalog();

    // Rating >= 4, filename ascending.
    let got = cat
        .query(&spec(
            Filter {
                min_rating: Some(4),
                ..Default::default()
            },
            Some((SortKey::Filename, SortOrder::Asc)),
            None,
        ))
        .unwrap();
    let names: Vec<_> = got.iter().map(|a| a.filename.as_str()).collect();
    assert_eq!(names, vec!["fuji.raf", "img_02.arw"]);

    // Capture-time ascending puts the two null-capture rows first (Option::cmp:
    // None < Some), tie-broken by filename: canon_b.cr3 then nikon.nef.
    let got = cat
        .query(&spec(
            Filter::default(),
            Some((SortKey::CaptureTime, SortOrder::Asc)),
            Some(Page {
                offset: 0,
                limit: 2,
            }),
        ))
        .unwrap();
    let names: Vec<_> = got.iter().map(|a| a.filename.as_str()).collect();
    assert_eq!(names, vec!["canon_b.cr3", "nikon.nef"]);

    // Default order (sort = None) puts nulls LAST instead.
    let got = cat.query(&spec(Filter::default(), None, None)).unwrap();
    let last_two: Vec<_> = got
        .iter()
        .rev()
        .take(2)
        .map(|a| a.filename.as_str())
        .collect();
    assert_eq!(last_two, vec!["nikon.nef", "canon_b.cr3"]);
}

#[test]
fn scales_to_a_large_catalog() {
    // Correctness at a size where loading everything would be the slow path this
    // feature avoids. The SQL WHERE + LIMIT means a selective, paged query need
    // not materialize all rows; here we assert it still equals the oracle.
    let cat = Catalog::open_in_memory().unwrap();
    for i in 0..4000u32 {
        let mut md = fake_metadata(
            "Sony",
            "ILCE-1",
            Some(100 + i % 500),
            Some((i % 200) as f64),
        );
        let captured = format!("2026-06-{:02}T{:02}:00:00", 1 + (i % 28), i % 24);
        md.captured_at = Some(captured.clone());
        let na = NewAsset {
            path: format!("/big/img_{i:05}.arw").into(),
            filename: format!("img_{i:05}.arw"),
            content_hash: format!("hash-{i}"),
            file_size: 40_000_000,
            captured_at: Some(captured),
            metadata: md,
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        };
        let id = cat.insert_asset(&na).unwrap();
        cat.set_rating(id, (i % 6) as u8).unwrap();
    }

    let filter = Filter {
        min_rating: Some(4),
        ..Default::default()
    };
    let page = Page {
        offset: 10,
        limit: 25,
    };
    let s = spec(
        filter,
        Some((SortKey::CaptureTime, SortOrder::Desc)),
        Some(page),
    );
    let got = cat.query(&s).unwrap();
    let want = s.apply(cat.all_assets().unwrap());
    assert_eq!(ids(&got), ids(&want));
    assert_eq!(got.len(), 25);
}

/// `ImportFilter::Known`/`Untracked` (#77) must agree between the SQL fast
/// path and the in-memory oracle: the predicate is columnar (`import_id`), so
/// it's expected to hit `Catalog::query`'s fully-pushed path just like
/// `min_rating`/`flag`/etc.
#[test]
fn import_filter_matches_in_memory() {
    let cat = Catalog::open_in_memory().unwrap();
    let tracked_id = cat.begin_import(None).unwrap();
    let other_id = cat.begin_import(None).unwrap();

    let seed = |path: &str, import_id: Option<i64>| {
        let na = NewAsset {
            path: path.into(),
            filename: path.rsplit('/').next().unwrap().to_string(),
            content_hash: format!("hash-{path}"),
            file_size: 1000,
            captured_at: None,
            metadata: fake_metadata("Sony", "ILCE-1", Some(100), Some(35.0)),
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id,
            roll_origin: None,
        };
        cat.insert_asset(&na).unwrap();
    };
    seed("/a/img_01.arw", Some(tracked_id));
    seed("/a/img_02.arw", Some(tracked_id));
    seed("/b/img_03.arw", Some(other_id));
    seed("/c/img_04.arw", None);

    let known_spec = spec(
        Filter {
            import: Some(ImportFilter::Known(tracked_id)),
            ..Default::default()
        },
        None,
        None,
    );
    check(&cat, &known_spec);
    assert_eq!(
        known_spec.apply(cat.all_assets().unwrap()).len(),
        2,
        "both assets from the tracked import, not the other one"
    );

    let untracked_spec = spec(
        Filter {
            import: Some(ImportFilter::Untracked),
            ..Default::default()
        },
        None,
        None,
    );
    check(&cat, &untracked_spec);
    assert_eq!(untracked_spec.apply(cat.all_assets().unwrap()).len(), 1);
}

#[test]
fn photo_summaries_match_visible_assets_in_default_order() {
    let catalog = seeded_catalog();
    let assets = catalog.all_assets().unwrap();
    catalog.hide_assets(&[assets[0].id]).unwrap();
    let expected: Vec<_> = catalog
        .all_assets()
        .unwrap()
        .iter()
        .map(rpe_catalog::PhotoSummary::from)
        .collect();
    assert_eq!(catalog.photo_summaries().unwrap(), expected);
}

#[test]
fn filtered_photo_summaries_match_visible_query_for_each_sort_and_page() {
    let catalog = seeded_catalog();
    let assets = catalog.all_assets().unwrap();
    catalog.hide_assets(&[assets[0].id]).unwrap();
    for key in SortKey::ALL {
        for order in [SortOrder::Asc, SortOrder::Desc] {
            for page in [
                None,
                Some(Page {
                    offset: 1,
                    limit: 2,
                }),
            ] {
                let spec = QuerySpec {
                    filter: Filter {
                        min_rating: Some(2),
                        ..Default::default()
                    },
                    sort: Some((key, order)),
                    page,
                };
                let expected = spec
                    .apply(catalog.all_assets().unwrap())
                    .iter()
                    .map(rpe_catalog::PhotoSummary::from)
                    .collect::<Vec<_>>();
                assert_eq!(
                    catalog.query_photo_summaries(&spec).unwrap(),
                    expected,
                    "{key:?} {order:?} {page:?}"
                );
            }
        }
    }
}

#[test]
fn photo_summary_query_combines_catalog_filter_criteria() {
    let catalog = seeded_catalog();
    let filter = Filter {
        min_rating: Some(4),
        flag: Some(Flag::Pick),
        label: Some(ColorLabel::Red),
        tag: Some("PORTRAIT".into()),
        make: Some("sony".into()),
        model: Some("ilce-1".into()),
        ..Default::default()
    };
    let spec = QuerySpec {
        filter,
        ..Default::default()
    };
    let photos = catalog.query_photo_summaries(&spec).unwrap();
    assert_eq!(photos.len(), 1);
    assert_eq!(photos[0].filename, "img_02.arw");
    assert_eq!(catalog.visible_photo_count().unwrap(), 6);
    catalog.hide_assets(&[photos[0].id]).unwrap();
    assert!(catalog.query_photo_summaries(&spec).unwrap().is_empty());
    assert_eq!(catalog.visible_photo_count().unwrap(), 5);
}

#[test]
fn lightweight_library_locations_match_desktop_folder_tree_and_visibility() {
    let catalog = seeded_catalog();
    let assets = catalog.all_assets().unwrap();
    let first = assets[0].id;
    catalog.hide_assets(&[first]).unwrap();
    let locations = catalog.library_locations().unwrap();
    assert_eq!(locations.len(), assets.len());
    for asset in &assets {
        let row = locations.iter().find(|row| row.id == asset.id).unwrap();
        assert_eq!(row.path, asset.path);
        assert_eq!(row.import_id, asset.import_id);
        assert_eq!(row.hidden, asset.id == first);
        assert_eq!(row.missing, asset.missing);
    }
    assert_eq!(
        rpe_catalog::library_folder_tree(&locations, false),
        rpe_catalog::folder_tree(&catalog.all_assets().unwrap())
    );
    assert_eq!(
        rpe_catalog::library_folder_tree(&locations, true),
        rpe_catalog::folder_tree(&catalog.hidden_assets().unwrap())
    );
}

#[test]
fn batch_tag_changes_are_atomic_and_reuse_existing_tag_spelling() {
    let catalog = seeded_catalog();
    let ids: Vec<_> = catalog.all_assets().unwrap().iter().map(|a| a.id).collect();
    rpe_catalog::batch::tags(&catalog, &ids, "Portrait", true).unwrap();
    for id in &ids {
        assert!(catalog
            .tags_for(*id)
            .unwrap()
            .contains(&"portrait".to_owned()));
    }
    assert_eq!(
        catalog
            .list_tags()
            .unwrap()
            .iter()
            .filter(|(tag, _)| tag.eq_ignore_ascii_case("Portrait"))
            .count(),
        1
    );
    rpe_catalog::batch::tags(&catalog, &ids, "PORTRAIT", false).unwrap();
    assert!(ids.iter().all(|id| !catalog
        .tags_for(*id)
        .unwrap()
        .contains(&"portrait".to_owned())));
    assert!(rpe_catalog::batch::tags(&catalog, &[ids[0], i64::MAX], "Atomic", true).is_err());
    assert!(!catalog
        .tags_for(ids[0])
        .unwrap()
        .contains(&"Atomic".to_owned()));
    assert!(!catalog
        .list_tags()
        .unwrap()
        .iter()
        .any(|(tag, _)| tag == "Atomic"));
}

#[cfg(unix)]
#[test]
fn foreign_windows_paths_use_existing_unknown_folder_semantics() {
    let catalog = seeded_catalog();
    let id = catalog.all_assets().unwrap()[0].id;
    let foreign = std::path::Path::new(r"D:\Travel\RAW\photo.dng");
    catalog.relink_path(id, foreign).unwrap();
    let locations = catalog.library_locations().unwrap();
    let row = locations.iter().find(|row| row.id == id).unwrap();
    assert_eq!(row.path, foreign);
    assert!(FolderFilter::Unknown.matches_path(&row.path));
    assert!(rpe_catalog::library_folder_tree(&locations, false)
        .iter()
        .any(|node| node.path.is_none()));
}

#[test]
fn batch_tags_preserve_case_distinct_legacy_names() {
    let catalog = seeded_catalog();
    let id = catalog.all_assets().unwrap()[0].id;
    catalog.add_tag(id, "Travel").unwrap();
    catalog.add_tag(id, "travel").unwrap();
    assert!(rpe_catalog::batch::tags(&catalog, &[id], "TRAVEL", false).is_err());
    rpe_catalog::batch::tags(&catalog, &[id], "travel", false).unwrap();
    let tags = catalog.tags_for(id).unwrap();
    assert!(tags.contains(&"Travel".into()));
    assert!(!tags.contains(&"travel".into()));
}
