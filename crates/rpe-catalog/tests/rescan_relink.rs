//! Tests for rescan (missing/offline detection) and relink (re-pointing moved
//! originals by content hash) — M3 Phase B. Uses real temp files on disk; no
//! RAW decoding is involved, so these run anywhere.

use std::path::Path;

use rpe_catalog::{
    relink, relink_with, rescan, AssetId, Catalog, NewAsset, RelinkOptions, RelinkSearch,
    RelinkTarget,
};
use rpe_core::{DevelopSettings, ImageMetadata, Orientation};
use sha2::{Digest, Sha256};

fn fake_metadata() -> ImageMetadata {
    ImageMetadata {
        make: "Test".into(),
        model: "Cam".into(),
        lens: None,
        iso: Some(100),
        shutter_speed: Some(1.0 / 100.0),
        aperture: Some(2.8),
        focal_length: Some(35.0),
        captured_at: Some("2026-06-13T08:05:25".into()),
        orientation: Orientation::Normal,
        width: 100,
        height: 100,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 14,
        white_level: 16383,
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

/// Catalogue an asset pointing at `path` with content hash `hash`.
fn insert_at(cat: &Catalog, path: &Path, hash: &str) -> AssetId {
    insert_frame_at(cat, path, hash, 0)
}

/// Catalogue one frame of a (possibly multi-frame) file.
fn insert_frame_at(cat: &Catalog, path: &Path, hash: &str, frame_index: u32) -> AssetId {
    cat.insert_asset(&new_asset(path, hash, frame_index))
        .unwrap()
}

fn new_asset(path: &Path, hash: &str, frame_index: u32) -> NewAsset {
    NewAsset {
        path: path.to_path_buf(),
        filename: path.file_name().unwrap().to_string_lossy().into_owned(),
        content_hash: hash.to_string(),
        file_size: 1234,
        captured_at: None,
        metadata: fake_metadata(),
        develop: DevelopSettings::default(),
        frame_index,
        import_id: None,
        roll_origin: None,
    }
}

/// Write bytes to a file and return their SHA-256 hex (matching import's hash).
fn write_raw(path: &Path, bytes: &[u8]) -> String {
    std::fs::write(path, bytes).unwrap();
    format!("{:x}", Sha256::digest(bytes))
}

#[test]
fn rescan_flags_missing_then_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    // One asset whose file exists, one whose file does not.
    let here = dir.path().join("here.arw");
    let here_hash = write_raw(&here, b"present");
    let present = insert_at(&cat, &here, &here_hash);

    let gone = dir.path().join("gone.arw");
    let mut asset = new_asset(&gone, &format!("{:x}", Sha256::digest(b"back")), 0);
    asset.file_size = 4;
    asset.metadata.captured_at = None;
    let absent = cat.insert_asset(&asset).unwrap();

    // First rescan: the absent file is newly missing; the present one unchanged.
    let r = rescan(&cat).unwrap();
    assert_eq!(r.newly_missing, vec![absent]);
    assert!(r.recovered.is_empty());
    assert_eq!(r.unchanged, 1);
    assert!(cat.get(absent).unwrap().unwrap().missing);
    assert!(!cat.get(present).unwrap().unwrap().missing);

    // The file reappears; a second rescan recovers it.
    write_raw(&gone, b"back");
    let r2 = rescan(&cat).unwrap();
    assert_eq!(r2.recovered, vec![absent]);
    assert!(r2.newly_missing.is_empty());
    assert_eq!(r2.unchanged, 1);
    assert!(!cat.get(absent).unwrap().unwrap().missing);
}

#[test]
fn relink_repoints_moved_file_by_hash() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    // An asset that was imported from a now-nonexistent path, plus a second
    // missing asset whose content is nowhere to be found.
    let old_path = dir.path().join("originals/DSC1.arw");
    let bytes = b"the-real-pixels";
    let hash = format!("{:x}", Sha256::digest(bytes));
    let moved = insert_at(&cat, &old_path, &hash);
    let orphan = insert_at(&cat, &dir.path().join("originals/DSC2.arw"), "no-such-hash");

    cat.set_missing(moved, true).unwrap();
    cat.set_missing(orphan, true).unwrap();

    // The file turns up under a new name in a different subtree.
    let new_dir = dir.path().join("backup");
    std::fs::create_dir_all(&new_dir).unwrap();
    let new_path = new_dir.join("renamed.arw");
    write_raw(&new_path, bytes);

    let r = relink(&cat, &new_dir).unwrap();
    assert_eq!(r.relinked, vec![(moved, new_path.clone())]);
    assert_eq!(r.still_missing, vec![orphan]);

    // The moved asset now points at the recovered file, filename refreshed,
    // missing cleared; the orphan is untouched.
    let a = cat.get(moved).unwrap().unwrap();
    assert_eq!(a.path, new_path);
    assert_eq!(a.filename, "renamed.arw");
    assert!(!a.missing);
    assert!(cat.get(orphan).unwrap().unwrap().missing);
}

