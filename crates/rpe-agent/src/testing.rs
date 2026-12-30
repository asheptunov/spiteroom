//! Photos that exist only in a catalog, for tests that never read a file.

use std::path::{Path, PathBuf};

use rpe_catalog::{Asset, AssetId, Catalog, NewAsset};
use rpe_core::{DevelopSettings, ImageMetadata};

fn metadata(taken: &str) -> ImageMetadata {
    serde_json::from_value(serde_json::json!({
        "make": "Canon", "model": "R6", "lens": "RF 50mm", "iso": 200,
        "shutter_speed": 0.004, "aperture": 4.0, "focal_length": 50.0,
        "captured_at": taken, "orientation": "Normal",
        "width": 6000, "height": 4000, "bits_per_sample": 14,
        "cfa_pattern": "RGGB", "wb_coeffs": [2.0, 1.0, 1.5, 1.0],
        "black_levels": [0.0], "white_level": 16383,
        "gps": null, "copyright": null, "artist": null
    }))
    .expect("test metadata")
}

pub(crate) fn add(catalog: &Catalog, name: &str, taken: &str) -> AssetId {
    insert(
        catalog,
        PathBuf::from(format!("/shoot/{name}")),
        name,
        taken,
    )
}

/// A photo whose file exists.
pub(crate) fn add_file(catalog: &Catalog, file: &Path) -> AssetId {
    let name = file.file_name().unwrap().to_string_lossy();
    insert(catalog, file.into(), &name, "2026-05-01T10:00:00")
}

fn insert(catalog: &Catalog, path: PathBuf, name: &str, taken: &str) -> AssetId {
    catalog
        .insert_asset(&NewAsset {
            path,
            filename: name.into(),
            content_hash: format!("hash-{name}"),
            file_size: 1,
            captured_at: Some(taken.into()),
            metadata: metadata(taken),
            develop: DevelopSettings::default(),
            frame_index: 0,
            import_id: None,
            roll_origin: None,
        })
        .unwrap()
}

pub(crate) fn asset(id: AssetId, name: &str, taken: &str) -> Asset {
    let catalog = Catalog::open_in_memory().unwrap();
    let made = add(&catalog, name, taken);
    let mut asset = catalog.get(made).unwrap().unwrap();
    asset.id = id;
    asset
}

pub(crate) fn catalog(folder: &Path) -> (PathBuf, Catalog) {
    let path = folder.join("photos.rpedb");
    let catalog = Catalog::open(&path).unwrap();
    (path, catalog)
}
