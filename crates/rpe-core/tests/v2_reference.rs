//! Released V2 edits must keep their exact look (#701).
//!
//! Each folder in `tests/v2_reference/` holds edits saved by one release and
//! the pixels that release rendered from them. Every later build must render
//! the same pixels. See `docs/V2_VERSIONS.md` before changing anything here.

#[path = "v2_reference/cases.rs"]
#[allow(dead_code)] // The case list is used by the generator example.
mod cases;
#[path = "v2_reference/render.rs"]
mod render;
#[path = "v2_reference/scene.rs"]
mod scene;
#[path = "v2_reference/store.rs"]
#[allow(dead_code)]
mod store;

use std::path::Path;

#[test]
fn released_edits_keep_their_pixels() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/v2_reference");
    let mut versions: Vec<_> = std::fs::read_dir(&root)
        .expect("reference folder")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.is_dir())
        .collect();
    versions.sort();
    for version in ["2.0", "2.1", "2.2"] {
        assert!(
            versions.iter().any(|dir| dir.ends_with(version)),
            "the V2 {version} references are missing"
        );
    }

    let mut sources = render::Sources::default();
    let (mut checked, mut failures) = (0, Vec::new());
    for dir in versions {
        let text = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest");
        let manifest: store::Manifest = serde_json::from_str(&text).expect("manifest JSON");
        assert!(!manifest.cases.is_empty());
        for (scene, hash) in &manifest.scenes {
            assert_eq!(
                &sources.input_hash(scene),
                hash,
                "the input scene {scene} changed; restore it and add a new scene instead"
            );
        }
        for case in &manifest.cases {
            checked += 1;
            let image = sources.render(&case.scene, &case.view, &case.settings);
            let label = format!(
                "{}/{}",
                dir.file_name().unwrap().to_string_lossy(),
                case.name
            );
            if (image.width, image.height) != (case.width, case.height) {
                failures.push(format!("{label}: the output size changed"));
            } else if !case.matches(&store::hash(image.rgba.iter().copied())) {
                if label == "2.2/xtrans-high-mix" {
                    let mac = image::open(dir.join("xtrans-high-mix.mac.png"))
                        .unwrap()
                        .into_rgba8();
                    assert_eq!(mac.as_raw().len(), image.rgba.len());
                    assert_eq!(store::hash(mac.as_raw().iter().copied()), case.hash);
                    let diffs: Vec<_> = mac
                        .as_raw()
                        .iter()
                        .zip(&image.rgba)
                        .enumerate()
                        .filter(|(_, (a, b))| a != b)
                        .map(|(i, (&a, &b))| (i / 4, i % 4, a, b))
                        .collect();
                    eprintln!("Full comparison of {} pixels, {} channels differ, first 10 {:?}, rendered hash {}",
                        image.rgba.len()/4, diffs.len(), &diffs[..diffs.len().min(10)], store::hash(image.rgba.iter().copied()));
                }
                let reference = dir.join(format!("{}.png", case.name));
                failures.push(format!(
                    "{label}: {}",
                    store::difference(&reference, &image)
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {checked} released edits render differently. A change that alters a saved photo \
         needs a new V2 minor version (docs/V2_VERSIONS.md).\n{}",
        failures.len(),
        failures.join("\n")
    );
}
