use super::smoke_helpers::*;
use super::*;
use rpe_catalog::{Catalog, FolderFilter, GroupBy, Module};

#[test]
fn sort_default_is_capture_time_ascending() {
    // Deliberately insert out of capture-time order; the default sort
    // (CaptureTime/Asc) must reproduce Catalog::all_assets()' order (#8
    // decision 1), so the default Library view is unchanged.
    let rows: &[(&str, &str)] = &[
        ("zebra.arw", "2026-06-13T09:00:00"),
        ("alpha.arw", "2026-06-13T07:00:00"),
        ("mike.arw", "2026-06-13T08:00:00"),
    ];
    let cat = Catalog::open_in_memory().unwrap();
    for (name, cap) in rows {
        let mut a = fake_asset();
        a.path = format!("/photos/{name}").into();
        a.filename = (*name).to_string();
        a.content_hash = format!("hash-{name}");
        a.captured_at = Some((*cap).to_string());
        a.metadata.captured_at = a.captured_at.clone();
        cat.insert_asset(&a).unwrap();
    }
    let canonical: Vec<AssetId> = cat.all_assets().unwrap().iter().map(|a| a.id).collect();

    let app = RpeApp::new(cat);
    assert_eq!(app.browse.sort().0, SortKey::CaptureTime);
    assert_eq!(app.browse.sort().1, SortOrder::Asc);
    assert_eq!(app.visible_asset_ids(), canonical);
}

#[test]
fn sort_by_rating_desc_orders_grid() {
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 2);
    app.set_rating(ids[1], 5);
    app.set_rating(ids[2], 3);

    app.set_sort(SortKey::Rating, SortOrder::Desc);
    assert_eq!(app.visible_asset_ids(), vec![ids[1], ids[2], ids[0]]);

    app.set_sort(SortKey::Rating, SortOrder::Asc);
    assert_eq!(app.visible_asset_ids(), vec![ids[0], ids[2], ids[1]]);
}

#[test]
fn sort_by_filename_asc_is_alphabetical() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut names = ["charlie.arw", "alpha.arw", "bravo.arw"]
        .into_iter()
        .map(|name| {
            let mut a = fake_asset();
            a.path = format!("/photos/{name}").into();
            a.filename = name.to_string();
            a.content_hash = format!("hash-{name}");
            (name, cat.insert_asset(&a).unwrap())
        })
        .collect::<Vec<_>>();
    names.sort_by_key(|(name, _)| *name);
    let expected: Vec<AssetId> = names.into_iter().map(|(_, id)| id).collect();

    let mut app = RpeApp::new(cat);
    app.set_sort(SortKey::Filename, SortOrder::Asc);
    assert_eq!(app.visible_asset_ids(), expected);
}

#[test]
fn thumb_border_matches_label_color_and_skips_none() {
    assert_eq!(thumb_border(ColorLabel::None), None);
    for label in [
        ColorLabel::Red,
        ColorLabel::Yellow,
        ColorLabel::Green,
        ColorLabel::Blue,
        ColorLabel::Purple,
    ] {
        let stroke = thumb_border(label).expect("labeled thumbnail must have a border");
        assert_eq!(stroke.color, label_color(label));
    }
}

#[test]
fn thumb_tint_dims_only_rejects() {
    assert_eq!(
        thumb_tint(Flag::Reject),
        Some(egui::Color32::from_gray(100))
    );
    assert_eq!(thumb_tint(Flag::Pick), None);
    assert_eq!(thumb_tint(Flag::Unflagged), None);
}

#[test]
fn color_rename_strings() {
    assert_eq!(group_by_label(Some(GroupBy::Label)), "Color");
}

#[test]
fn filmstrip_shows_star_rating() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.set_rating(ids[0], 3);
    app.set_rating(ids[1], 0);

    let harness = filmstrip_harness(app);
    assert!(
        harness.query_by_label(&stars(3)).is_some(),
        "the rated photo's star count must always be visible in the filmstrip"
    );
    assert!(
        harness.query_by_label(&stars(0)).is_some(),
        "an unrated photo still shows its (empty) star row"
    );
}

