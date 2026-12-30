use rpe_catalog::{
    file_ops::FileIdentity,
    management,
    organization::{reconnect::Plan, Organization},
    portable::{identity, Entity::*},
    Catalog, NewAsset,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn open(root: &Path) -> Catalog {
    Catalog::open(root.join("travel.rpedb")).unwrap()
}

#[test]
fn ambiguous_roots_need_a_choice_and_old_drive_can_be_retried() {
    let (_tmp, old, new, _) = move_drive();
    let c = open(&new);
    let plan = Plan::pending(&c).unwrap().unwrap();
    let duplicate = new.join("old/Spiteroom");
    fs::create_dir_all(&duplicate).unwrap();
    fs::copy(
        new.join("Spiteroom/.library-id"),
        duplicate.join(".library-id"),
    )
    .unwrap();
    assert!(plan.verify(None, |_| true).is_err());
    assert!(plan.verify(Some(&new), |_| true).is_ok());
    fs::rename(new.join("Spiteroom"), {
        fs::create_dir(&old).unwrap();
        old.join("Spiteroom")
    })
    .unwrap();
    let checked = plan.verify(None, |_| true).unwrap();
    assert_eq!(checked.root(), old);
    checked.apply(&c, None).unwrap();
    assert!(Plan::pending(&c).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn a_linked_originals_directory_cannot_redirect_the_library() {
    let (tmp, _, new, _) = move_drive();
    let c = open(&new);
    let originals = new.join("Spiteroom/Originals");
    let outside = tmp.path().join("outside");
    fs::rename(&originals, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &originals).unwrap();
    let plan = Plan::pending(&c).unwrap().unwrap();
    assert!(plan.verify(None, |_| true).is_err());
    assert!(Plan::pending(&c).unwrap().is_some());
}
fn library(root: &Path) -> PathBuf {
    root.join("Spiteroom/Originals/day")
}

fn setup(root: &Path) -> Vec<i64> {
    fs::create_dir(root).unwrap();
    let c = open(root);
    Organization {
        managed: true,
        group: true,
        root: root.into(),
    }
    .save(&c)
    .unwrap();
    management::save_library_state(&c, "before").unwrap();
    fs::create_dir_all(library(root)).unwrap();
    let db = rusqlite::Connection::open(c.path().unwrap()).unwrap();
    let mut ids = Vec::new();
    for (name, frame) in [
        ("roll.CR3", 0),
        ("roll.CR3", 1),
        ("B.ARW", 0),
        ("external.ARW", 0),
    ] {
        let path = library(root).join(name);
        fs::write(&path, name).unwrap();
        let hash = FileIdentity::read_with_hash(&path).unwrap();
        let id = c
            .insert_asset(&NewAsset {
                path: path.clone(),
                filename: name.into(),
                content_hash: hash.sha256().unwrap().into(),
                file_size: hash.size(),
                captured_at: Some("2026-04-12T12:10:00".into()),
                metadata: serde_json::from_str(crate::common::V0_METADATA_JSON).unwrap(),
                develop: Default::default(),
                frame_index: frame,
                import_id: None,
                roll_origin: None,
            })
            .unwrap();
        if name != "external.ARW" {
            db.execute(
                "INSERT INTO managed_files SELECT ?,token,? FROM import_defaults",
                rusqlite::params![id, format!("day/{name}")],
            )
            .unwrap();
        }
        ids.push(id);
    }
    c.set_rating(ids[1], 5).unwrap();
    rpe_catalog::shoots::group(&c, &ids[..3]).unwrap();
    assert!(Plan::pending(&c).unwrap().is_none());
    ids
}

fn move_drive() -> (tempfile::TempDir, PathBuf, PathBuf, Vec<i64>) {
    let tmp = tempfile::tempdir().unwrap();
    let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
    let ids = setup(&old);
    fs::rename(&old, &new).unwrap();
    (tmp, old, new, ids)
}

#[test]
fn remount_round_trip_keeps_roll_frames_edits_shoots_and_external_references() {
    let (_tmp, old, new, ids) = move_drive();
    let capture = |c: &Catalog| {
        let version = c.get(ids[1]).unwrap().unwrap().versions.active_version_id;
        let shoot = *rpe_catalog::collections::list(c)
            .unwrap()
            .shoots
            .first()
            .unwrap();
        [
            Library,
            Photo(ids[0]),
            Photo(ids[1]),
            Version(version),
            Collection(shoot),
        ]
        .map(|entity| identity(c, entity).unwrap().unwrap())
    };
    let before = capture(&open(&new));
    assert_ne!(before[1], before[2]);
    for (from, to) in [(&old, &new), (&new, &old)] {
        let c = open(to);
        let plan = Plan::pending(&c).unwrap().unwrap();
        assert_eq!(plan.count(), 3);
        assert_eq!(plan.previous(), from);
        let verified = plan.verify(None, |_| true).unwrap();
        assert_eq!(verified.root(), to);
        verified.apply(&c, None).unwrap();
        drop(c);
        let c = open(to);
        assert!(Plan::pending(&c).unwrap().is_none());
        assert_eq!(capture(&c), before);
        let native = to
            .join("Spiteroom")
            .join("Originals")
            .join("day")
            .join("B.ARW");
        assert_eq!(c.find_by_path(native).unwrap().unwrap().id, ids[2]);
        assert_eq!(Organization::load(&c).unwrap().root, *to);
        for &id in &ids[..3] {
            assert!(c.get(id).unwrap().unwrap().path.starts_with(library(to)));
        }
        assert_eq!(c.get(ids[1]).unwrap().unwrap().cull.rating, 5);
        assert_eq!(
            c.get(ids[3]).unwrap().unwrap().path,
            library(&old).join("external.ARW")
        );
        drop(c);
        if to == &new {
            fs::rename(&new, &old).unwrap();
        }
    }
}

#[test]
fn failed_or_cancelled_verification_never_rebinds_a_subset() {
    let (_tmp, old, new, ids) = move_drive();
    let c = open(&new);
    let plan = Plan::pending(&c).unwrap().unwrap();
    assert!(plan.verify(None, |i| i < 1).is_err());
    let marker = new.join("Spiteroom/.library-id");
    let token = fs::read(&marker).unwrap();
    let verified = plan.verify(None, |_| true).unwrap();
    fs::write(&marker, [b'0'; 32]).unwrap();
    assert!(verified.apply(&c, None).is_err());
    assert!(plan.verify(None, |_| true).is_err());
    assert!(plan.verify(Some(&new), |_| true).is_err());
    fs::write(&marker, token).unwrap();
    fs::write(library(&new).join("B.ARW"), b"C.ARW").unwrap();
    assert!(plan.verify(None, |_| true).is_err());
    fs::remove_file(library(&new).join("B.ARW")).unwrap();
    assert!(plan.verify(None, |_| true).is_err());
    assert_eq!(Organization::load(&c).unwrap().root, old);
    assert!(c.get(ids[0]).unwrap().unwrap().path.starts_with(&old));
    assert_eq!(c.all_assets().unwrap().len(), 4);
}

#[test]
fn stale_verification_and_late_sql_error_roll_back_root_paths_and_view() {
    let (_tmp, old, new, ids) = move_drive();
    let c = open(&new);
    let plan = Plan::pending(&c).unwrap().unwrap();
    let db = rusqlite::Connection::open(c.path().unwrap()).unwrap();
    let verified = plan.verify(None, |_| true).unwrap();
    db.execute(
        "UPDATE managed_files SET relative_path='../escape' WHERE asset_id=?",
        [ids[2]],
    )
    .unwrap();
    assert!(verified.apply(&c, None).is_err());
    assert!(Plan::pending(&c)
        .unwrap()
        .unwrap()
        .verify(None, |_| true)
        .is_err());
    db.execute(
        "UPDATE managed_files SET relative_path='day/B.ARW' WHERE asset_id=?",
        [ids[2]],
    )
    .unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_last BEFORE UPDATE OF path ON assets WHEN OLD.filename='B.ARW'
        BEGIN SELECT RAISE(ABORT, 'drive unavailable'); END;",
    )
    .unwrap();
    let checked = plan.verify(Some(&new.join("Spiteroom")), |_| true).unwrap();
    assert!(checked.apply(&c, Some(("before", "after"))).is_err());
    assert_eq!(
        management::load_library_state(&c).unwrap().unwrap(),
        "before"
    );
    assert_eq!(Plan::pending(&c).unwrap().unwrap(), plan);
    assert_eq!(Organization::load(&c).unwrap().root, old);
    db.execute_batch("DROP TRIGGER fail_last").unwrap();
    plan.verify(None, |_| true)
        .unwrap()
        .apply(&c, Some(("before", "after")))
        .unwrap();
    assert_eq!(
        management::load_library_state(&c).unwrap().unwrap(),
        "after"
    );
}
