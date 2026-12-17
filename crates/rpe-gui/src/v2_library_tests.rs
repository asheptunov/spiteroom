//! Drive native panel controls with pointer input, including both sides
//! of the catalog write/read boundary.
use super::*;
use crate::smoke_helpers::{app_with_photos, fake_asset_n};
use egui_kittest::kittest::{By, Queryable};
use egui_kittest::Harness;

type Surface = Harness<'static, RpeApp>;

fn surface(app: RpeApp, side: Side) -> Surface {
    let mut h = Harness::new_ui_state(move |ui, app: &mut RpeApp| panel(app, side, ui), app);
    h.set_size(egui::vec2(340., 680.));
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
    click(&mut h, "at least");
    assert_eq!(h.state().visible_asset_ids(), [ids[2]]);
    click(&mut h, "exactly");
    assert_eq!(h.state().visible_asset_ids(), ids[..3]);
    click(&mut h, "Unrated");
    assert_eq!(h.state().visible_asset_ids(), [ids[0]]);
    click(&mut h, "Clear filters");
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
    click(&mut h, "Clear filters");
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
    let mut h = surface(app, Side::Bottom);
    for n in 1..=5 {
        click(&mut h, &format!("{n}★"));
        assert_eq!(h.state().asset(id).unwrap().cull.rating, n);
    }
    click(&mut h, "Clear rating");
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
    for (label, text) in LABELS {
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