#[test]
fn relink_is_a_noop_when_nothing_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();
    let p = dir.path().join("a.arw");
    let h = write_raw(&p, b"x");
    let id = insert_at(&cat, &p, &h); // present, not missing

    let r = relink(&cat, dir.path()).unwrap();
    assert!(r.relinked.is_empty());
    assert!(r.still_missing.is_empty());
    assert_eq!(r.candidates_hashed, 0);
    let asset = cat.get(id).unwrap().unwrap();
    assert_eq!(asset.path, p);
    assert!(!asset.missing);
}

#[test]
fn scoped_relink_recovers_absent_asset_before_rescan_marks_it_missing() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    let old_path = dir.path().join("moved/original.arw");
    let bytes = b"stale-catalog-original";
    let hash = format!("{:x}", Sha256::digest(bytes));
    let id = insert_at(&cat, &old_path, &hash);
    assert!(!old_path.exists());
    assert!(
        !cat.get(id).unwrap().unwrap().missing,
        "the regression requires stale missing=false state"
    );

    let replacement_dir = dir.path().join("recovered");
    std::fs::create_dir_all(&replacement_dir).unwrap();
    let replacement = replacement_dir.join("renamed.arw");
    write_raw(&replacement, bytes);

    let report = relink_with(
        &cat,
        &RelinkOptions {
            target: RelinkTarget::Asset(id),
            search: RelinkSearch::File(replacement.clone()),
            fan_out: true,
        },
    )
    .unwrap();

    assert_eq!(report.relinked, vec![(id, replacement.clone())]);
    assert!(report.still_missing.is_empty());
    let asset = cat.get(id).unwrap().unwrap();
    assert_eq!(asset.path, replacement);
    assert_eq!(asset.filename, "renamed.arw");
    assert!(!asset.missing);
}

/// A moved roll file re-points **every** frame's row — the per-row design
/// (frame = full asset row sharing the file's path and hash) means relink
/// needs no roll-specific code, and this pins that it really behaves so.
#[test]
fn relink_repoints_all_frames_of_a_moved_roll() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    let old_path = dir.path().join("originals/burst.cr3");
    let bytes = b"one-file-three-frames";
    let hash = format!("{:x}", Sha256::digest(bytes));
    let frames: Vec<AssetId> = (0..3)
        .map(|f| insert_frame_at(&cat, &old_path, &hash, f))
        .collect();
    for &id in &frames {
        cat.set_missing(id, true).unwrap();
    }

    // The roll turns up under a new name elsewhere.
    let new_dir = dir.path().join("backup");
    std::fs::create_dir_all(&new_dir).unwrap();
    let new_path = new_dir.join("renamed.cr3");
    write_raw(&new_path, bytes);

    let r = relink(&cat, &new_dir).unwrap();
    let mut relinked_ids: Vec<AssetId> = r.relinked.iter().map(|(id, _)| *id).collect();
    relinked_ids.sort_unstable();
    assert_eq!(relinked_ids, frames, "every frame row re-pointed");
    assert!(r.still_missing.is_empty());
    for &id in &frames {
        let a = cat.get(id).unwrap().unwrap();
        assert_eq!(a.path, new_path);
        assert!(!a.missing);
    }
    // Frame identity survives the move.
    let indices: Vec<u32> = frames
        .iter()
        .map(|&id| cat.get(id).unwrap().unwrap().frame_index)
        .collect();
    assert_eq!(indices, vec![0, 1, 2]);
}

