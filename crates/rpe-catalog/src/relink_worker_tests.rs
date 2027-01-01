use super::*;
use crate::store::NewAsset;
use sha2::{Digest, Sha256};

fn metadata() -> rpe_core::ImageMetadata {
    rpe_core::ImageMetadata {
        make: "test".into(),
        model: "camera".into(),
        lens: None,
        iso: Some(100),
        shutter_speed: Some(0.01),
        aperture: Some(2.8),
        focal_length: Some(35.0),
        captured_at: None,
        orientation: rpe_core::Orientation::Normal,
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

#[test]
fn cancellation_after_final_candidate_hash_rolls_back_before_commit() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open_in_memory().unwrap();
    let candidate = dir.path().join("photo.arw");
    std::fs::write(&candidate, b"original").unwrap();
    let old = dir.path().join("missing/photo.arw");
    let hash = format!("{:x}", Sha256::digest(b"original"));
    let id = catalog
        .insert_asset(&NewAsset {
            path: old.clone(),
            filename: "photo.arw".into(),
            content_hash: hash,
            file_size: 8,
            captured_at: None,
            metadata: metadata(),
            develop: rpe_core::DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap();
    let options = RelinkOptions {
        target: super::super::RelinkTarget::Asset(id),
        search: RelinkSearch::File(candidate),
        fan_out: false,
    };
    let preview = RelinkPreview::discover(options.clone(), &AtomicBool::new(false)).unwrap();
    let matches = preview
        .files
        .into_iter()
        .map(|(path, identity)| Candidate { path, identity });
    let cancel = AtomicBool::new(false);

    let result = apply_matches_with_checkpoint(
        &catalog,
        &options,
        preview.attempted,
        matches,
        ApplyGuards::default(),
        &cancel,
        || cancel.store(true, Ordering::Relaxed),
    );

    assert!(result.is_err());
    assert_eq!(catalog.get(id).unwrap().unwrap().path, old);
}
