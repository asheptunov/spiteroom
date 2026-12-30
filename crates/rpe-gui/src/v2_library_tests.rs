//! Drive native panel controls with pointer input, including both sides
//! of the catalog write/read boundary.
use super::*;
use crate::smoke_helpers::{app_with_photos, fake_asset_n};
use egui_kittest::kittest::{By, Queryable};
use egui_kittest::Harness;

type Surface = Harness<'static, RpeApp>;

fn surface(app: RpeApp, side: Side) -> Surface {
    let mut h = Harness::new_ui_state(move |ui, app: &mut RpeApp| panel(app, side, ui), app);
    h.set_size(egui::vec2(
        if side == Side::Bottom { 520. } else { 340. },
        680.,
    ));
    crate::v2::enable(&h.ctx, true);
    h.run();
    h
}

fn click(h: &mut Surface, label: &str) {
    h.get_by_label(label).click();
    h.run();
}

#[test]
fn filter_lens_cycles_star_comparisons_and_unrated() {
    let (mut app, ids) = app_with_photos(4);
    app.session.enter_module(Module::Library);
    for (i, n) in [0, 1, 3, 5].into_iter().enumerate() {
        app.set_rating(ids[i], n);
    }
    let mut h = surface(app, Side::Top);
    click(&mut h, "3★");
    assert_eq!(h.state().visible_asset_ids(), ids[2..]);
    click(&mut h, "exactly");
    assert_eq!(h.state().visible_asset_ids(), [ids[2]]);
    click(&mut h, "more than");
    assert_eq!(h.state().visible_asset_ids(), [ids[3]]);
    click(&mut h, "less than");
    assert_eq!(h.state().visible_asset_ids(), ids[..2]);
    click(&mut h, "not equal to");
    assert_eq!(h.state().visible_asset_ids(), [ids[0], ids[1], ids[3]]);
    click(&mut h, "at most");
    assert_eq!(h.state().visible_asset_ids(), ids[..3]);
    click(&mut h, "Unrated");
    assert_eq!(h.state().visible_asset_ids(), [ids[0]]);
    h.get_all_by_label("Reset").next().unwrap().click();
    h.run();
    assert_eq!(h.state().visible_asset_ids(), ids);
}

#[test]
fn filter_lens_combines_flags_colors_and_tags() {
    let (mut app, ids) = app_with_photos(4);
    app.session.enter_module(Module::Library);
    app.set_flag(ids[0], Flag::Pick);
    app.set_flag(ids[1], Flag::Pick);
    app.set_label(ids[0], ColorLabel::Red);
    app.set_label(ids[2], ColorLabel::Red);
    app.session.select_single(ids[2]);
    app.add_tag_to_targets("portrait");
    let mut h = surface(app, Side::Top);
    click(&mut h, "Picked");
    click(&mut h, "Red");
    assert_eq!(h.state().visible_asset_ids(), [ids[0]]);
    click(&mut h, "Unflagged");
    click(&mut h, "Unlabeled");
    assert_eq!(h.state().visible_asset_ids(), [ids[3]]);
    h.get_all_by_label("Reset").next().unwrap().click();
    h.run();
    assert_eq!(h.state().visible_asset_ids(), ids);
    h.get(
        By::new()
            .role(egui::accesskit::Role::ComboBox)
            .value("All tags"),
    )
    .click();
    h.run();
    click(&mut h, "portrait");
    assert_eq!(h.state().visible_asset_ids(), [ids[2]]);
}

#[test]
fn properties_select_all_and_bulk_rating_respect_the_filtered_grid() {
    let (mut app, ids) = app_with_photos(4);
    app.session.enter_module(Module::Library);
    app.set_flag(ids[0], Flag::Pick);
    app.set_flag(ids[2], Flag::Pick);
    app.set_cull_filter(CullFilter {
        flag: Some(Flag::Pick),
        ..Default::default()
    });
    let mut h = surface(app, Side::Right);
    click(&mut h, "Select all");
    assert_eq!(h.state().session.selection(), &[ids[0], ids[2]]);
    click(&mut h, "4★");
    for (i, id) in ids.into_iter().enumerate() {
        let a = h.state().session.catalog.get(id).unwrap().unwrap();
        assert_eq!(a.cull.rating, if i % 2 == 0 { 4 } else { 0 });
    }
}

