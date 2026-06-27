//! Parity smoke test over the Lightroom reference pair under `samples/`.
//!
//! Those assets are **dev-local** (gitignored, large) and absent from CI, and a
//! full-resolution decode is heavy — so this is `#[ignore]`d and additionally
//! skips itself if the files aren't present. Run it explicitly:
//!
//! ```text
//! cargo test -p rpe-core --test parity_samples -- --ignored --nocapture
//! ```
//!
//! It prints the parity report (a tracked metric for render-pipeline work) and
//! asserts only a generous non-blocking ceiling, so it guards against gross
//! regressions without failing while base-curve / white-balance parity lands.

use std::path::PathBuf;

use rpe_core::render::Renderer;
use rpe_core::{CpuRenderer, DevelopSettings, ParityOptions, RenderParams};

fn samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

#[test]
#[ignore = "needs dev-local samples/ assets; heavy full-res decode"]
fn defaults_render_parity_against_lightroom() {
    let dir = samples_dir();
    let raw = dir.join("DSC00121.ARW");
    let reference = dir.join("DSC00121-lightroom-defaults-rendered.jpg");
    if !raw.exists() || !reference.exists() {
        eprintln!(
            "skipping: sample assets not present under {}",
            dir.display()
        );
        return;
    }

    let decoded = rpe_core::decode(&raw).expect("decode RAW");
    let out = CpuRenderer::default()
        .render(&decoded, &DevelopSettings::default(), &RenderParams::full())
        .expect("render");
    let ref_img = image::open(&reference).expect("load reference").to_rgb8();

    let report = rpe_core::parity::compare(&out.image, &ref_img, &ParityOptions::default());
    println!("defaults parity vs Lightroom: {report:?}");

    // Ceilings reflect the base camera profile (baseline exposure + base tone
    // curve): defaults land at ΔE ≈ 2.8 (tone ≈ 2.8, color ≈ 1.7). These guard
    // against regressions with headroom; tighten further as WB parity (#38) and
    // a real camera profile (#18) close the residual color gap.
    assert!(
        report.delta_e_mean < 4.0,
        "defaults parity regressed: {report:?}"
    );
    assert!(report.luma_rms < 4.5, "tone parity regressed: {report:?}");
    assert!(
        report.chroma_rms < 3.0,
        "color parity regressed: {report:?}"
    );
}