#[test]
fn relink_ignores_non_raw_files_with_matching_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    let bytes = b"content";
    let hash = format!("{:x}", Sha256::digest(bytes));
    let id = insert_at(&cat, &dir.path().join("gone.arw"), &hash);
    cat.set_missing(id, true).unwrap();

    // Same bytes, but in a non-RAW file: relink must not consider it.
    write_raw(&dir.path().join("decoy.txt"), bytes);

    let r = relink(&cat, dir.path()).unwrap();
    assert!(r.relinked.is_empty());
    assert_eq!(r.still_missing, vec![id]);
}

#[test]
fn scoped_relink_repairs_wsl_corrupted_folder_paths() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    let old_root = Path::new("/mnt/c/Users/andri/Documents/RawPhotoEditor/samples");
    let old_a = old_root.join("DSC00121.ARW");
    let old_b = old_root.join("DSC00122.ARW");
    let bytes_a = b"sony-a1ii-sample-a";
    let bytes_b = b"sony-a1ii-sample-b";
    let hash_a = format!("{:x}", Sha256::digest(bytes_a));
    let hash_b = format!("{:x}", Sha256::digest(bytes_b));
    let a = insert_at(&cat, &old_a, &hash_a);
    let b = insert_at(&cat, &old_b, &hash_b);
    cat.set_missing(a, true).unwrap();
    cat.set_missing(b, true).unwrap();

    let windows_root = dir
        .path()
        .join("Users/andri/Documents/RawPhotoEditor/samples");
    std::fs::create_dir_all(&windows_root).unwrap();
    let new_a = windows_root.join("DSC00121.ARW");
    let new_b = windows_root.join("DSC00122.ARW");
    write_raw(&new_a, bytes_a);
    write_raw(&new_b, bytes_b);

    let report = relink_with(
        &cat,
        &RelinkOptions {
            target: RelinkTarget::Folder(old_root.to_path_buf()),
            search: RelinkSearch::Directory(windows_root.clone()),
            fan_out: true,
        },
    )
    .unwrap();

    assert_eq!(
        report.relinked,
        vec![(a, new_a.clone()), (b, new_b.clone())]
    );
    assert!(report.still_missing.is_empty());
    assert_eq!(cat.get(a).unwrap().unwrap().path, new_a);
    assert_eq!(cat.get(b).unwrap().unwrap().path, new_b);
}

#[test]
fn folder_relink_can_fan_out_to_sibling_folders() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    let birds_old = dir.path().join("old_drive/2026/birds/a.arw");
    let mammals_old = dir.path().join("old_drive/2026/mammals/b.arw");
    let flowers_old = dir.path().join("old_drive/2026/flowers/c.arw");
    let hash_a = format!("{:x}", Sha256::digest(b"birds"));
    let hash_b = format!("{:x}", Sha256::digest(b"mammals"));
    let hash_c = format!("{:x}", Sha256::digest(b"flowers"));
    let a = insert_at(&cat, &birds_old, &hash_a);
    let b = insert_at(&cat, &mammals_old, &hash_b);
    let c = insert_at(&cat, &flowers_old, &hash_c);
    for id in [a, b, c] {
        cat.set_missing(id, true).unwrap();
    }

    let new_root = dir.path().join("new_drive/2026");
    let birds_new = new_root.join("birds/a.arw");
    let mammals_new = new_root.join("mammals/b.arw");
    std::fs::create_dir_all(birds_new.parent().unwrap()).unwrap();
    std::fs::create_dir_all(mammals_new.parent().unwrap()).unwrap();
    write_raw(&birds_new, b"birds");
    write_raw(&mammals_new, b"mammals");

    let report = relink_with(
        &cat,
        &RelinkOptions {
            target: RelinkTarget::Folder(birds_old.parent().unwrap().to_path_buf()),
            search: RelinkSearch::Directory(new_root),
            fan_out: true,
        },
    )
    .unwrap();

    assert_eq!(report.relinked, vec![(a, birds_new), (b, mammals_new)]);
    assert_eq!(report.still_missing, vec![c]);
    assert!(!cat.get(a).unwrap().unwrap().missing);
    assert!(!cat.get(b).unwrap().unwrap().missing);
    assert!(cat.get(c).unwrap().unwrap().missing);
}