#[test]
fn rating_lens_persists_stars_flags_and_label_membership() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("review.sqlite");
    let cat = Catalog::open(&path).unwrap();
    let id = cat.insert_asset(&fake_asset_n(0)).unwrap();
    let mut app = RpeApp::new(cat);
    app.session.select_single(id);
    app.session.enter_module(Module::Develop);
    let mut h = surface(app, Side::Left);
    for n in 1..=5 {
        click(&mut h, &format!("{n}★"));
        assert_eq!(h.state().asset(id).unwrap().cull.rating, n);
    }
    click(&mut h, "5★");
    assert_eq!(
        h.state()
            .session
            .catalog
            .get(id)
            .unwrap()
            .unwrap()
            .cull
            .rating,
        0
    );
    click(&mut h, "3★");
    for (text, flag) in [
        ("Pick", Flag::Pick),
        ("Reject", Flag::Reject),
        ("Unflag", Flag::Unflagged),
    ] {
        click(&mut h, text);
        assert_eq!(h.state().asset(id).unwrap().cull.flag, flag);
        assert_eq!(
            h.state()
                .session
                .catalog
                .get(id)
                .unwrap()
                .unwrap()
                .cull
                .flag,
            flag
        );
    }
    for (label, text) in LABELS.into_iter().take(5) {
        click(&mut h, text);
        let filter = CullFilter {
            label: Some(label),
            ..Default::default()
        };
        assert!(filter.matches(h.state().asset(id).unwrap()));
        if label != ColorLabel::None {
            click(&mut h, text);
            assert!(!filter.matches(h.state().asset(id).unwrap()));
        }
    }
    click(&mut h, "Blue");
    click(&mut h, "Pick");
    drop(h);
    let mut reopened = RpeApp::new(Catalog::open(&path).unwrap());
    reopened.session.enter_module(Module::Library);
    assert_eq!(reopened.asset(id).unwrap().cull.rating, 3);
    reopened.set_cull_filter(CullFilter {
        rating: Some(RatingFilter::Exactly(3)),
        flag: Some(Flag::Pick),
        label: Some(ColorLabel::Blue),
        ..Default::default()
    });
    assert_eq!(reopened.visible_asset_ids(), [id]);
}

#[test]
fn gallery_double_click_checks_the_target_and_opens_only_the_second_tile() {
    let (mut app, ids) = app_with_photos(3);
    app.session.enter_module(Module::Library);
    let mut h = crate::smoke_helpers::thumb_gate_harness(app, Module::Library, grid);
    h.run();
    crate::smoke_helpers::settle_thumbs(&mut h);
    let click_at = |h: &mut Surface, x: f32, n: usize| {
        let pos = egui::pos2(x, 90.);
        let events = &mut h.input_mut().events;
        events.push(egui::Event::PointerMoved(pos));
        for _ in 0..n {
            for pressed in [true, false] {
                events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                });
            }
        }
        h.step();
    };
    click_at(&mut h, 100., 1);
    click_at(&mut h, 310., 1);
    assert_eq!(h.state().session.active_id(), Some(ids[1]));
    assert_eq!(h.state().session.module(), Module::Library);
    click_at(&mut h, 540., 2);
    assert_eq!(h.state().session.active_id(), Some(ids[2]));
    assert_eq!(h.state().session.module(), Module::Develop);
}

#[test]
fn collection_range_and_toggle_target_all_member_photos() {
    use picks::Pick;
    let (mut app, ids) = app_with_photos(5);
    let groups: Vec<_> = ids
        .chunks(2)
        .enumerate()
        .map(|(n, chunk)| tiles::Collection {
            filter: albums::Key::Import(ImportFilter::Known(n as i64)),
            ids: chunk.to_vec(),
            name: format!("Group {n}"),
        })
        .collect();
    cards::pick(&mut app, &groups, Pick::Only, groups[0].filter);
    assert_eq!(app.session.selection(), &ids[..2]);
    cards::pick(&mut app, &groups, Pick::Range, groups[2].filter);
    assert_eq!(app.session.selection(), ids);
    cards::pick(&mut app, &groups, Pick::Toggle, groups[1].filter);
    assert_eq!(app.session.selection(), &[ids[0], ids[1], ids[4]]);
}

#[test]
fn actions_compare_preserves_selection_on_back() {
    let (mut app, ids) = app_with_photos(3);
    app.session.enter_module(Module::Library);
    app.session.select([ids[0], ids[2]]);
    let mut h = surface(app, Side::Bottom);
    click(&mut h, "Compare");
    assert_eq!(h.state().review.pair, Some([ids[0], ids[2]]));
    back(h.state_mut(), &egui::Context::default());
    assert!(!comparing(h.state()));
    h.state_mut().review.pair = Some([ids[0], ids[2]]);
    assert!(escape(h.state_mut()));
    assert!(!comparing(h.state()));
    assert_eq!(h.state().session.selection(), &[ids[0], ids[2]]);
}

