//! #526: reconnecting originals after drives and folders move, without ever
//! attaching someone's edits to the wrong file.

use super::burst_support;

use std::fs;
use std::path::{Path, PathBuf};

use burst_support::{metadata, write};
use rpe_catalog::{
    import_dir_with, relink, relink_with, rescan, AssetId, Catalog, NewAsset, RelinkOptions,
    RelinkReport, RelinkSearch, RelinkTarget, RollPolicy,
};
use rpe_core::DevelopSettings;
use sha2::{Digest, Sha256};

fn insert(cat: &Catalog, path: &Path, bytes: &[u8], frame_index: u32) -> AssetId {
    cat.insert_asset(&NewAsset {
        path: path.to_path_buf(),
        filename: path.file_name().unwrap().to_string_lossy().into_owned(),
        content_hash: format!("{:x}", Sha256::digest(bytes)),
        file_size: bytes.len() as u64,
        captured_at: None,
        metadata: metadata(),
        develop: DevelopSettings::default(),
        frame_index,
        import_id: None,
        roll_origin: None,
    })
    .unwrap()
}

/// A drive that is not connected.
fn absent_drive() -> PathBuf {
    if cfg!(windows) {
        ('D'..='Z')
            .rev()
            .map(|letter| PathBuf::from(format!("{letter}:\\")))
            .find(|root| !root.exists())
            .expect("a free drive letter")
    } else {
        "/Volumes/spiteroom-526-not-connected".into()
    }
}

fn choose(cat: &Catalog, id: AssetId, file: &Path) -> RelinkReport {
    let options = RelinkOptions {
        target: RelinkTarget::Asset(id),
        search: RelinkSearch::File(file.to_path_buf()),
        fan_out: false,
    };
    relink_with(cat, &options).unwrap()
}

fn path_of(cat: &Catalog, id: AssetId) -> PathBuf {
    cat.get(id).unwrap().unwrap().path
}

/// A drive comes back under another letter or mount point.
#[test]
fn a_renamed_drive_reconnects_with_ids_edits_and_frames_intact() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("c.rpedb");
    let old = absent_drive().join("shoot");
    let new = dir.path().join("remounted/shoot");
    let cat = Catalog::open(&db).unwrap();
    let frames = [0, 1, 2].map(|f| insert(&cat, &old.join("burst.cr3"), b"burst", f));
    let photo = insert(&cat, &old.join("photo.arw"), b"photo", 0);
    for (n, id) in frames.iter().chain([&photo]).enumerate() {
        let edit = DevelopSettings {
            exposure: n as f32 / 4.0,
            ..Default::default()
        };
        cat.update_develop(*id, &edit).unwrap();
        cat.set_rating(*id, n as u8).unwrap();
    }

    let offline = rescan(&cat).unwrap();
    assert_eq!(offline.newly_missing.len(), 4);
    assert_eq!(offline.offline, [absent_drive()]);

    write(new.join("burst.cr3"), b"burst");
    write(new.join("photo.arw"), b"photo");
    let options = RelinkOptions {
        target: RelinkTarget::Folder(old),
        search: RelinkSearch::Directory(new.clone()),
        fan_out: true,
    };
    assert_eq!(relink_with(&cat, &options).unwrap().relinked.len(), 4);
    drop(cat);

    let cat = Catalog::open(&db).unwrap();
    for (n, id) in frames.iter().chain([&photo]).enumerate() {
        let asset = cat.get(*id).unwrap().unwrap();
        let name = if n < 3 { "burst.cr3" } else { "photo.arw" };
        assert_eq!((asset.path, asset.missing), (new.join(name), false));
        assert_eq!(asset.frame_index, if n < 3 { n as u32 } else { 0 });
        assert_eq!(asset.develop.exposure, n as f32 / 4.0);
        assert_eq!(asset.cull.rating, n as u8);
    }
}