#[test]
fn folder_relink_without_fan_out_stays_in_scope() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    let birds_old = dir.path().join("old/2026/birds/a.arw");
    let mammals_old = dir.path().join("old/2026/mammals/b.arw");
    let hash_a = format!("{:x}", Sha256::digest(b"a"));
    let hash_b = format!("{:x}", Sha256::digest(b"b"));
    let a = insert_at(&cat, &birds_old, &hash_a);
    let b = insert_at(&cat, &mammals_old, &hash_b);
    cat.set_missing(a, true).unwrap();
    cat.set_missing(b, true).unwrap();

    let new_root = dir.path().join("new/2026");
    let new_a = new_root.join("birds/a.arw");
    let new_b = new_root.join("mammals/b.arw");
    std::fs::create_dir_all(new_a.parent().unwrap()).unwrap();
    std::fs::create_dir_all(new_b.parent().unwrap()).unwrap();
    write_raw(&new_a, b"a");
    write_raw(&new_b, b"b");

    let report = relink_with(
        &cat,
        &RelinkOptions {
            target: RelinkTarget::Folder(birds_old.parent().unwrap().to_path_buf()),
            search: RelinkSearch::Directory(new_root),
            fan_out: false,
        },
    )
    .unwrap();

    assert_eq!(report.relinked, vec![(a, new_a)]);
    assert!(report.still_missing.is_empty());
    assert_eq!(report.not_searched, 1, "the sibling was left out");
    assert!(
        cat.get(b).unwrap().unwrap().missing,
        "sibling was not touched"
    );
}

#[test]
fn single_photo_file_relink_can_recover_siblings_from_parent_folder() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    let old_a = dir.path().join("gone/a.arw");
    let old_b = dir.path().join("gone/b.arw");
    let hash_a = format!("{:x}", Sha256::digest(b"a"));
    let hash_b = format!("{:x}", Sha256::digest(b"b"));
    let a = insert_at(&cat, &old_a, &hash_a);
    let b = insert_at(&cat, &old_b, &hash_b);
    cat.set_missing(a, true).unwrap();
    cat.set_missing(b, true).unwrap();

    let found = dir.path().join("found");
    std::fs::create_dir_all(&found).unwrap();
    let new_a = found.join("renamed-a.arw");
    let new_b = found.join("renamed-b.arw");
    write_raw(&new_a, b"a");
    write_raw(&new_b, b"b");

    let report = relink_with(
        &cat,
        &RelinkOptions {
            target: RelinkTarget::Asset(a),
            search: RelinkSearch::File(new_a.clone()),
            fan_out: true,
        },
    )
    .unwrap();

    assert_eq!(report.relinked, vec![(a, new_a), (b, new_b)]);
    assert!(report.still_missing.is_empty());
}

#[test]
fn single_photo_file_relink_rejects_wrong_file_by_hash() {
    let dir = tempfile::tempdir().unwrap();
    let cat = Catalog::open_in_memory().unwrap();

    let old = dir.path().join("gone/a.arw");
    let hash = format!("{:x}", Sha256::digest(b"expected"));
    let id = insert_at(&cat, &old, &hash);
    cat.set_missing(id, true).unwrap();

    let wrong = dir.path().join("wrong.arw");
    write_raw(&wrong, b"different bytes with plausible name");

    let report = relink_with(
        &cat,
        &RelinkOptions {
            target: RelinkTarget::Asset(id),
            search: RelinkSearch::File(wrong),
            fan_out: false,
        },
    )
    .unwrap();

    assert!(report.relinked.is_empty());
    assert_eq!(report.still_missing, vec![id]);
    assert!(cat.get(id).unwrap().unwrap().missing);
}

