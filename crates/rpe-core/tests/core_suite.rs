//! Consolidated integration test binary for `rpe-core`.
//!
//! Grouping flat integration suites into one binary avoids linking ~25 separate
//! ~95 MB coverage executables and lets libtest schedule tests from every suite
//! concurrently across `RUST_TEST_THREADS`. Suites with submodule trees
//! (`demosaic`, `dcp_transform`, `viewport`, `xtrans_highlights`) and ignored
//! parity gates (`parity_samples`, `micro_samples`) stay standalone `[[test]]`
//! targets in `Cargo.toml`.

mod adaptive_sampling;
mod backlit_shadows;
mod brand;
mod camera_white;
mod color_nr;
mod creative_look;
mod dcp;
mod dcp_binding;
mod dcp_neutral;
mod decode_formats;
mod dng_exposure;
mod extract_dng;
mod fit_color;
mod fixed_recovery;
mod float_sharpen;
mod highlight_continuity;
mod highlight_recovery;
mod manual_nr;
mod mask_frame;
mod preview_fit;
mod preview_nr;
mod preview_only;
mod preview_orientation;
mod process_version;
mod recovery_views;
mod texture_guide;
mod v2_minor;
mod vibrance_response;
mod wb_label;
mod working_space;

#[test]
fn all_integration_test_files_are_wired() {
    use std::collections::BTreeSet;
    use std::path::Path;

    let wired: BTreeSet<&str> = [
        "core_suite.rs",
        // Standalone [[test]] entries in Cargo.toml:
        "dcp_transform.rs",
        "demosaic.rs",
        "develop_recipe_parity.rs",
        "micro_samples.rs",
        "parity_samples.rs",
        "preview_memory.rs",
        "v2_reference.rs",
        "viewport.rs",
        "xtrans_highlights.rs",
        // Included modules above:
        "adaptive_sampling.rs",
        "backlit_shadows.rs",
        "brand.rs",
        "camera_white.rs",
        "color_nr.rs",
        "creative_look.rs",
        "dcp.rs",
        "dcp_binding.rs",
        "dcp_neutral.rs",
        "decode_formats.rs",
        "dng_exposure.rs",
        "extract_dng.rs",
        "fit_color.rs",
        "fixed_recovery.rs",
        "float_sharpen.rs",
        "highlight_continuity.rs",
        "highlight_recovery.rs",
        "manual_nr.rs",
        "mask_frame.rs",
        "preview_fit.rs",
        "preview_nr.rs",
        "preview_only.rs",
        "preview_orientation.rs",
        "process_version.rs",
        "recovery_views.rs",
        "texture_guide.rs",
        "v2_minor.rs",
        "vibrance_response.rs",
        "wb_label.rs",
        "working_space.rs",
    ]
    .into_iter()
    .collect();

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("read tests dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if !wired.contains(name.as_str()) {
                missing.push(name);
            }
        }
    }
    assert!(
        missing.is_empty(),
        "unwired rpe-core integration test file(s): {missing:?}. \
         Add them to tests/core_suite.rs (or as a [[test]] entry in crates/rpe-core/Cargo.toml)."
    );
}
