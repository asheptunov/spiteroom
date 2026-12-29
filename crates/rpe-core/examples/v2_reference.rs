//! Writes the references that `tests/v2_reference.rs` checks. Run it from the
//! release whose look you are recording, through
//! `scripts/render-references.sh <tag> <minor>`.
//!
//! `v2_reference <output folder> [--whole]`; `--whole` stores every pixel, to
//! measure how two builds differ.

#[path = "../tests/v2_reference/cases.rs"]
mod cases;
#[path = "../tests/v2_reference/render.rs"]
mod render;
#[path = "../tests/v2_reference/scene.rs"]
mod scene;
#[path = "../tests/v2_reference/store.rs"]
#[allow(dead_code)]
mod store;

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("usage: v2_reference <folder> [--whole]"));
    let whole = args.next().as_deref() == Some("--whole");
    std::fs::create_dir_all(&out).expect("create output folder");

    let mut sources = render::Sources::default();
    let mut manifest = store::Manifest {
        release: env!("CARGO_PKG_VERSION").into(),
        scenes: Default::default(),
        cases: Vec::new(),
    };
    for case in cases::cases() {
        let settings = case.saved_json();
        let image = sources.render(case.scene, case.view, &settings);
        let png = out.join(format!("{}.png", case.name));
        if whole {
            let rgba = image::RgbaImage::from_raw(
                image.width as u32,
                image.height as u32,
                image.rgba.clone(),
            );
            rgba.expect("image size").save(&png).expect("write PNG");
        } else {
            store::sample(&image).save(&png).expect("write PNG");
        }
        let hash = sources.input_hash(case.scene);
        manifest.scenes.insert(case.scene.into(), hash);
        manifest.cases.push(store::Stored {
            name: case.name,
            scene: case.scene.into(),
            view: case.view.into(),
            width: image.width,
            height: image.height,
            hash: store::hash(image.rgba.iter().copied()),
            other_systems: Vec::new(),
            settings,
        });
    }
    let json = serde_json::to_string_pretty(&manifest).expect("manifest JSON");
    std::fs::write(out.join("manifest.json"), json + "\n").expect("write manifest");
    println!(
        "{} cases written to {}",
        manifest.cases.len(),
        out.display()
    );
}