#[test]
fn path_states_preserve_chunk_boundaries_and_lowest_frame_visibility() {
    use rpe_catalog::PathState::{Absent, Hidden, Visible};

    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let roll = dir.path().join("roll's original.arw");
    let visible = dir.path().join("visible.nef");
    let missing = dir.path().join("missing.dng");
    let first = insert_frame_at(&catalog, &roll, "same-roll", 2);
    insert_frame_at(&catalog, &roll, "same-roll", 3);
    insert_at(&catalog, &visible, "other");
    catalog.hide_assets(&[first]).unwrap();
    assert_eq!(catalog.path_state(&roll).unwrap(), Hidden);

    let input = [&missing, &roll, &visible, &roll];
    let expected = [Absent, Hidden, Visible, Hidden];
    for length in [0, 1, 499, 500, 501, 1_500] {
        let paths: Vec<_> = input
            .iter()
            .cycle()
            .take(length)
            .map(|p| (*p).clone())
            .collect();
        let states: Vec<_> = expected.into_iter().cycle().take(length).collect();
        assert_eq!(catalog.path_states(&paths).unwrap(), states);
    }

    std::fs::write(&roll, b"roll").unwrap();
    std::fs::write(&visible, b"visible").unwrap();
    let scan = rpe_catalog::scan_dir(&catalog, dir.path(), true).unwrap();
    assert_eq!(scan.len(), 2);
    assert_eq!(scan[0].path, roll);
    assert!(!scan[0].already_imported);
    assert!(scan[1].already_imported);
}

#[cfg(unix)]
#[test]
fn path_states_preserve_non_utf8_inputs_positionally() {
    use rpe_catalog::PathState::{Absent, Visible};
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let first = dir
        .path()
        .join(std::ffi::OsStr::from_bytes(b"photo-\xff.arw"));
    let second = dir
        .path()
        .join(std::ffi::OsStr::from_bytes(b"photo-\xfe.arw"));
    let missing = dir.path().join("missing.arw");
    insert_at(&catalog, &first, "first");
    assert_eq!(
        catalog.path_states(&[second, missing, first]).unwrap(),
        [Visible, Absent, Visible]
    );
}

#[test]
fn path_state_reports_an_existing_row_without_an_active_version() {
    use rpe_catalog::PathState::Visible;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.rpedb");
    let photo = dir.path().join("photo.arw");
    let catalog = Catalog::open(&db).unwrap();
    let id = insert_at(&catalog, &photo, "photo");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "DELETE FROM asset_active_versions WHERE asset_id = ?1",
            [id],
        )
        .unwrap();
    assert!(catalog.find_by_path(&photo).unwrap().is_none());
    assert_eq!(catalog.path_state(&photo).unwrap(), Visible);
    assert_eq!(catalog.path_states(&[photo]).unwrap(), [Visible]);
}

#[test]
fn relink_preview_discards_replaced_candidate_without_changing_catalog() {
    use rpe_catalog::relink::RelinkPreview;
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let old = dir.path().join("missing/photo.arw");
    let new = dir.path().join("photo.arw");
    let hash = write_raw(&new, b"original");
    let id = insert_at(&catalog, &old, &hash);
    let options = RelinkOptions {
        target: RelinkTarget::Asset(id),
        search: RelinkSearch::File(new.clone()),
        fan_out: false,
    };
    assert!(RelinkPreview::discover(options.clone(), &AtomicBool::new(true)).is_none());
    let preview = RelinkPreview::discover(options, &AtomicBool::new(false)).unwrap();
    assert_eq!(catalog.get(id).unwrap().unwrap().path, old);

    let modified = std::fs::metadata(&new).unwrap().modified().unwrap();
    std::fs::write(&new, b"impostor").unwrap();
    // Preserve the original path, size, file id, and timestamp. Quick identity
    // checks can accept this in-place edit; apply must verify the bytes again.
    std::fs::File::options()
        .write(true)
        .open(&new)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    let report = preview.apply(&catalog).unwrap();
    assert!(report.relinked.is_empty());
    assert_eq!(report.still_missing, [id]);
    assert_eq!(catalog.get(id).unwrap().unwrap().path, old);
}