#[test]
fn filmstrip_shows_flag_indicator() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.set_flag(ids[0], Flag::Pick);
    app.set_flag(ids[1], Flag::Reject);

    let harness = filmstrip_harness(app);
    assert!(
        harness.query_by_label(flag_glyph(Flag::Pick)).is_some(),
        "a picked photo's flag glyph must be visible in the filmstrip"
    );
    assert!(
        harness.query_by_label(flag_glyph(Flag::Reject)).is_some(),
        "a rejected photo's flag glyph must be visible in the filmstrip"
    );
}

/// A photo with more than one Develop version shows a compact `×N` count
/// in the filmstrip; a single-version photo shows nothing extra (#276).
/// The filmstrip must stay exactly one item per photo regardless.
#[test]
fn filmstrip_shows_version_count_indicator() {
    use egui_kittest::kittest::Queryable;
    let (mut app, ids) = app_with_photos(2);
    app.session.set_active(ids[0]);
    app.session.enter_module(Module::Develop);
    app.sync_working();
    app.create_version();
    app.reload_assets();

    let harness = filmstrip_harness(app);
    assert!(
        harness.query_by_label("×2").is_some(),
        "the two-version photo shows a ×2 indicator in the filmstrip"
    );
    assert!(
        harness.query_by_label("×1").is_none(),
        "a single-version photo shows no version-count indicator at all"
    );
}

#[test]
fn sort_grid_filmstrip_and_select_all_order_agree() {
    // Capture-time order deliberately disagrees with rating order, so a
    // materializer that forgets to sort (or sorts inconsistently) shows
    // up as a mismatch between the grid, filmstrip, and select-all order.
    let rows: &[(&str, &str, u8)] = &[
        ("zebra.arw", "2026-06-13T07:00:00", 1),
        ("alpha.arw", "2026-06-13T08:00:00", 5),
        ("mike.arw", "2026-06-13T09:00:00", 3),
    ];
    let cat = Catalog::open_in_memory().unwrap();
    let mut ids = Vec::new();
    for (name, cap, rating) in rows {
        let mut a = fake_asset();
        a.path = format!("/photos/{name}").into();
        a.filename = (*name).to_string();
        a.content_hash = format!("hash-{name}");
        a.captured_at = Some((*cap).to_string());
        a.metadata.captured_at = a.captured_at.clone();
        let id = cat.insert_asset(&a).unwrap();
        cat.set_rating(id, *rating).unwrap();
        ids.push(id);
    }

    let mut app = RpeApp::new(cat);
    app.reload_assets();
    app.session.enter_module(Module::Develop);
    app.set_sort(SortKey::Rating, SortOrder::Desc);

    let grid_order = app.visible_asset_ids();
    let items_order: Vec<AssetId> = visible_items(&app).into_iter().map(|(id, _)| id).collect();

    let mut harness = filmstrip_harness(app);
    harness.run();
    let filmstrip_order: Vec<AssetId> = harness
        .state()
        .visible_assets_ordered()
        .into_iter()
        .map(|a| a.id)
        .collect();

    assert_eq!(grid_order, items_order, "grid ids vs grid items disagree");
    assert_eq!(
        grid_order, filmstrip_order,
        "grid and filmstrip order disagree"
    );
    assert_ne!(
        grid_order, ids,
        "sanity: rating order must differ from capture-time insertion order"
    );
}

