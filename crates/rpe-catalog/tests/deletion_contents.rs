//! #526: Delete from Disk sends a file to the Trash only if it holds the bytes
//! that the catalog recorded, however the photo was catalogued.

use super::burst_support;

use std::fs;
use std::path::{Path, PathBuf};

use burst_support::*;
use rpe_catalog::{
    delete_from_disk, delete_from_disk_with_events, import_dir_with, relink, rename, AssetId,
    Catalog, ImportOptions, NewAsset, RollPolicy, Trash,
};
use sha2::{Digest, Sha256};

/// Delete every photo in `cat` and expect all of their files in the Trash.
fn assert_deletes(cat: &Catalog, kind: &str) {
    let assets = cat.all_assets().unwrap();
    assert!(!assets.is_empty(), "{kind}");
    let mut files: Vec<PathBuf> = assets.iter().map(|a| a.path.clone()).collect();
    files.sort();
    files.dedup();
    let ids: Vec<AssetId> = assets.iter().map(|a| a.id).collect();
    let trash = FakeTrash::default();
    let report = delete_from_disk(cat, &ids, &mut trash.batch());
    assert_eq!(report.trashed, files, "{kind}: {report:?}");
    assert_eq!(trash.moved(), files, "{kind}");
    assert_eq!(cat.count().unwrap(), 0, "{kind}");
}

/// `sample`, imported from a folder of its own.
fn imported(sample: &str) -> Option<(tempfile::TempDir, Catalog, PathBuf)> {
    let source = rpe_core::test_support::fixtures_or_skip(&[sample])?.remove(0);
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join(sample);
    fs::copy(source, &photo).unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let report = import_dir_with(&cat, dir.path(), false, RollPolicy::Unpack).unwrap();
    assert!(report.failed.is_empty());
    Some((dir, cat, photo))
}

/// Rewrite the photo without changing its size, capture time or camera, and
/// expect the new file and the catalog entry both to stay.
fn assert_kept_after(change: impl Fn(&mut Vec<u8>)) {
    let Some((_dir, cat, photo)) = imported("canon_r6.CR3") else {
        return;
    };
    let asset = cat.all_assets().unwrap().remove(0);
    assert!(asset.metadata.captured_at.is_some());
    let original = fs::read(&photo).unwrap();
    let mut bytes = original.clone();
    change(&mut bytes);
    assert!(bytes != original && bytes.len() == original.len());
    fs::write(&photo, &bytes).unwrap();
    let found = rpe_core::probe_frame(&photo, 0).unwrap();
    assert_eq!(found.captured_at, asset.metadata.captured_at);
    assert_eq!(found.model, asset.metadata.model);

    let trash = FakeTrash::default();
    let report = delete_from_disk(&cat, &[asset.id], &mut trash.batch());
    assert_eq!(report.changed, std::slice::from_ref(&photo));
    assert!(report.removed.is_empty() && trash.moved().is_empty());
    assert!(fs::read(&photo).unwrap() == bytes);
    assert!(cat.get(asset.id).unwrap().is_some());
}

/// Uncompressed files from one camera all have one size, and a burst has many
/// per second, so only the contents tell these two apart.
#[test]
fn another_photo_from_the_same_second_is_not_deleted() {
    assert_kept_after(|bytes| *bytes.last_mut().unwrap() ^= 1);
}

#[test]
fn a_photo_whose_rating_was_rewritten_in_place_is_kept() {
    assert_kept_after(|bytes| {
        let rating = b"<xmp:Rating>0";
        let at = bytes.windows(rating.len()).position(|w| w == rating);
        bytes[at.unwrap() + rating.len() - 1] = b'5';
    });
}

/// Frames catalogued before and after their file was replaced.
#[test]
fn every_frame_must_have_recorded_these_contents() {
    let dir = tempfile::tempdir().unwrap();
    let burst = write(dir.path().join("burst.cr3"), b"burst");
    let db = dir.path().join("library.rpedb");
    let cat = Catalog::open(&db).unwrap();
    let options = ImportOptions {
        extract_frames: false,
        ..add()
    };
    let plan = plan(&cat, options, FakeBackend::default());
    let ids = import(&cat, std::slice::from_ref(&burst), plan).imported;
    assert_eq!(ids.len(), FRAMES);
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE assets SET content_hash='0' WHERE id=?1", [ids[1]])
        .unwrap();
    let trash = FakeTrash::default();
    let report = delete_from_disk(&cat, &ids, &mut trash.batch());
    assert_eq!(report.changed, std::slice::from_ref(&burst));
    assert!(burst.exists() && trash.moved().is_empty());
    assert_eq!(cat.all_assets().unwrap().len(), FRAMES);
}

