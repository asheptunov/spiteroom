//! Consolidated integration test binary for `rpe-intake`.

mod contract_compatibility;
mod image_delivery;
mod image_prep;
#[path = "support/image_server.rs"]
mod image_server;
mod mock_transport;
mod panic_store;
mod spool_client;

#[test]
fn all_integration_test_files_are_wired() {
    use std::collections::BTreeSet;
    use std::path::Path;

    let wired: BTreeSet<&str> = [
        "intake_suite.rs",
        "contract_compatibility.rs",
        "image_delivery.rs",
        "image_prep.rs",
        "mock_transport.rs",
        "panic_store.rs",
        "spool_client.rs",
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
        "unwired rpe-intake integration test file(s): {missing:?}. \
         Add them to tests/intake_suite.rs (or as a [[test]] entry in crates/rpe-intake/Cargo.toml)."
    );
}