#[test]
fn selection_order_agrees_with_grid_sections_when_grouped() {
    // The grid, the Develop filmstrip, and Action::SelectAll must all
    // resolve shift-click/select-all against the same flat order (#8). A
    // regression here (e.g. one call site reading the flat sort order
    // while another reads the grouped/deduped order) would silently
    // desync range-select between views whenever grouping reorders assets
    // relative to the flat sort.
    // Filename-ascending interleaves the two ratings (alpha, bravo,
    // charlie, delta); rating-grouped order pulls the two 2-stars
    // (bravo, delta) together ahead of the two 5-stars (alpha, charlie),
    // so grouping genuinely reshuffles relative to the flat sort.
    let rows: &[(&str, u8)] = &[
        ("alpha.arw", 5),
        ("bravo.arw", 2),
        ("charlie.arw", 5),
        ("delta.arw", 2),
    ];
    let cat = Catalog::open_in_memory().unwrap();
    let mut by_name = std::collections::HashMap::new();
    for (name, rating) in rows {
        let mut a = fake_asset();
        a.path = format!("/photos/{name}").into();
        a.filename = (*name).to_string();
        a.content_hash = format!("hash-{name}");
        let id = cat.insert_asset(&a).unwrap();
        cat.set_rating(id, *rating).unwrap();
        by_name.insert(*name, id);
    }

    let mut app = RpeApp::new(cat);
    app.reload_assets();
    app.set_sort(SortKey::Filename, SortOrder::Asc);
    app.set_group_by(Some(GroupBy::Rating));

    let sections = visible_sections(&app);
    let expected_order = dedup_section_order(&sections);
    // Sanity: grouping really did reorder relative to the flat sort.
    assert_ne!(expected_order, app.visible_asset_ids());
    assert_eq!(
        app.selection_order(),
        expected_order,
        "selection_order must match the grid's grouped/deduped section order"
    );

    // A shift-click range from bravo to alpha (spanning the rating
    // section boundary) — exercised via `Session::select_range`, the same
    // logic `on_thumb_click`'s shift-click branch calls in both the grid
    // and the filmstrip — must select the grouped-order slice, not the
    // flat filename-order slice.
    let order = app.selection_order();
    app.session.select_single(by_name["bravo.arw"]);
    app.session.select_range(&order, by_name["alpha.arw"]);

    let bravo_pos = order
        .iter()
        .position(|id| *id == by_name["bravo.arw"])
        .unwrap();
    let alpha_pos = order
        .iter()
        .position(|id| *id == by_name["alpha.arw"])
        .unwrap();
    let (lo, hi) = if bravo_pos <= alpha_pos {
        (bravo_pos, alpha_pos)
    } else {
        (alpha_pos, bravo_pos)
    };
    assert_eq!(app.session.selection(), &order[lo..=hi]);
}

#[test]
fn sort_tie_break_is_stable_filename() {
    // Two assets tie on rating; the engine's filename tie-break must
    // decide the order deterministically, not insertion order.
    let cat = Catalog::open_in_memory().unwrap();
    let mut zebra = fake_asset();
    zebra.path = "/photos/zebra.arw".into();
    zebra.filename = "zebra.arw".into();
    zebra.content_hash = "hash-zebra".into();
    let zebra_id = cat.insert_asset(&zebra).unwrap();
    cat.set_rating(zebra_id, 3).unwrap();

    let mut alpha = fake_asset();
    alpha.path = "/photos/alpha.arw".into();
    alpha.filename = "alpha.arw".into();
    alpha.content_hash = "hash-alpha".into();
    let alpha_id = cat.insert_asset(&alpha).unwrap();
    cat.set_rating(alpha_id, 3).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_sort(SortKey::Rating, SortOrder::Asc);
    assert_eq!(app.visible_asset_ids(), vec![alpha_id, zebra_id]);

    app.set_sort(SortKey::Rating, SortOrder::Desc);
    assert_eq!(app.visible_asset_ids(), vec![zebra_id, alpha_id]);
}

#[test]
fn sort_bar_combo_and_direction_toggle_update_state() {
    use egui_kittest::kittest::{By, Queryable};
    let (app, _ids) = app_with_photos(3);
    assert_eq!(app.browse.sort().0, SortKey::CaptureTime);
    assert_eq!(app.browse.sort().1, SortOrder::Asc);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.sort_bar(ui), app);
    harness.set_size(egui::vec2(720.0, 60.0));
    harness.run();

    // Direction toggle flips Asc -> Desc.
    harness.get_by_label("⏫").click();
    harness.run();
    assert_eq!(harness.state().browse.sort().1, SortOrder::Desc);

    // Opening the combo (identified by its currently selected value, since
    // it has no separate accessible label) and picking a key updates
    // sort_key.
    harness
        .get(
            By::new()
                .role(egui::accesskit::Role::ComboBox)
                .value("Capture time"),
        )
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Rating")
        .click();
    harness.run();
    assert_eq!(harness.state().browse.sort().0, SortKey::Rating);
}

#[test]
fn group_none_renders_flat_order() {
    // `group_by == None` must produce exactly one section whose id order
    // equals `visible_asset_ids()` — the pre-grouping flat grid (#8).
    let (app, ids) = app_with_photos(3);
    assert_eq!(app.browse.grouping().0, None);
    let sections = visible_sections(&app);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].1, app.visible_asset_ids());
    assert_eq!(sections[0].1, ids);
}