#[test]
fn relink_worker_rehashes_candidate_changed_after_discovery() {
    use rpe_catalog::relink::RelinkPreview;
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("catalog.rpedb");
    let catalog = Catalog::open(&db).unwrap();
    let old = dir.path().join("missing/photo.arw");
    let new = dir.path().join("photo.arw");
    let hash = write_raw(&new, b"original");
    let id = insert_at(&catalog, &old, &hash);
    let options = RelinkOptions {
        target: RelinkTarget::Asset(id),
        search: RelinkSearch::File(new.clone()),
        fan_out: false,
    };
    let preview = RelinkPreview::discover(options, &AtomicBool::new(false)).unwrap();
    let expected =
        rpe_catalog::relink::RelinkExpectedTarget::capture(&catalog.get(id).unwrap().unwrap());
    let writer = Catalog::open(&db).unwrap();

    // The candidate changes after background discovery. The writer worker
    // must hash its current bytes before applying the path update.
    std::fs::write(&new, b"impostor").unwrap();
    let report = preview
        .apply_checked(&writer, &db, Some(&expected), &AtomicBool::new(false))
        .unwrap();

    assert!(report.relinked.is_empty());
    assert_eq!(report.still_missing, [id]);
    assert_eq!(catalog.get(id).unwrap().unwrap().path, old);
}

#[test]
fn relink_worker_ignores_candidate_disconnected_after_discovery() {
    use rpe_catalog::relink::RelinkPreview;
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("catalog.rpedb");
    let catalog = Catalog::open(&db).unwrap();
    let old = dir.path().join("missing/photo.arw");
    let candidate = dir.path().join("photo.arw");
    let hash = write_raw(&candidate, b"original");
    let id = insert_at(&catalog, &old, &hash);
    let options = RelinkOptions {
        target: RelinkTarget::Asset(id),
        search: RelinkSearch::File(candidate.clone()),
        fan_out: false,
    };
    let preview = RelinkPreview::discover(options, &AtomicBool::new(false)).unwrap();
    let expected =
        rpe_catalog::relink::RelinkExpectedTarget::capture(&catalog.get(id).unwrap().unwrap());
    let writer = rpe_catalog::management::connect(&db).unwrap();

    // Simulate a removable volume disappearing after candidate discovery.
    std::fs::remove_file(&candidate).unwrap();
    let report = preview
        .apply_checked(&writer, &db, Some(&expected), &AtomicBool::new(false))
        .unwrap();

    assert!(report.relinked.is_empty());
    assert_eq!(report.still_missing, [id]);
    assert_eq!(catalog.get(id).unwrap().unwrap().path, old);
}

#[test]
fn relink_preview_uses_current_row_eligibility_after_discovery() {
    use rpe_catalog::relink::RelinkPreview;
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let old = dir.path().join("missing/photo.arw");
    let new = dir.path().join("photo.arw");
    let hash = write_raw(&new, b"original");
    let id = insert_at(&catalog, &old, &hash);
    let options = RelinkOptions {
        target: RelinkTarget::Asset(id),
        search: RelinkSearch::File(new.clone()),
        fan_out: false,
    };
    let preview = RelinkPreview::discover(options, &AtomicBool::new(false)).unwrap();

    // The original returns at its catalogued path after discovery. The apply
    // step must re-read eligibility instead of using a stale row snapshot.
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    write_raw(&old, b"original");
    catalog.set_missing(id, false).unwrap();
    let report = preview.apply(&catalog).unwrap();

    assert!(report.relinked.is_empty());
    assert!(report.still_missing.is_empty());
    assert_eq!(catalog.get(id).unwrap().unwrap().path, old);
}

