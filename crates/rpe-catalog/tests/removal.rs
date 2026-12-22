//! #526: what may be sent to the Trash, and what happens when it refuses.

mod burst_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use burst_support::*;
use rpe_catalog::{
    delete_from_disk, remove_bursts, review_burst, AssetId, BurstOriginal, Catalog, Consent,
    NewAsset,
};
use rpe_core::DevelopSettings;
use sha2::{Digest, Sha256};

struct Extracted {
    _dir: tempfile::TempDir,
    cat: Catalog,
    burst: BurstOriginal,
    trash: FakeTrash,
}

fn extracted() -> Extracted {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path().join("burst.cr3"), b"original burst");
    let cat = Catalog::open_in_memory().unwrap();
    let report = import(&cat, &[path], &plan(&cat, add(), FakeBackend::default()));
    let burst = report.extracted_bursts[0].clone();
    Extracted {
        _dir: dir,
        cat,
        burst,
        trash: FakeTrash::default(),
    }
}

impl Extracted {
    /// Accept the offer; returns why the burst was kept, if it was.
    fn remove(&self) -> Option<String> {
        let report = remove_bursts(
            &self.cat,
            std::slice::from_ref(&self.burst),
            Consent::given_by_user(),
            &|p| self.trash.send(p),
        );
        assert_eq!(report.removed, self.trash.moved());
        assert_eq!(self.burst.path.exists(), report.removed.is_empty());
        report.kept.into_iter().next().map(|(_, reason)| reason)
    }
}

#[test]
fn a_fully_catalogued_burst_is_removed_only_when_asked() {
    let e = extracted();
    review_burst(&e.cat, &e.burst).unwrap();
    assert!(e.burst.path.exists(), "importing and reviewing keep it");
    assert_eq!(e.remove(), None);
    for asset in e.cat.all_assets().unwrap() {
        assert!(asset.path.exists());
    }
}

#[test]
fn a_burst_is_kept_unless_every_frame_is_safe() {
    let frame = |e: &Extracted| e.cat.all_assets().unwrap()[1].clone();
    type Break<'a> = &'a dyn Fn(&Extracted);
    let breaks: [(&str, Break); 7] = [
        ("a DNG is gone", &|e| {
            fs::remove_file(frame(e).path).unwrap()
        }),
        ("a DNG was damaged", &|e| {
            let mut bytes = fs::read(frame(e).path).unwrap();
            bytes[0] ^= 1;
            fs::write(frame(e).path, bytes).unwrap();
        }),
        ("a frame left the catalog", &|e| {
            e.cat.remove_asset(frame(e).id).unwrap();
        }),
        ("the original was replaced by one of equal size", &|e| {
            fs::write(&e.burst.path, b"another burst!").unwrap()
        }),
        ("the original vanished and a folder has its name", &|e| {
            fs::remove_file(&e.burst.path).unwrap();
            fs::create_dir(&e.burst.path).unwrap();
        }),
        ("a photo still uses the original", &|e| {
            let path = e.burst.path.clone();
            e.cat.insert_asset(&asset_at(path, 1)).unwrap();
        }),
        ("the Trash refuses", &|e| {
            e.trash.fail.store(true, Ordering::Relaxed)
        }),
    ];
    for (what, break_it) in breaks {
        let e = extracted();
        break_it(&e);
        assert!(e.remove().is_some(), "{what}");
        assert!(e.trash.moved().is_empty(), "{what}");
    }
}

/// Between the offer and the answer, anything can change.
#[test]
fn the_original_is_checked_again_when_the_answer_comes() {
    let e = extracted();
    let offer = review_burst(&e.cat, &e.burst).unwrap();
    fs::write(&e.burst.path, b"another burst!").unwrap();
    let kept = offer.remove(Consent::given_by_user(), &|p| e.trash.send(p));
    assert!(kept.unwrap_err().contains("changed"));
    assert!(e.trash.moved().is_empty());
}

#[test]
fn a_trash_that_only_claims_success_is_reported() {
    let e = extracted();
    let offer = review_burst(&e.cat, &e.burst).unwrap();
    offer
        .remove(Consent::given_by_user(), &|_| Ok(()))
        .unwrap_err();
    assert!(e.burst.path.exists());
}

fn asset_at(path: PathBuf, frame_index: u32) -> NewAsset {
    let bytes = fs::read(&path).unwrap();
    NewAsset {
        filename: path.file_name().unwrap().to_string_lossy().into_owned(),
        path,
        content_hash: format!("{:x}", Sha256::digest(&bytes)),
        file_size: bytes.len() as u64,
        captured_at: None,
        metadata: metadata(),
        develop: DevelopSettings::default(),
        frame_index,
        import_id: None,
        roll_origin: None,
    }
}

