//! Deterministic local gallery for the running-app simulator acceptance runner.
use rpe_catalog::{Catalog, RollPolicy};
use serde_json::json;
use std::{fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(std::env::args_os().nth(1).expect("new fixture directory"));
    fs::create_dir(&root)?;
    let catalog = Catalog::open(root.join("Library.rpedb"))?;
    let mut photos = Vec::new();
    let mut paths = Vec::new();
    for (index, name) in ["Synthetic Coast.dng", "Synthetic Hills.dng"]
        .iter()
        .enumerate()
    {
        let (width, height) = (320, 240);
        let samples = (0..width * height)
            .map(|i| {
                let x = i % width;
                let y = i / width;
                let bright = if y < height / 2 + x / 6 { 11000 } else { 5000 };
                (bright + (x * 11 + y * 13 + index as u32 * 1000) % 3000) as u16
            })
            .collect::<Vec<_>>();
        let source = root.join(name);
        fs::write(
            &source,
            rpe_core::test_support::mosaic_dng(width, height, &samples),
        )?;
        let hash = rpe_catalog::import::hash_file(&source)?;
        let relative = PathBuf::from("Originals").join(&hash).join(name);
        let target = root.join(&relative);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::rename(source, &target)?;
        photos.push(json!({"hash": hash, "source": 0, "relative": relative}));
        paths.push(target);
    }
    let report = rpe_catalog::import::import_files(&catalog, &paths, RollPolicy::Unpack)?;
    assert_eq!(report.imported.len(), 2, "{report:?}");
    catalog.set_rating(report.imported[1], 3)?;
    fs::write(
        root.join("FilesLibrary.json"),
        serde_json::to_vec(&json!({
            "sources": [{"name": "On this iPad", "bookmark": [], "folder": true, "managed": true}],
            "photos": photos,
            "alternatives": [],
        }))?,
    )?;
    Ok(())
}