#[test]
fn comparing_two_photos_labels_both_while_before_is_held() {
    let (mut app, ids) = app_with_photos(2);
    let ctx = egui::Context::default();
    crate::v2::enable(&ctx, true);
    let mut labels = |events: Vec<egui::Event>| {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| select::compare(&mut app, ui, [ids[0], ids[1]]));
        out.shapes
            .iter()
            .filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().ends_with("· Before")))
            .count()
    };
    let key = |pressed| egui::Event::Key {
        key: egui::Key::Backslash,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Default::default(),
    };
    assert_eq!(labels(vec![]), 0);
    assert_eq!(labels(vec![key(true)]), 2, "one label on each photo");
    assert_eq!(labels(vec![key(false)]), 0);
}

#[test]
fn filtering_cannot_leave_hidden_bulk_targets() {
    let (mut app, ids) = app_with_photos(4);
    app.session.enter_module(Module::Library);
    app.session.select_all(&ids);
    app.set_flag(ids[1], Flag::Pick);
    app.set_flag(ids[3], Flag::Pick);
    let mut h = surface(app, Side::Top);
    click(&mut h, "Picked");
    assert_eq!(h.state().session.selection(), &[ids[1], ids[3]]);
}

#[test]
fn filter_sections_change_sort_and_group_direction() {
    let (mut app, _) = app_with_photos(3);
    app.session.enter_module(Module::Library);
    let mut h = surface(app, Side::Top);
    click(&mut h, "Sort");
    click(&mut h, "Filename");
    click(&mut h, "Descending");
    assert_eq!(
        h.state().browse.sort(),
        (SortKey::Filename, SortOrder::Desc)
    );
    click(&mut h, "Sort");
    click(&mut h, "Group");
    click(&mut h, "Folder");
    click(&mut h, "Descending");
    assert_eq!(
        h.state().browse.grouping(),
        (Some(GroupBy::Folder), SortOrder::Desc)
    );
    h.get_all_by_label("Reset").nth(1).unwrap().click();
    h.run();
    assert_eq!(
        h.state().browse.sort(),
        (SortKey::CaptureTime, SortOrder::Asc)
    );
    assert_eq!(h.state().browse.grouping().0, Some(GroupBy::Folder));
    click(&mut h, "Picked");
    let context = h.ctx.clone();
    filter::prepare(h.state(), &context);
    context.data_mut(|d| d.insert_temp(egui::Id::new("gallery filter reset").with("all"), true));
    h.step();
    assert_eq!(h.state().browse.grouping(), (None, SortOrder::Asc));
    assert!(!h.state().browse.cull_filter().is_active());
}

#[test]
fn gallery_keeps_a_wandering_click_on_its_tile_and_clears_on_matte() {
    use crate::smoke_helpers::{drag_pointer, thumb_gate_harness};
    use egui::pos2;
    let (app, ids) = app_with_photos(4);
    let mut h = thumb_gate_harness(app, Module::Library, grid);
    h.run();
    drag_pointer(&mut h, pos2(255., 56.), pos2(384., 122.));
    assert_eq!(h.state().session.selection(), &[ids[1]]);
    assert_eq!(h.state().session.module(), Module::Library);
    let blank = pos2(90., 380.);
    crate::smoke_helpers::primary_clicks(&mut h, blank, 1);
    assert_eq!(h.state().session.active_id(), None);
    assert!(h.state().session.selection().is_empty());
}

#[test]
fn gallery_sweeps_select_and_remove_inclusive_ranges() {
    use crate::smoke_helpers::{drag_pointer, thumb_gate_harness};
    use egui::pos2;
    let (app, ids) = app_with_photos(5);
    let mut h = thumb_gate_harness(app, Module::Library, grid);
    h.run();
    drag_pointer(&mut h, pos2(100., 85.), pos2(750., 85.));
    assert_eq!(h.state().session.selection(), &ids[..4]);
    drag_pointer(&mut h, pos2(540., 85.), pos2(303., 85.));
    assert_eq!(h.state().session.selection(), &[ids[0], ids[3]]);
    sweep::deselect(h.state_mut());
    assert_eq!(h.state().session.active_id(), None);
}

#[test]
fn rating_groups_have_larger_gaps_than_adjacent_stars() {
    let (app, _) = app_with_photos(1);
    let mut h = surface(app, Side::Left);
    h.set_size(egui::vec2(520., 680.));
    h.run();
    let rect = |name: &str| h.get_by_label(name).rect();
    let gap = rect("2★").left() - rect("1★").right();
    assert!(rect("Pick").left() - rect("5★").right() > gap + 8.);
    assert!(rect("Red").left() - rect("Unflag").right() > gap + 8.);
    assert_eq!(rect("Red").center().y, rect("1★").center().y);
    assert!(rect("5★").right() < rect("Clear rating").left());
    assert!(rect("Clear rating").right() < rect("Pick").left());
    assert!((rect("1★").left() - (520. - rect("Auto-advance").right())).abs() < 2.);
}