#[test]
fn a_different_photo_with_the_old_name_is_never_adopted() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let path = dir.path().join("DSC0001.arw");
    let id = insert(&cat, &path, b"mine", 0);
    rescan(&cat).unwrap();

    // Same name, same size, other photo: a camera counter that rolled over.
    write(path.clone(), b"else");
    let report = rescan(&cat).unwrap();
    assert_eq!((report.replaced, report.recovered.len()), (vec![id], 0));
    assert!(cat.get(id).unwrap().unwrap().missing);
    assert_eq!(relink(&cat, dir.path()).unwrap().still_missing, [id]);
    assert_eq!(choose(&cat, id, &path).still_missing, [id]);

    write(path, b"mine");
    assert_eq!(rescan(&cat).unwrap().recovered, [id]);
}

#[test]
fn identical_files_wait_for_a_choice_and_the_choice_wins() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let old = dir.path().join("gone/trip/a.arw");
    let id = insert(&cat, &old, b"photo", 0);
    let first = write(dir.path().join("found/backup1/trip/a.arw"), b"photo");
    let second = write(dir.path().join("found/backup2/trip/a.arw"), b"photo");

    let report = relink(&cat, &dir.path().join("found")).unwrap();
    assert!(report.relinked.is_empty() && report.still_missing.is_empty());
    assert_eq!(report.ambiguous, [(id, vec![first, second.clone()])]);
    assert_eq!(path_of(&cat, id), old, "unchanged until someone chooses");

    assert_eq!(choose(&cat, id, &second).relinked, [(id, second)]);
}

/// With fan-out the chosen file's folder is searched too; a twin there must not
/// displace the choice.
#[test]
fn a_chosen_file_beats_its_twin_in_the_same_folder() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let id = insert(&cat, &dir.path().join("gone/a.arw"), b"photo", 0);
    write(dir.path().join("found/a.arw"), b"photo");
    let chosen = write(dir.path().join("found/z.arw"), b"photo");
    let options = RelinkOptions {
        target: RelinkTarget::Asset(id),
        search: RelinkSearch::File(chosen.clone()),
        fan_out: true,
    };
    let report = relink_with(&cat, &options).unwrap();
    assert_eq!(report.relinked, [(id, chosen)]);
}

/// Names and folders decide between identical files when they can, whatever
/// order the catalog lists the photos in.
#[test]
fn identical_photos_each_get_their_own_file_back() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let old = dir.path().join("gone");
    let found = dir.path().join("found");
    let two = insert(&cat, &old.join("burst_001.dng"), b"same", 0);
    let one = insert(&cat, &old.join("burst_000.dng"), b"same", 0);
    let file_one = write(found.join("burst_000.dng"), b"same");
    let report = relink(&cat, &found).unwrap();
    assert_eq!(report.relinked, [(one, file_one.clone())]);
    assert_eq!(report.already_used, [(two, file_one)]);

    let file_two = write(found.join("burst_001.dng"), b"same");
    assert_eq!(relink(&cat, &found).unwrap().relinked, [(two, file_two)]);
}

#[test]
fn a_file_another_photo_uses_is_never_shared() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let here = write(dir.path().join("here.arw"), b"photo");
    let owner = insert(&cat, &here, b"photo", 0);
    let lost = insert(&cat, &dir.path().join("gone/a.arw"), b"photo", 0);
    let moved = insert(&cat, &dir.path().join("gone/b.arw"), b"other", 0);
    let found = write(dir.path().join("b.arw"), b"other");

    let report = relink(&cat, dir.path()).unwrap();
    assert_eq!(report.already_used, [(lost, here.clone())]);
    assert_eq!(report.relinked, [(moved, found)], "one clash stops nothing");
    assert_eq!(path_of(&cat, owner), here);
    assert_eq!(choose(&cat, lost, &here).already_used, [(lost, here)]);
}