#[test]
fn group_by_rating_sections_in_key_order() {
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 2);
    app.set_rating(ids[1], 5);
    app.set_rating(ids[2], 2);

    app.set_group_by(Some(GroupBy::Rating));
    let sections = visible_sections(&app);

    // Keys are "N star" strings in BTreeMap (lexical) order, matching
    // `rpe_catalog::group` (#8) — single digits sort correctly lexically.
    let keys: Vec<&str> = sections.iter().map(|(k, _)| k.as_str()).collect();
    let mut sorted_keys = keys.clone();
    sorted_keys.sort();
    assert_eq!(keys, sorted_keys, "sections must be in key-sorted order");

    let two_star = sections
        .iter()
        .find(|(k, _)| k == "2 star")
        .expect("2 star section");
    assert_eq!(two_star.1, vec![ids[0], ids[2]]);
    let five_star = sections
        .iter()
        .find(|(k, _)| k == "5 star")
        .expect("5 star section");
    assert_eq!(five_star.1, vec![ids[1]]);
}

#[test]
fn group_within_section_respects_active_sort() {
    // Rating-group two photos that tie on rating but differ in filename;
    // sort by filename descending and confirm the section preserves that
    // order rather than insertion order (#8, decision 3: group over the
    // already-sorted visible list, no per-section re-sort).
    let cat = Catalog::open_in_memory().unwrap();
    let mut zebra = fake_asset();
    zebra.path = "/photos/zebra.arw".into();
    zebra.filename = "zebra.arw".into();
    zebra.content_hash = "hash-zebra".into();
    let zebra_id = cat.insert_asset(&zebra).unwrap();
    cat.set_rating(zebra_id, 3).unwrap();

    let mut alpha = fake_asset();
    alpha.path = "/photos/alpha.arw".into();
    alpha.filename = "alpha.arw".into();
    alpha.content_hash = "hash-alpha".into();
    let alpha_id = cat.insert_asset(&alpha).unwrap();
    cat.set_rating(alpha_id, 3).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_sort(SortKey::Filename, SortOrder::Desc);
    app.set_group_by(Some(GroupBy::Rating));

    let sections = visible_sections(&app);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].1, vec![zebra_id, alpha_id]);
}

#[test]
fn group_keys_match_engine() {
    // Guards GUI/engine keying drift (#8, decision 2): for every asset and
    // dimension, `visible_sections`'s bucket membership must agree with
    // `GroupBy::keys_for`, the same function `rpe_catalog::group` uses.
    let cat = Catalog::open_in_memory().unwrap();
    let mut a = fake_asset_n(0);
    a.filename = "a.arw".into();
    let a_id = cat.insert_asset(&a).unwrap();
    cat.set_rating(a_id, 4).unwrap();
    cat.add_tag(a_id, "birds").unwrap();
    cat.add_tag(a_id, "wildlife").unwrap();

    let mut b = fake_asset_n(1);
    b.filename = "b.arw".into();
    let b_id = cat.insert_asset(&b).unwrap();

    let mut app = RpeApp::new(cat);
    app.reload_assets();

    for by in GroupBy::ALL {
        app.set_group_by(Some(by));
        let sections = visible_sections(&app);
        for (id, asset) in [
            (a_id, app.asset(a_id).unwrap().clone()),
            (b_id, app.asset(b_id).unwrap().clone()),
        ] {
            let expected_keys = by.keys_for(&asset);
            for k in &expected_keys {
                let (_, ids) = sections
                    .iter()
                    .find(|(key, _)| key == k)
                    .unwrap_or_else(|| panic!("missing section {k:?} for {by:?}"));
                assert!(ids.contains(&id), "section {k:?} missing asset {id}");
            }
        }
    }
}

#[test]
fn group_by_tag_multitag_asset_in_multiple_sections() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut a = fake_asset_n(0);
    a.filename = "a.arw".into();
    let id = cat.insert_asset(&a).unwrap();
    cat.add_tag(id, "birds").unwrap();
    cat.add_tag(id, "wildlife").unwrap();

    let mut app = RpeApp::new(cat);
    app.reload_assets();
    app.set_group_by(Some(GroupBy::Tag));

    let sections = visible_sections(&app);
    let membership = sections.iter().filter(|(_, ids)| ids.contains(&id)).count();
    assert_eq!(membership, 2, "multi-tag asset must join both tag sections");
}

