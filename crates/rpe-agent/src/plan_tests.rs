use super::*;
use crate::journal::{self, Batch};
use crate::testing;

struct Fixture {
    dir: tempfile::TempDir,
    catalog: Catalog,
    ids: Vec<AssetId>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (_, catalog) = testing::catalog(dir.path());
    let ids = (0..3)
        .map(|n| testing::add(&catalog, &format!("{n}.CR3"), "2026-05-01T10:00:00"))
        .collect();
    Fixture { dir, catalog, ids }
}

impl Fixture {
    fn asset(&self, n: usize) -> Asset {
        self.catalog.get(self.ids[n]).unwrap().unwrap()
    }

    fn plan(&self, change: Change) -> Plan {
        let items = (0..3).map(|n| Item::new(&self.asset(n), change.clone(), "test"));
        Plan {
            title: "Test".into(),
            items: items.collect(),
        }
    }

    fn apply(&self, plan: &Plan) -> (u32, Applied) {
        let mut batch = Batch::start(self.dir.path(), &plan.title).unwrap();
        let applied = apply(&self.catalog, plan, &mut batch).unwrap();
        (batch.id, applied)
    }

    fn undo(&self, id: u32) -> journal::Undone {
        journal::undo(&self.catalog, self.dir.path(), id).unwrap()
    }
}

fn brighter(show: bool) -> Change {
    Change::Version {
        name: "Agent look".into(),
        settings: Box::new(DevelopSettings {
            exposure: 1.0,
            ..Default::default()
        }),
        show,
    }
}

#[test]
fn an_edit_becomes_a_new_version_and_undo_goes_back() {
    let f = fixture();
    let before = f.asset(0);
    let (id, applied) = f.apply(&f.plan(brighter(true)));
    assert_eq!(applied.done, 3);
    let after = f.asset(0);
    assert_eq!(after.develop.exposure, 1.0);
    assert_eq!(after.versions.active_version_name, "Agent look");
    let versions = f.catalog.develop_versions(f.ids[0]).unwrap();
    assert_eq!(versions[0].develop, before.develop, "the original is kept");

    let undone = f.undo(id);
    assert_eq!((undone.restored, undone.versions_kept), (3, 3));
    assert_eq!(
        f.asset(0).versions.active_version_name,
        before.versions.active_version_name
    );
    assert_eq!(f.catalog.develop_versions(f.ids[0]).unwrap().len(), 2);
}

#[test]
fn variations_do_not_change_what_the_photo_shows() {
    let f = fixture();
    let mut plan = f.plan(brighter(false));
    plan.items.extend(f.plan(brighter(false)).items);
    let (_, applied) = f.apply(&plan);
    assert_eq!(applied.done, 6, "{:?}", applied.skipped);
    assert!(f.asset(0).versions.active_is_primary);
    let names: Vec<_> = f
        .catalog
        .develop_versions(f.ids[0])
        .unwrap()
        .into_iter()
        .map(|v| v.name)
        .collect();
    assert_eq!(names[1..], ["Agent look", "Agent look (2)"]);
}

#[test]
fn a_photo_the_user_changed_after_planning_is_skipped() {
    let f = fixture();
    let flags = f.plan(Change::Flag(Flag::Reject));
    let edits = f.plan(brighter(true));
    f.catalog.set_flag(f.ids[1], Flag::Pick).unwrap();
    let mine = DevelopSettings {
        contrast: 20.0,
        ..Default::default()
    };
    f.catalog.update_develop(f.ids[2], &mine).unwrap();

    let (_, applied) = f.apply(&flags);
    assert_eq!((applied.done, applied.skipped.len()), (2, 1));
    assert_eq!(f.asset(1).cull.flag, Flag::Pick);
    let (_, applied) = f.apply(&edits);
    assert_eq!((applied.done, applied.skipped.len()), (2, 1));
    assert_eq!(f.asset(2).develop, mine);
}

#[test]
fn undo_keeps_what_the_user_changed_afterwards() {
    let f = fixture();
    let (flags, _) = f.apply(&f.plan(Change::Flag(Flag::Reject)));
    let (edits, _) = f.apply(&f.plan(brighter(true)));
    f.catalog.set_flag(f.ids[0], Flag::Pick).unwrap();
    let mut tweaked = f.asset(1).develop;
    tweaked.contrast = 15.0;
    f.catalog.update_develop(f.ids[1], &tweaked).unwrap();

    assert_eq!(f.undo(edits).skipped.len(), 1);
    assert_eq!(f.asset(1).develop, tweaked);
    assert_eq!(f.undo(flags).skipped.len(), 1);
    assert_eq!(f.asset(0).cull.flag, Flag::Pick);
    assert_eq!(f.asset(2).cull.flag, Flag::Unflagged);
    let again = journal::undo(&f.catalog, f.dir.path(), flags);
    assert!(again
        .unwrap_err()
        .to_string()
        .contains("already been undone"));
}

#[test]
fn tags_and_collections_are_added_once_and_undone() {
    let f = fixture();
    f.catalog.add_tag(f.ids[0], "Birds").unwrap();
    let (tags, applied) = f.apply(&f.plan(Change::Tag("birds".into())));
    assert_eq!((applied.done, applied.skipped.len()), (2, 1));
    let (group, applied) = f.apply(&f.plan(Change::Collection("Best".into())));
    assert_eq!(applied.done, 3);
    let groups = || rpe_catalog::collections::list(&f.catalog).unwrap().groups;
    assert_eq!(groups().len(), 1, "one collection, not one per photo");

    f.undo(tags);
    f.undo(group);
    assert_eq!(f.asset(0).cull.tags, ["Birds"], "the user's tag stays");
    assert!(f.asset(1).cull.tags.is_empty());
    assert!(groups().values().all(|(_, photos)| photos.is_empty()));
}

#[test]
fn an_edit_in_place_can_be_undone_even_after_moving_to_another_version() {
    let f = fixture();
    let change = Change::Edit {
        settings: Box::new(DevelopSettings {
            exposure: 1.0,
            ..Default::default()
        }),
    };
    let (id, applied) = f.apply(&f.plan(change));
    assert_eq!(applied.done, 3);
    assert_eq!(f.asset(0).develop.exposure, 1.0);
    let versions = f.catalog.develop_versions(f.ids[0]).unwrap();
    assert_eq!(versions.len(), 1, "no new version");
    // The user keeps going on one photo and starts another version of the next.
    let mut mine = f.asset(1).develop;
    mine.contrast = 9.0;
    f.catalog.update_develop(f.ids[1], &mine).unwrap();
    f.catalog.create_develop_version(f.ids[2]).unwrap();

    let undone = f.undo(id);
    assert_eq!((undone.restored, undone.skipped.len()), (2, 1));
    assert_eq!(f.asset(0).develop.exposure, 0.0);
    assert_eq!(f.asset(1).develop, mine);
    let versions = f.catalog.develop_versions(f.ids[2]).unwrap();
    let light: Vec<_> = versions.iter().map(|v| v.develop.exposure).collect();
    assert_eq!(light, [0.0, 1.0], "the user's copy is theirs");
}
