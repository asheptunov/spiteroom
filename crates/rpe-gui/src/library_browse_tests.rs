//! Pure state-transition tests for [`LibraryBrowse`] (#392): filter, sort,
//! group, and collapse behavior over an in-memory catalog snapshot. No egui,
//! no `egui_kittest` harness.

use super::*;
use crate::library_filter::{CullFilter, LibraryFilter, RatingFilter, RatingOp};
use rpe_catalog::{Catalog, NewAsset};
use rpe_catalog::{ColorLabel, Flag, FolderFilter};
use rpe_core::metadata::{ImageMetadata, Orientation};
use rpe_core::DevelopSettings;

fn metadata() -> ImageMetadata {
    ImageMetadata {
        make: "Sony".into(),
        model: "ILCE-1M2".into(),
        lens: None,
        iso: Some(125),
        shutter_speed: Some(1.0 / 250.0),
        aperture: Some(4.0),
        focal_length: Some(600.0),
        captured_at: None,
        orientation: Orientation::Normal,
        width: 64,
        height: 48,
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
    }
}

fn snapshot(cat: &Catalog) -> AssetSnapshot {
    let mut s = AssetSnapshot::default();
    s.replace_all(cat.all_assets().unwrap());
    s
}

/// A catalog of `n` photos named `0.arw`..`(n-1).arw` under `/photos`,
/// captured an hour apart so capture-time order is deterministic, plus the
/// snapshot the browsing methods read. No egui involved.
fn fixture(n: usize) -> (AssetSnapshot, Vec<AssetId>, Catalog) {
    let cat = Catalog::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for i in 0..n {
        let mut md = metadata();
        md.captured_at = Some(format!("2026-06-13T0{i}:00:00"));
        ids.push(
            cat.insert_asset(&NewAsset {
                path: format!("/photos/{i}.arw").into(),
                filename: format!("{i}.arw"),
                content_hash: format!("hash-{i}"),
                file_size: 1024,
                captured_at: md.captured_at.clone(),
                metadata: md,
                develop: DevelopSettings::default(),
                frame_index: 0,
                import_id: None,
                roll_origin: None,
            })
            .unwrap(),
        );
    }
    let assets = snapshot(&cat);
    (assets, ids, cat)
}

#[test]
fn default_sort_is_a_no_op_on_the_catalog_order() {
    let (assets, ids, _cat) = fixture(3);
    let browse = LibraryBrowse::default();
    assert_eq!(browse.sort().0, SortKey::CaptureTime);
    assert_eq!(browse.sort().1, SortOrder::Asc);
    assert_eq!(browse.visible_asset_ids(&assets), ids);
}

#[test]
fn set_sort_reorders_and_direction_reverses() {
    let (_, ids, cat) = fixture(3);
    cat.set_rating(ids[0], 2).unwrap();
    cat.set_rating(ids[1], 5).unwrap();
    cat.set_rating(ids[2], 3).unwrap();
    let assets = snapshot(&cat);

    let mut browse = LibraryBrowse::default();
    browse.set_sort(SortKey::Rating, SortOrder::Desc);
    assert_eq!(
        browse.visible_asset_ids(&assets),
        vec![ids[1], ids[2], ids[0]]
    );
    browse.set_sort(SortKey::Rating, SortOrder::Asc);
    assert_eq!(
        browse.visible_asset_ids(&assets),
        vec![ids[0], ids[2], ids[1]]
    );
}

#[test]
fn cull_filter_narrows_the_visible_set_and_the_count() {
    let (_, ids, cat) = fixture(3);
    cat.set_rating(ids[1], 3).unwrap();
    cat.set_rating(ids[2], 5).unwrap();
    let assets = snapshot(&cat);

    let mut browse = LibraryBrowse::default();
    assert!(!browse.cull_filter().is_active());
    assert_eq!(browse.visible_count(&assets), 3);

    browse.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(3)),
        ..CullFilter::default()
    });
    assert!(browse.cull_filter().is_active());
    assert_eq!(browse.visible_asset_ids(&assets), vec![ids[1], ids[2]]);
    assert_eq!(browse.visible_count(&assets), 2);

    browse.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Unrated),
        ..CullFilter::default()
    });
    assert_eq!(browse.visible_asset_ids(&assets), vec![ids[0]]);

    browse.set_cull_filter(CullFilter::default());
    assert!(!browse.cull_filter().is_active());
    assert_eq!(browse.visible_count(&assets), 3);
}

#[test]
fn rating_op_cycles_like_lightroom_and_survives_clearing_the_filter() {
    let mut browse = LibraryBrowse::default();
    assert_eq!(browse.rating_op(), RatingOp::AtLeast);
    browse.set_rating_op(browse.rating_op().cycle());
    assert_eq!(browse.rating_op(), RatingOp::Exactly);
    browse.set_rating_op(browse.rating_op().cycle());
    assert_eq!(browse.rating_op(), RatingOp::AtMost);
    browse.set_rating_op(browse.rating_op().cycle());
    assert_eq!(browse.rating_op(), RatingOp::AtLeast);

    assert_eq!(RatingOp::AtMost.apply(2), RatingFilter::AtMost(2));
    browse.set_rating_op(RatingOp::AtMost);
    browse.set_cull_filter(CullFilter {
        rating: Some(RatingOp::AtMost.apply(2)),
        ..CullFilter::default()
    });
    browse.set_cull_filter(CullFilter::default());
    assert_eq!(
        browse.rating_op(),
        RatingOp::AtMost,
        "the comparator lives outside CullFilter precisely so clearing keeps it"
    );
}