#[test]
fn group_tag_selection_order_dedupes_first_occurrence() {
    // The flat `order` passed to `on_thumb_click`/`select_range` must
    // dedupe an id that appears in multiple Tag sections, keeping its
    // first occurrence's position — otherwise shift-range math double
    // counts it (#8, decision 6, the load-bearing hazard).
    let cat = Catalog::open_in_memory().unwrap();
    let mut multi = fake_asset_n(0);
    multi.filename = "a.arw".into();
    let multi_id = cat.insert_asset(&multi).unwrap();
    cat.add_tag(multi_id, "birds").unwrap();
    cat.add_tag(multi_id, "wildlife").unwrap();

    let mut single = fake_asset_n(1);
    single.filename = "b.arw".into();
    let single_id = cat.insert_asset(&single).unwrap();
    cat.add_tag(single_id, "birds").unwrap();

    let mut app = RpeApp::new(cat);
    app.reload_assets();
    app.set_group_by(Some(GroupBy::Tag));

    let sections = visible_sections(&app);
    // Reproduce library_view's flat-order construction.
    let mut order: Vec<AssetId> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, ids) in &sections {
        for id in ids {
            if seen.insert(*id) {
                order.push(*id);
            }
        }
    }

    let occurrences = order.iter().filter(|id| **id == multi_id).count();
    assert_eq!(occurrences, 1, "deduped order must list each id once");
    assert!(order.contains(&single_id));
}

#[test]
fn group_partitions_filtered_set_only() {
    // Grouping must partition the already-filtered visible list, never the
    // full catalog (#8, decision 8).
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 5);
    app.set_rating(ids[1], 2);
    app.set_rating(ids[2], 5);

    app.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::AtLeast(5)),
        ..Default::default()
    });
    app.set_group_by(Some(GroupBy::Rating));

    let sections = visible_sections(&app);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].0, "5 star");
    let all_ids: Vec<AssetId> = sections.iter().flat_map(|(_, ids)| ids.clone()).collect();
    assert!(
        !all_ids.contains(&ids[1]),
        "filtered-out asset must not appear"
    );
}

#[test]
fn group_bar_combo_updates_state() {
    use egui_kittest::kittest::{By, Queryable};
    let (app, _ids) = app_with_photos(3);
    assert_eq!(app.browse.grouping().0, None);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.group_bar(ui), app);
    harness.set_size(egui::vec2(720.0, 60.0));
    harness.run();

    harness
        .get(
            By::new()
                .role(egui::accesskit::Role::ComboBox)
                .value("None"),
        )
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Date")
        .click();
    harness.run();
    assert_eq!(harness.state().browse.grouping().0, Some(GroupBy::Date));

    harness
        .get(
            By::new()
                .role(egui::accesskit::Role::ComboBox)
                .value("Date"),
        )
        .click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "None")
        .click();
    harness.run();
    assert_eq!(harness.state().browse.grouping().0, None);
}

#[test]
fn collapsed_group_hides_thumbnails_but_keeps_selection_order() {
    // Decision 4 (#8 follow-up): collapsing a section is view-only. The
    // flat `selection_order()` that shift-range/arrow-nav resolve
    // positions against must still include the collapsed section's ids
    // in their normal position, even though `library_view` skips
    // rendering that section's thumbnails.
    let (mut app, ids) = app_with_photos(3);
    app.set_rating(ids[0], 5);
    app.set_rating(ids[1], 2);
    app.set_rating(ids[2], 5);
    app.set_group_by(Some(GroupBy::Rating));

    let before = app.selection_order();
    app.browse.toggle_collapsed("5 star");
    let after = app.selection_order();

    assert_eq!(
        before, after,
        "collapsing a section must not change selection order"
    );
    assert!(after.contains(&ids[0]));
    assert!(after.contains(&ids[2]));

    // The rendering hazard: `library_view` checks
    // `collapsed_groups.contains(key)` per section before drawing its
    // thumbnails, so the collapsed "5 star" section's ids are absent from
    // what actually gets rendered even though they remain in
    // `selection_order()`.
    let sections = visible_sections(&app);
    let rendered: Vec<AssetId> = sections
        .iter()
        .filter(|(key, _)| !app.browse.is_collapsed(key))
        .flat_map(|(_, ids)| ids.clone())
        .collect();
    assert!(!rendered.contains(&ids[0]));
    assert!(!rendered.contains(&ids[2]));
    assert!(rendered.contains(&ids[1]));
}