#[test]
fn relink_worker_rejects_a_target_row_changed_after_discovery() {
    use rpe_catalog::relink::RelinkPreview;
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("catalog.rpedb");
    let catalog = Catalog::open(&db).unwrap();
    let old = dir.path().join("missing/photo.arw");
    let new = dir.path().join("photo.arw");
    let hash = write_raw(&new, b"original");
    let id = insert_at(&catalog, &old, &hash);
    let expected =
        rpe_catalog::relink::RelinkExpectedTarget::capture(&catalog.get(id).unwrap().unwrap());
    let preview = RelinkPreview::discover(
        RelinkOptions {
            target: RelinkTarget::Asset(id),
            search: RelinkSearch::File(new.clone()),
            fan_out: false,
        },
        &AtomicBool::new(false),
    )
    .unwrap();

    let changed = dir.path().join("updated/photo.arw");
    catalog.relink_path(id, &changed).unwrap();
    let writer = Catalog::open(&db).unwrap();
    let result = preview.apply_checked(&writer, &db, Some(&expected), &AtomicBool::new(false));

    assert!(result.is_err());
    assert_eq!(catalog.get(id).unwrap().unwrap().path, changed);
    assert_ne!(catalog.get(id).unwrap().unwrap().path, new);
}

#[test]
fn relink_preview_uses_current_path_owners_after_discovery() {
    use rpe_catalog::relink::RelinkPreview;
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("catalog.rpedb");
    let catalog = Catalog::open(&db).unwrap();
    let old = dir.path().join("missing/photo.arw");
    let new = dir.path().join("photo.arw");
    let hash = write_raw(&new, b"original");
    let target = insert_at(&catalog, &old, &hash);
    let owner_old = dir.path().join("owner/other.arw");
    let owner = insert_at(&catalog, &owner_old, "different-content");
    let options = RelinkOptions {
        target: RelinkTarget::Asset(target),
        search: RelinkSearch::File(new.clone()),
        fan_out: false,
    };
    let preview = RelinkPreview::discover(options, &AtomicBool::new(false)).unwrap();
    let expected =
        rpe_catalog::relink::RelinkExpectedTarget::capture(&catalog.get(target).unwrap().unwrap());

    // Another catalog operation claims the candidate after discovery. Its
    // path ownership must be observed before relink writes.
    catalog.relink_path(owner, &new).unwrap();
    let writer = Catalog::open(&db).unwrap();
    let report = preview
        .apply_checked(&writer, &db, Some(&expected), &AtomicBool::new(false))
        .unwrap();

    assert!(report.relinked.is_empty());
    assert_eq!(report.already_used, [(target, new.clone())]);
    assert_eq!(catalog.get(target).unwrap().unwrap().path, old);
    assert_eq!(catalog.get(owner).unwrap().unwrap().path, new);
}

#[test]
fn relink_preview_second_pass_does_not_use_a_stale_discovery_match() {
    use rpe_catalog::relink::RelinkPreview;
    use std::sync::atomic::AtomicBool;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("catalog.rpedb");
    let catalog = Catalog::open(&db).unwrap();
    let old = dir.path().join("missing/photo.arw");
    let found = dir.path().join("found");
    std::fs::create_dir_all(&found).unwrap();
    let stale = found.join("photo.arw");
    let owned = found.join("alternate.arw");
    let hash = write_raw(&stale, b"original");
    write_raw(&owned, b"original");
    let target = insert_at(&catalog, &old, &hash);
    let owner_old = dir.path().join("owner/other.arw");
    let owner = insert_at(&catalog, &owner_old, "different-content");
    let options = RelinkOptions {
        target: RelinkTarget::Asset(target),
        search: RelinkSearch::Directory(found),
        fan_out: false,
    };
    let preview = RelinkPreview::discover(options, &AtomicBool::new(false)).unwrap();
    let expected =
        rpe_catalog::relink::RelinkExpectedTarget::capture(&catalog.get(target).unwrap().unwrap());

    // One initial match goes stale while the other becomes owned. The second
    // pass must only consider the revalidated match set, never the old stale
    // discovery paths.
    catalog.relink_path(owner, &owned).unwrap();
    let modified = std::fs::metadata(&stale).unwrap().modified().unwrap();
    std::fs::write(&stale, b"impostor").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    let writer = Catalog::open(&db).unwrap();
    let report = preview
        .apply_checked(&writer, &db, Some(&expected), &AtomicBool::new(false))
        .unwrap();

    assert!(report.relinked.is_empty());
    assert_eq!(report.already_used, [(target, owned.clone())]);
    assert_eq!(catalog.get(target).unwrap().unwrap().path, old);
    assert_eq!(catalog.get(owner).unwrap().unwrap().path, owned);
}
