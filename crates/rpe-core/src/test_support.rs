//! Shared support for fixture-gated integration tests — **not part of the
//! engine API** (`#[doc(hidden)]`). Lives in the library (not a test module)
//! so downstream crates' integration tests (e.g. `rpe-catalog`) share one
//! fixture contract instead of re-implementing the presence-check dance.

use std::path::PathBuf;

/// The dev-local `samples/` fixture directory at the workspace root, populated
/// by `scripts/fetch-sample.sh` from the private `test-fixtures` release.
pub fn samples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

/// Resolve fixture files under `samples/`, or signal the caller to skip.
///
/// Returns the paths when every named fixture is present. When any is missing,
/// logs a skip and returns `None` so the test can bail cleanly — **unless**
/// `RPE_REQUIRE_SAMPLES` is set (CI jobs that fetch fixtures set it), in which
/// case absence panics: a broken fetch must fail the gate, not silently pass.
pub fn fixtures_or_skip(names: &[&str]) -> Option<Vec<PathBuf>> {
    let dir = samples_dir();
    let paths: Vec<PathBuf> = names.iter().map(|n| dir.join(n)).collect();
    if paths.iter().all(|p| p.exists()) {
        return Some(paths);
    }
    assert!(
        std::env::var_os("RPE_REQUIRE_SAMPLES").is_none(),
        "RPE_REQUIRE_SAMPLES is set but fixtures are missing under {} — \
         run scripts/fetch-sample.sh",
        dir.display()
    );
    eprintln!(
        "skipping: sample fixtures not present under {}",
        dir.display()
    );
    None
}