#[test]
fn switching_group_by_clears_collapsed_state() {
    // `collapsed_groups` is keyed by the bare display-key string, which
    // isn't namespaced by dimension — e.g. a Tag named "reject" would
    // collide with Flag's "reject" section. Switching dimensions clears
    // collapse state so a section can't render pre-collapsed under a
    // dimension the user never touched.
    let (mut app, ids) = app_with_photos(2);
    app.set_flag(ids[0], Flag::Reject);
    app.set_group_by(Some(GroupBy::Flag));
    app.browse.toggle_collapsed("reject");
    assert!(app.browse.is_collapsed("reject"));

    app.set_group_by(Some(GroupBy::Tag));
    assert!(
        !app.browse.is_collapsed("reject"),
        "collapse state must not survive a group-by dimension switch"
    );
}

#[test]
fn toggle_collapse_via_header() {
    use egui_kittest::kittest::{By, Queryable};
    let (mut app, ids) = app_with_photos(2);
    app.set_rating(ids[0], 3);
    app.set_rating(ids[1], 3);
    app.set_group_by(Some(GroupBy::Rating));
    assert!(!app.browse.is_collapsed("3 star"));

    let mut harness = egui_kittest::Harness::new_ui_state(
        |ui, app: &mut RpeApp| {
            let caret = if app.browse.is_collapsed("3 star") {
                "▶"
            } else {
                "▼"
            };
            if ui
                .add(egui::Label::new(format!("{caret} 3 star (2)")).sense(egui::Sense::click()))
                .clicked()
            {
                app.browse.toggle_collapsed("3 star");
            }
        },
        app,
    );
    harness.set_size(egui::vec2(720.0, 60.0));
    harness.run();

    harness.get(By::new().label("▼ 3 star (2)")).click();
    harness.run();
    assert!(harness.state().browse.is_collapsed("3 star"));

    harness.get(By::new().label("▶ 3 star (2)")).click();
    harness.run();
    assert!(!harness.state().browse.is_collapsed("3 star"));
}

#[test]
fn group_order_flip_reverses_sections() {
    let (mut app, ids) = app_with_photos(3);
    app.set_label(ids[0], ColorLabel::Blue);
    app.set_label(ids[1], ColorLabel::Red);
    app.set_label(ids[2], ColorLabel::Green);
    app.set_group_by(Some(GroupBy::Label));

    assert_eq!(app.browse.grouping().1, SortOrder::Asc);
    let asc_keys: Vec<String> = visible_sections(&app).into_iter().map(|(k, _)| k).collect();

    app.set_group_order(SortOrder::Desc);
    let desc_keys: Vec<String> = visible_sections(&app).into_iter().map(|(k, _)| k).collect();

    let mut reversed = desc_keys.clone();
    reversed.reverse();
    assert_eq!(asc_keys, reversed);
    assert_ne!(asc_keys, desc_keys, "labels aren't a palindrome order");
}

#[test]
fn group_order_flip_does_not_change_within_section_order() {
    // Decision 5 (#8 follow-up): the group-order flip reorders which
    // section heads the list, but must not touch photo order within any
    // one section — that's `sort_order`'s job, not `group_order`'s.
    let cat = Catalog::open_in_memory().unwrap();
    let mut zebra = fake_asset_n(0);
    zebra.path = "/photos/zebra.arw".into();
    zebra.filename = "zebra.arw".into();
    zebra.content_hash = "hash-zebra".into();
    let zebra_id = cat.insert_asset(&zebra).unwrap();
    cat.set_rating(zebra_id, 3).unwrap();

    let mut alpha = fake_asset_n(1);
    alpha.path = "/photos/alpha.arw".into();
    alpha.filename = "alpha.arw".into();
    alpha.content_hash = "hash-alpha".into();
    let alpha_id = cat.insert_asset(&alpha).unwrap();
    cat.set_rating(alpha_id, 3).unwrap();

    let mut app = RpeApp::new(cat);
    app.set_sort(SortKey::Filename, SortOrder::Desc);
    app.set_group_by(Some(GroupBy::Rating));

    let asc_section = visible_sections(&app)
        .into_iter()
        .find(|(k, _)| k == "3 star")
        .unwrap();
    app.set_group_order(SortOrder::Desc);
    let desc_section = visible_sections(&app)
        .into_iter()
        .find(|(k, _)| k == "3 star")
        .unwrap();

    assert_eq!(asc_section.1, vec![zebra_id, alpha_id]);
    assert_eq!(
        asc_section.1, desc_section.1,
        "within-section order must be identical regardless of group_order"
    );
}