struct Library {
    _dir: tempfile::TempDir,
    cat: Catalog,
    photo: PathBuf,
    ids: Vec<AssetId>,
    trash: FakeTrash,
}

/// A catalogued file with `frames` frames.
fn library(frames: u32) -> Library {
    let dir = tempfile::tempdir().unwrap();
    let photo = write(dir.path().join("Photo.cr3"), b"a photo");
    let cat = Catalog::open_in_memory().unwrap();
    let ids = (0..frames)
        .map(|f| cat.insert_asset(&asset_at(photo.clone(), f)).unwrap())
        .collect();
    Library {
        _dir: dir,
        cat,
        photo,
        ids,
        trash: FakeTrash::default(),
    }
}

impl Library {
    fn delete(&self, ids: &[AssetId]) -> rpe_catalog::DeletionReport {
        delete_from_disk(&self.cat, ids, &|p| self.trash.send(p))
    }
}

#[test]
fn deleting_the_last_frame_trashes_the_shared_file_once() {
    let l = library(3);
    let some = l.delete(&l.ids[..1]);
    assert_eq!((some.removed.len(), some.shared.len()), (1, 1));
    assert!(l.photo.exists() && l.trash.moved().is_empty());

    let twice = [l.ids[1], l.ids[2], l.ids[1]];
    let rest = l.delete(&twice);
    assert_eq!(rest.removed, l.ids[1..]);
    assert_eq!(rest.trashed, std::slice::from_ref(&l.photo));
    assert_eq!(l.trash.moved(), std::slice::from_ref(&l.photo));
}

#[test]
fn a_hidden_frame_still_protects_the_file() {
    let l = library(2);
    l.cat.hide_assets(&l.ids[1..]).unwrap();
    assert_eq!(l.delete(&l.ids[..1]).shared, std::slice::from_ref(&l.photo));
    assert!(l.photo.exists());
}

/// One file recorded under two spellings, one passing through a subfolder.
#[test]
fn another_spelling_of_the_path_still_protects_the_file() {
    let l = library(1);
    let folder = l.photo.parent().unwrap();
    fs::create_dir(folder.join("sub")).unwrap();
    let alias = folder.join("sub").join("..").join("Photo.cr3");
    l.cat.insert_asset(&asset_at(alias, 0)).unwrap();
    assert_eq!(l.delete(&l.ids).shared, std::slice::from_ref(&l.photo));
    assert!(l.photo.exists());
}

#[test]
fn a_refused_deletion_keeps_the_photo_and_its_edits() {
    let l = library(1);
    let edit = DevelopSettings {
        exposure: 1.5,
        ..Default::default()
    };
    l.cat.update_develop(l.ids[0], &edit).unwrap();
    l.cat.add_tag(l.ids[0], "keeper").unwrap();
    l.trash.fail.store(true, Ordering::Relaxed);
    let report = l.delete(&l.ids);
    assert!(report.removed.is_empty() && report.trashed.is_empty());
    assert_eq!(report.failed[0].0, l.photo);
    assert!(l.photo.exists());
    let asset = l.cat.get(l.ids[0]).unwrap().unwrap();
    assert_eq!(asset.develop.exposure, 1.5);
    assert_eq!(asset.cull.tags, ["keeper"]);
}

#[test]
fn a_different_file_with_the_photos_name_is_not_deleted() {
    let l = library(1);
    for impostor in [&b"b photo"[..], b"longer than before"] {
        fs::write(&l.photo, impostor).unwrap();
        let report = l.delete(&l.ids);
        assert_eq!(report.changed, std::slice::from_ref(&l.photo));
        assert_eq!(fs::read(&l.photo).unwrap(), impostor);
        assert!(l.cat.get(l.ids[0]).unwrap().is_some());
    }
}

#[test]
fn an_unreachable_file_keeps_its_entry_and_catalog_removal_keeps_the_file() {
    let l = library(1);
    let away = l.photo.with_extension("away");
    fs::rename(&l.photo, &away).unwrap();
    assert_eq!(l.delete(&l.ids).unavailable, std::slice::from_ref(&l.photo));
    assert_eq!(l.cat.count().unwrap(), 1);
    fs::rename(&away, &l.photo).unwrap();
    l.cat.remove_asset(l.ids[0]).unwrap();
    assert!(l.photo.exists() && l.trash.moved().is_empty());
}
