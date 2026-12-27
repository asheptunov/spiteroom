//! Consolidated integration test binary for `rpe-cli`.
//!
//! `cli_trycmd` stays standalone for `scripts/ci/jobs/transcripts.sh`, and
//! `dcp` stays standalone because it uses a relative `#[path]` fixture module.

mod cli;
mod denoise;
mod icc;
mod rename;
mod restore;

#[test]
fn all_integration_test_files_are_wired() {
    use std::collections::BTreeSet;
    use std::path::Path;

    let wired: BTreeSet<&str> = [
        "cli_suite.rs",
        "cli_trycmd.rs",
        "dcp.rs",
        "cli.rs",
        "denoise.rs",
        "icc.rs",
        "rename.rs",
        "restore.rs",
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
        "unwired rpe-cli integration test file(s): {missing:?}. \
         Add them to tests/cli_suite.rs (or as a [[test]] entry in crates/rpe-cli/Cargo.toml)."
    );
}