#[test]
fn group_flip_toggle_updates_state() {
    use egui_kittest::kittest::Queryable;
    let (mut app, _ids) = app_with_photos(2);
    app.set_group_by(Some(GroupBy::Date));
    assert_eq!(app.browse.grouping().1, SortOrder::Asc);

    let mut harness =
        egui_kittest::Harness::new_ui_state(|ui, app: &mut RpeApp| app.group_bar(ui), app);
    harness.set_size(egui::vec2(720.0, 60.0));
    harness.run();

    harness.get_by_label("⏫").click();
    harness.run();
    assert_eq!(harness.state().browse.grouping().1, SortOrder::Desc);

    harness.get_by_label("⏬").click();
    harness.run();
    assert_eq!(harness.state().browse.grouping().1, SortOrder::Asc);
}

#[test]
fn relink_report_reloads_repaired_paths_and_status() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut asset = fake_asset_n(0);
    asset.path = "/missing/a.arw".into();
    asset.filename = "a.arw".into();
    let id = cat.insert_asset(&asset).unwrap();
    cat.set_missing(id, true).unwrap();

    let mut app = RpeApp::new(cat);
    let repaired = PathBuf::from("/recovered/a.arw");
    app.session.catalog.relink_path(id, &repaired).unwrap();
    app.apply_relink_report(RelinkReport {
        relinked: vec![(id, repaired.clone())],
        still_missing: Vec::new(),
        not_searched: 0,
        candidates_hashed: 1,
        ..Default::default()
    });

    let asset = app.asset(id).unwrap();
    assert_eq!(asset.path, repaired);
    assert!(!asset.missing);
    assert!(app.status.contains("relinked 1"));
    assert!(app.status.contains("0 still missing"));
}

#[test]
fn relink_report_preserves_folder_filter_after_reload() {
    let cat = Catalog::open_in_memory().unwrap();
    let mut bird = fake_asset_n(0);
    bird.path = "/library/birds/a.arw".into();
    let bird_id = cat.insert_asset(&bird).unwrap();
    cat.set_missing(bird_id, true).unwrap();
    let mut mammal = fake_asset_n(1);
    mammal.path = "/library/mammals/b.arw".into();
    let mammal_id = cat.insert_asset(&mammal).unwrap();

    let mut app = RpeApp::new(cat);
    app.session.set_active(mammal_id);
    app.set_library_filter(Some(LibraryFilter::Folder(FolderFilter::known(
        "/library/birds",
    ))));
    assert_eq!(app.session.active_id(), Some(bird_id));

    let repaired = PathBuf::from("/library/birds/recovered-a.arw");
    app.session.catalog.relink_path(bird_id, &repaired).unwrap();
    app.apply_relink_report(RelinkReport {
        relinked: vec![(bird_id, repaired)],
        still_missing: Vec::new(),
        not_searched: 0,
        candidates_hashed: 1,
        ..Default::default()
    });

    assert_eq!(app.visible_asset_ids(), vec![bird_id]);
    assert_eq!(app.session.active_id(), Some(bird_id));
    assert!(!app.asset(bird_id).unwrap().missing);
}

#[test]
fn navigation_swaps_the_edit_buffer_and_resets_history() {
    let (mut app, ids) = app_with_photos(2);

    // Edit photo 0 (a settled slider drag) and enter crop mode.
    app.develop.working_mut().exposure = 1.25;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    app.enter_crop_mode();

    // Step to photo 1: fresh buffer, fresh history, crop mode dropped.
    app.navigate(1);
    app.sync_working();
    assert_eq!(app.develop.working_id, Some(ids[1]));
    assert_eq!(app.develop.working().exposure, 0.0);
    assert!(app.develop.history.undo.is_empty());
    assert!(app.crop_edit().is_none());

    // ...and back: photo 0's persisted edit comes back with it.
    app.navigate(-1);
    app.sync_working();
    assert_eq!(app.develop.working().exposure, 1.25);
}