/// Reconnecting one folder leaves photos on some other unplugged drive alone.
#[test]
fn fan_out_does_not_reach_an_unplugged_drive() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let target = insert(&cat, &dir.path().join("gone/a.arw"), b"a", 0);
    let unplugged = absent_drive().join("b.arw");
    let other = insert(&cat, &unplugged, b"b", 0);
    let a = write(dir.path().join("found/a.arw"), b"a");
    write(dir.path().join("found/b.arw"), b"b");
    let options = RelinkOptions {
        target: RelinkTarget::Asset(target),
        search: RelinkSearch::Directory(dir.path().join("found")),
        fan_out: true,
    };
    let report = relink_with(&cat, &options).unwrap();
    assert_eq!(
        (report.relinked, report.not_searched),
        (vec![(target, a)], 1)
    );
    assert_eq!(path_of(&cat, other), unplugged);
}

#[test]
fn reading_a_drive_changes_none_of_its_files() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    insert(&cat, &dir.path().join("gone/a.arw"), b"a", 0);
    let found = write(dir.path().join("found/a.arw"), b"a");
    let modified = fs::metadata(&found).unwrap().modified().unwrap();
    relink(&cat, dir.path()).unwrap();
    rescan(&cat).unwrap();
    assert_eq!(fs::read(&found).unwrap(), b"a");
    assert_eq!(fs::metadata(&found).unwrap().modified().unwrap(), modified);
}

/// #574: two photos of one burst share size, capture time and camera, so only
/// the contents tell that the second now has the first one's name.
#[test]
fn a_same_second_photo_under_the_missing_name_stays_missing() {
    let Some(fixtures) = rpe_core::test_support::fixtures_or_skip(&["canon_r6.CR3"]) else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (dir.path().join("a.CR3"), dir.path().join("b.CR3"));
    let original = fs::read(&fixtures[0]).unwrap();
    let mut other = original.clone();
    *other.last_mut().unwrap() ^= 1;
    fs::write(&first, &original).unwrap();
    fs::write(&second, &other).unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    import_dir_with(&cat, dir.path(), false, RollPolicy::Unpack).unwrap();
    let asset = cat.all_assets().unwrap().remove(0);
    assert_eq!(asset.path.file_name(), first.file_name());
    assert!(asset.metadata.captured_at.is_some());
    let found = rpe_core::probe_frame(&second, 0).unwrap();
    assert_eq!(found.captured_at, asset.metadata.captured_at);
    assert_eq!(
        (found.make, found.model),
        (asset.metadata.make, asset.metadata.model)
    );

    fs::remove_file(&first).unwrap();
    assert_eq!(rescan(&cat).unwrap().newly_missing, [asset.id]);
    fs::rename(&second, &first).unwrap();
    let report = rescan(&cat).unwrap();
    assert_eq!(
        (report.replaced, report.recovered),
        (vec![asset.id], vec![])
    );
    assert!(cat.get(asset.id).unwrap().unwrap().missing);

    fs::write(&first, &original).unwrap();
    assert_eq!(rescan(&cat).unwrap().recovered, [asset.id]);
}

#[test]
fn every_frame_of_a_returning_burst_is_recovered() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let path = dir.path().join("burst.cr3");
    let ids = [0, 1, 2].map(|f| insert(&cat, &path, b"burst", f));
    rescan(&cat).unwrap();
    write(path, b"burst");
    assert_eq!(rescan(&cat).unwrap().recovered, ids);
}

/// Import has always recorded a hash. A row without one cannot be confirmed.
#[test]
fn a_photo_with_no_recorded_hash_stays_missing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("c.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let path = dir.path().join("a.arw");
    let id = insert(&cat, &path, b"photo", 0);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE assets SET content_hash=''", [])
        .unwrap();
    rescan(&cat).unwrap();
    write(path, b"photo");
    let report = rescan(&cat).unwrap();
    assert!(report.recovered.is_empty() && report.replaced.is_empty());
    assert!(cat.get(id).unwrap().unwrap().missing);
}