#[test]
fn committed_events_contain_only_rows_removed_by_each_completed_group() {
    use rpe_catalog::recycle_bin::TrashDecides;

    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let make_asset = |name: &str, bytes: &[u8]| {
        let path = write(dir.path().join(name), bytes);
        let id = catalog
            .insert_asset(&NewAsset {
                path: path.clone(),
                filename: name.into(),
                content_hash: format!("{:x}", Sha256::digest(bytes)),
                file_size: bytes.len() as u64,
                captured_at: None,
                metadata: metadata(),
                develop: rpe_core::DevelopSettings::default(),
                frame_index: 0,
                import_id: None,
                roll_origin: None,
            })
            .unwrap();
        (path, id)
    };
    let (good, good_id) = make_asset("a.arw", b"good bytes");
    let good_frame_id = catalog
        .insert_asset(&NewAsset {
            path: good.clone(),
            filename: "a.arw".into(),
            content_hash: format!("{:x}", Sha256::digest(b"good bytes")),
            file_size: b"good bytes".len() as u64,
            captured_at: None,
            metadata: metadata(),
            develop: rpe_core::DevelopSettings::default(),
            frame_index: 1,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    let (refused, refused_id) = make_asset("b.arw", b"refused bytes");
    let (changed, changed_id) = make_asset("c.arw", b"catalogued bytes");
    fs::write(&changed, b"changed bytes").unwrap();
    let mut trash = Trash::with_bins(
        |path| {
            if path == refused {
                return Err("injected Trash refusal".into());
            }
            fs::rename(path, path.with_extension("trashed")).map_err(|e| e.to_string())
        },
        TrashDecides,
    );
    let mut events = Vec::new();

    let report = delete_from_disk_with_events(
        &catalog,
        &[good_id, good_frame_id, refused_id, changed_id],
        &mut trash,
        |_, _| {},
        |ids| {
            for id in ids {
                assert!(catalog.get(*id).unwrap().is_none());
            }
            events.push(ids.to_vec());
        },
    );

    assert_eq!(events, [vec![good_id, good_frame_id]]);
    assert_eq!(report.removed, [good_id, good_frame_id]);
    assert_eq!(
        report.failed,
        [(refused.clone(), "injected Trash refusal".into())]
    );
    assert_eq!(report.changed.as_slice(), std::slice::from_ref(&changed));
    assert!(catalog.get(good_id).unwrap().is_none());
    assert!(catalog.get(good_frame_id).unwrap().is_none());
    assert!(catalog.get(refused_id).unwrap().is_some());
    assert!(catalog.get(changed_id).unwrap().is_some());
    assert!(!good.exists());
}
#[test]
fn real_photos_and_bursts_are_deleted() {
    for sample in ["canon_r6.CR3", "canon_r6ii_roll.CR3"] {
        let Some((_dir, cat, _)) = imported(sample) else {
            return;
        };
        assert_deletes(&cat, sample);
    }
}

#[test]
fn imported_photos_are_deleted_however_they_were_added() {
    for (kind, name, extract_frames) in [
        ("plain", "a.arw", true),
        ("shared burst", "burst.cr3", false),
        ("extracted burst", "burst.cr3", true),
    ] {
        for copied in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let photo = write(dir.path().join("card").join(name), b"a photo");
            let options = if copied {
                copy_to(&dir.path().join("library"))
            } else {
                add()
            };
            let options = ImportOptions {
                extract_frames,
                ..options
            };
            let cat = Catalog::open_in_memory().unwrap();
            let backend = FakeBackend::default();
            import(
                &cat,
                std::slice::from_ref(&photo),
                plan(&cat, options, backend),
            );
            assert_deletes(&cat, &format!("{kind}, copied: {copied}"));
            assert_eq!(
                photo.exists(),
                copied || name == "burst.cr3" && extract_frames
            );
        }
    }
}

#[test]
fn renamed_and_relinked_photos_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let photo = write(dir.path().join("a.arw"), b"a photo");
    let cat = Catalog::open_in_memory().unwrap();
    let plan = plan(&cat, add(), FakeBackend::default());
    import(&cat, std::slice::from_ref(&photo), plan);
    let request = rename::Request::with_stem(&photo, "b").unwrap();
    let outcome = rename::rename(&cat, &[request], Default::default(), &mut |_| true).unwrap();
    let renamed = &outcome.renamed[0].to;
    let moved = dir.path().join("moved").join("c.arw");
    fs::create_dir(moved.parent().unwrap()).unwrap();
    fs::rename(renamed, &moved).unwrap();
    assert_eq!(relink(&cat, dir.path()).unwrap().relinked.len(), 1);
    assert_eq!(cat.all_assets().unwrap()[0].path, moved);
    assert_deletes(&cat, "renamed, then relinked");
}

/// Format 3 is 0.1.0's and format 7 is 0.5.0's.
#[test]
fn photos_from_older_catalogs_are_deleted() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for format in 0..=7 {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.rpedb");
        let sql = fs::read_to_string(fixtures.join(format!("schema_v{format}.sql"))).unwrap();
        let raw = rusqlite::Connection::open(&db).unwrap();
        raw.execute_batch(&sql).unwrap();
        // Give the frozen rows a real file each.
        let ids: Vec<i64> = {
            let mut rows = raw.prepare("SELECT id FROM assets").unwrap();
            let ids = rows.query_map([], |r| r.get(0)).unwrap();
            ids.map(Result::unwrap).collect()
        };
        for id in ids {
            let name = format!("{id}.arw");
            let bytes = format!("photo {id}").into_bytes();
            let path = write(dir.path().join(&name), &bytes);
            let hash = format!("{:x}", Sha256::digest(&bytes));
            raw.execute(
                "UPDATE assets SET path=?1, filename=?2, content_hash=?3, file_size=?4 WHERE id=?5",
                rusqlite::params![path.to_str(), name, hash, bytes.len() as i64, id],
            )
            .unwrap();
        }
        drop(raw);
        let cat = Catalog::open(&db).unwrap();
        assert_deletes(&cat, &format!("format {format}"));
    }
}
