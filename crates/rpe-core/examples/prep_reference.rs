//! Prepare Lightroom reference exports for the `test-fixtures` release:
//! downscale each full-resolution JPEG to a compact PNG via
//! [`rpe_core::parity::prepare_reference`] (the parity metric's own
//! linear-light resize, so scores against the PNG match scores against the
//! original).
//!
//! ```text
//! cargo run --release -p rpe-core --example prep_reference -- \
//!     [--max-dim 1024] [--out DIR] samples/DSC00121-lr-*.jpg
//! ```

use std::path::PathBuf;

fn main() {
    let mut max_dim: u32 = 1024;
    let mut out_dir: Option<PathBuf> = None;
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    while let Some(a) = args.first().cloned() {
        args.remove(0);
        match a.as_str() {
            "--max-dim" => max_dim = args.remove(0).parse().expect("--max-dim N"),
            "--out" => out_dir = Some(PathBuf::from(args.remove(0))),
            _ => inputs.push(PathBuf::from(a)),
        }
    }
    assert!(!inputs.is_empty(), "no input images given");

    for input in inputs {
        let img = image::open(&input)
            .unwrap_or_else(|e| panic!("load {}: {e}", input.display()))
            .to_rgb8();
        let prepped = rpe_core::parity::prepare_reference(&img, max_dim);
        let mut out = input.with_extension("png");
        if let Some(dir) = &out_dir {
            out = dir.join(out.file_name().unwrap());
        }
        prepped.save(&out).expect("write prepared PNG");
        println!(
            "{} {}x{} -> {} {}x{}",
            input.display(),
            img.width(),
            img.height(),
            out.display(),
            prepped.width(),
            prepped.height()
        );
    }
}
