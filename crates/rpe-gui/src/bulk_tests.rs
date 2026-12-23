use super::smoke_helpers::fake_asset_n;
use super::*;
use crate::v2_glass::Side;

fn library(photos: usize) -> (tempfile::TempDir, RpeApp, Vec<AssetId>) {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("bulk.rpedb")).unwrap();
    let ids: Vec<_> = (0..photos)
        .map(|n| catalog.insert_asset(&fake_asset_n(n)).unwrap())
        .collect();
    let mut app = RpeApp::new(catalog);
    app.session.enter_module(Module::Library);
    app.session.select_all(&ids);
    (dir, app, ids)
}

/// Saves in the catalog's log. A frame whose header names a database size ends
/// one, so this does not depend on how fast the disk is.
fn saves(dir: &tempfile::TempDir) -> usize {
    let log = std::fs::read(dir.path().join("bulk.rpedb-wal")).unwrap();
    let number = |at: usize| u32::from_be_bytes(log[at..at + 4].try_into().unwrap());
    let frame = 24 + number(8) as usize;
    let frames = (32..log.len()).step_by(frame);
    frames.filter(|at| number(at + 4) != 0).count()
}

#[test]
fn a_change_to_many_photos_is_one_save() {
    let (dir, mut app, ids) = library(40);
    app.set_rating(ids[0], 1);
    let mut before = saves(&dir);
    let mut one_more = || {
        before += 1;
        assert_eq!(saves(&dir), before);
    };
    app.rate_selection(5);
    one_more();
    assert!(app.assets.iter().all(|a| a.cull.rating == 5));
    app.flag_selection(Flag::Pick);
    one_more();
    app.label_selection(ColorLabel::Red);
    one_more();
    app.add_tag_to_targets("trip");
    one_more();
    assert!(app.assets.iter().all(|a| a.cull.tags == ["trip"]));
    crate::v2_library::gallery_action(&mut app, Side::Undo);
    one_more();
    assert!(app.assets.iter().all(|a| a.cull.tags.is_empty()));
    app.remove_from_catalog(&ids[..39]);
    one_more();
    let left: Vec<_> = app.assets.iter().map(|a| a.id).collect();
    assert_eq!(left, ids[39..]);
}

/// Another program holds the catalog: nothing changes, on disk or on screen.
#[test]
fn a_change_that_cannot_be_saved_changes_nothing() {
    let (dir, mut app, ids) = library(3);
    app.rate_selection(2);
    let blocker = Catalog::open(dir.path().join("bulk.rpedb")).unwrap();
    batch::begin(&blocker).unwrap();
    app.rate_selection(5);
    assert!(
        app.status.contains("No photos were updated"),
        "{}",
        app.status
    );
    crate::v2_library::gallery_action(&mut app, Side::Undo);
    app.remove_from_catalog(&ids);
    assert!(
        app.status.contains("No photos were updated"),
        "{}",
        app.status
    );
    assert_eq!(app.assets.iter().filter(|a| a.cull.rating == 2).count(), 3);
    batch::commit(&blocker).unwrap();

    // The undo that failed is still there.
    crate::v2_library::gallery_action(&mut app, Side::Undo);
    assert!(app.assets.iter().all(|a| a.cull.rating == 0));
}

/// SQLite drops the whole batch, as it does when the disk is full.
#[test]
fn a_batch_lost_part_way_reloads_what_is_on_disk() {
    let (_dir, mut app, ids) = library(3);
    let saved = save(&mut app, |app| {
        app.set_rating(ids[0], 5);
        batch::commit(&app.session.catalog).unwrap();
        app.asset_mut(ids[1]).unwrap().cull.rating = 5;
    });
    assert!(!saved);
    let ratings: Vec<_> = app.assets.iter().map(|a| a.cull.rating).collect();
    assert_eq!(ratings.iter().filter(|&&r| r == 5).count(), 1);
}