#[test]
fn standalone_navigation_honors_filtered_order_and_frozen_review() {
    let (mut app, ids) = app_with_photos(4);
    app.set_flag(ids[0], Flag::Pick);
    app.set_flag(ids[3], Flag::Pick);
    app.set_cull_filter(CullFilter {
        flag: Some(Flag::Pick),
        ..Default::default()
    });
    assert_eq!(photo_actions(&app)[2..], [false, true]);
    photo_action(&mut app, Side::Next);
    assert_eq!(photo_actions(&app)[2..], [true, false]);
    assert_eq!(app.session.active_id(), Some(ids[3]));
    photo_action(&mut app, Side::Next);
    assert_eq!(app.session.active_id(), Some(ids[3]));
    photo_action(&mut app, Side::Previous);
    assert_eq!(app.session.active_id(), Some(ids[0]));

    review::start(&mut app, vec![ids[2], ids[1]]);
    assert_eq!(photo_actions(&app)[2..], [false, true]);
    photo_action(&mut app, Side::Next);
    assert_eq!(app.session.active_id(), Some(ids[1]));
    assert_eq!(photo_actions(&app)[2..], [true, false]);
}

#[test]
fn masks_hover_and_click_preserve_target_until_selection() {
    let (app, _) = app_with_photos(1);
    let mut h = surface(app, Side::Masks);
    assert_eq!(h.state().tool_mode(), DevelopToolMode::Edit);
    photo_action(h.state_mut(), Side::Masks);
    assert!(h.state().mask_edit().is_none());
    photo_action(h.state_mut(), Side::Versions);
    assert_eq!(h.state().tool_mode(), DevelopToolMode::Versions);
}

#[test]
fn explicit_tool_changes_keep_crop_and_allow_undo() {
    for side in [
        Side::Right,
        Side::Detail,
        Side::Masks,
        Side::Versions,
        Side::Bottom,
    ] {
        let (mut app, _) = app_with_photos(1);
        app.set_develop_tool_mode(DevelopToolMode::Crop);
        app.crop_edit_mut().unwrap().crop.width = 0.7;
        photo_action(&mut app, side);
        assert!(app.crop_edit().is_none());
        assert_eq!(app.develop.working().crop.unwrap().width, 0.7);
        app.undo();
        assert!(app.develop.working().crop.is_none());
    }
}
#[test]
fn rendering_pinned_masks_never_commits_a_live_crop() {
    let (mut app, _) = app_with_photos(1);
    app.set_develop_tool_mode(DevelopToolMode::Crop);
    let h = surface(app, Side::Masks);
    assert!(h.state().crop_edit().is_some());
}

#[test]
fn history_arrows_apply_develop_edits_without_opening_an_editor() {
    let (mut app, _) = app_with_photos(1);
    assert_eq!(photo_actions(&app), [false; 4]);
    app.develop.working_mut().shadows = 0.25;
    app.stage_working(DevelopAction::Auto);
    app.commit_edit();
    assert_eq!(photo_actions(&app), [true, false, false, false]);
    photo_action(&mut app, Side::Undo);
    assert_eq!(app.develop.working().shadows, 0.);
    assert_eq!(photo_actions(&app), [false, true, false, false]);
    photo_action(&mut app, Side::Redo);
    assert_eq!(app.develop.working().shadows, 0.25);
}

#[test]
fn gallery_edge_fades_only_cover_overflow_and_use_the_table_color() {
    let ctx = egui::Context::default();
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.set_theme(theme);
        for (height, expected) in [(120., 0), (620., 1)] {
            let out = ctx.run_ui(Default::default(), |ui| {
                let outer = egui::Rect::from_min_size(ui.max_rect().min, egui::vec2(800., 600.));
                fade_edges(ui, outer, 60., height);
            });
            let mut count = 0;
            for shape in out.shapes {
                if let egui::Shape::Mesh(mesh) = shape.shape {
                    assert_eq!(
                        mesh.vertices[0].color,
                        crate::v2::workspace_frame(&ctx).fill
                    );
                    count += 1;
                }
            }
            assert_eq!(count, expected);
        }
    }
}

#[test]
fn gallery_add_lens_offers_import_collections_and_catalog() {
    let (mut app, _) = app_with_photos(1);
    app.session.enter_module(Module::Library);
    let mut h = surface(app, Side::Add);
    h.get_by_label("Import photos…");
    h.get_by_label("New catalog…");
    assert!(h.state().review.add.is_none());
    click(&mut h, "New collection…");
    assert!(matches!(
        h.state().review.add,
        Some(albums::Dialog::Name(None, ..))
    ));
}