#[test]
fn library_filter_and_cull_filter_compose() {
    let (_, ids, cat) = fixture(3);
    cat.set_rating(ids[2], 5).unwrap();
    let assets = snapshot(&cat);

    let mut browse = LibraryBrowse::default();
    browse.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        std::path::PathBuf::from("/photos"),
    ))));
    assert!(browse.library_filter().is_some());
    assert_eq!(browse.visible_count(&assets), 3);

    browse.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Exactly(5)),
        ..CullFilter::default()
    });
    assert_eq!(browse.visible_asset_ids(&assets), vec![ids[2]]);

    // Clearing the sidebar selection leaves the filter bar criteria in
    // force -- the two are orthogonal.
    browse.set_library_filter(None);
    assert!(browse.library_filter().is_none());
    assert_eq!(browse.visible_asset_ids(&assets), vec![ids[2]]);
}

#[test]
fn label_and_flag_filters_are_exact() {
    let (_, ids, cat) = fixture(3);
    cat.set_label(ids[0], ColorLabel::Red).unwrap();
    cat.set_flag(ids[1], Flag::Pick).unwrap();
    let assets = snapshot(&cat);

    let mut browse = LibraryBrowse::default();
    browse.set_cull_filter(CullFilter {
        label: Some(ColorLabel::Red),
        ..CullFilter::default()
    });
    assert_eq!(browse.visible_asset_ids(&assets), vec![ids[0]]);

    // `Some(ColorLabel::None)` is "unlabeled only", not "no filter".
    browse.set_cull_filter(CullFilter {
        label: Some(ColorLabel::None),
        ..CullFilter::default()
    });
    assert_eq!(browse.visible_asset_ids(&assets), vec![ids[1], ids[2]]);

    browse.set_cull_filter(CullFilter {
        flag: Some(Flag::Pick),
        ..CullFilter::default()
    });
    assert_eq!(browse.visible_asset_ids(&assets), vec![ids[1]]);
}

#[test]
fn ungrouped_sections_are_one_flat_section_equal_to_visible_ids() {
    let (assets, _ids, _cat) = fixture(3);
    let browse = LibraryBrowse::default();
    assert!(browse.grouping().0.is_none());
    let visible = browse.visible_assets_ordered(&assets);
    let sections = browse.group_sections(&visible);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].0, "");
    assert_eq!(sections[0].1, browse.visible_asset_ids(&assets));
    assert_eq!(
        browse.selection_order(&assets),
        browse.visible_asset_ids(&assets)
    );
}

#[test]
fn group_order_reverses_sections_without_touching_within_section_order() {
    let (_, ids, cat) = fixture(4);
    cat.set_rating(ids[0], 5).unwrap();
    cat.set_rating(ids[1], 5).unwrap();
    cat.set_rating(ids[2], 3).unwrap();
    cat.set_rating(ids[3], 3).unwrap();
    let assets = snapshot(&cat);

    let mut browse = LibraryBrowse::default();
    browse.set_group_by(Some(GroupBy::Rating));
    assert!(browse.grouping().0.is_some());
    let visible = browse.visible_assets_ordered(&assets);
    let asc = browse.group_sections(&visible);
    assert!(asc.len() > 1, "fixture must produce multiple sections");

    browse.set_group_order(SortOrder::Desc);
    assert_eq!(browse.grouping().1, SortOrder::Desc);
    let desc = browse.group_sections(&visible);

    let asc_keys: Vec<&String> = asc.iter().map(|(k, _)| k).collect();
    let mut desc_keys: Vec<&String> = desc.iter().map(|(k, _)| k).collect();
    desc_keys.reverse();
    assert_eq!(asc_keys, desc_keys, "section order must simply reverse");
    for (key, section_ids) in &asc {
        let other = desc.iter().find(|(k, _)| k == key).expect("same sections");
        assert_eq!(
            &other.1, section_ids,
            "within-section order must be identical regardless of group_order"
        );
    }
}

#[test]
fn switching_group_by_clears_collapsed_state() {
    let mut browse = LibraryBrowse::default();
    browse.set_group_by(Some(GroupBy::Flag));
    browse.toggle_collapsed("reject");
    assert!(browse.is_collapsed("reject"));

    // Collapse keys are not namespaced by dimension, so a switch clears
    // them rather than risking a cross-dimension key collision.
    browse.set_group_by(Some(GroupBy::Tag));
    assert!(!browse.is_collapsed("reject"));
}

#[test]
fn toggle_collapsed_round_trips() {
    let mut browse = LibraryBrowse::default();
    // `is_collapsed` reports false while ungrouped, so group first.
    browse.set_group_by(Some(GroupBy::Rating));
    browse.toggle_collapsed("3 star");
    assert!(browse.is_collapsed("3 star"));
    browse.toggle_collapsed("3 star");
    assert!(!browse.is_collapsed("3 star"));
}

#[test]
fn collapsing_a_section_does_not_change_selection_order() {
    let (_, ids, cat) = fixture(3);
    cat.set_rating(ids[0], 5).unwrap();
    let assets = snapshot(&cat);

    let mut browse = LibraryBrowse::default();
    browse.set_group_by(Some(GroupBy::Rating));
    let before = browse.selection_order(&assets);
    let visible = browse.visible_assets_ordered(&assets);
    let key = browse.group_sections(&visible)[0].0.clone();
    browse.toggle_collapsed(&key);
    assert_eq!(
        browse.selection_order(&assets),
        before,
        "collapse is view-only; the flat order keeps a collapsed section ids in position"
    );
}

#[test]
fn dedup_section_order_keeps_first_occurrence() {
    // Mirrors GroupBy::Tag, where a multi-tagged asset appears in more
    // than one section but needs one canonical position.
    let sections = vec![("x".to_string(), vec![1, 2]), ("y".to_string(), vec![2, 3])];
    assert_eq!(dedup_section_order(&sections), vec![1, 2, 3]);
}
