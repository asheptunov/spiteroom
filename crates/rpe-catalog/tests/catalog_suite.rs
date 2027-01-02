//! Consolidated integration test binary for `rpe-catalog`.
//!
//! Grouping flat integration suites into one binary avoids linking 24 separate
//! coverage executables and lets libtest schedule tests from every suite
//! concurrently across `RUST_TEST_THREADS`. `dcp_store` stays standalone
//! because it uses a `#[path = "support/dcp_fixture.rs"]` submodule.

mod burst_support;
mod common;

mod backup_recovery;
mod batch;
mod catalog_e2e;
mod catalog_management;
mod deletion_contents;
mod develop_history;
mod develop_snapshots;
mod develop_versions;
mod file_ops;
mod history_steps;
mod import_background;
mod import_copy;
mod import_events;
mod import_hardening;
mod import_safety;
mod import_scan;
mod link_indexes;
mod location_resolution;
mod managed_reconnect;
mod organized_import;
mod query_sql;
mod reconnect;
mod removal;
mod rename;
mod rescan_relink;
mod roll_import;
mod schema_migration;
mod sqlite_version;
mod tag_management;
mod upgrade_rehearsal;

// This check inspects the source checkout. The simulator bundle only carries
// the runtime fixtures.
#[cfg(not(all(target_os = "ios", target_abi = "sim")))]
#[test]
fn all_integration_test_files_are_wired() {
    use std::collections::BTreeSet;
    use std::path::Path;

    let wired: BTreeSet<&str> = [
        "catalog_suite.rs",
        // Standalone [[test]] entry in Cargo.toml:
        "dcp_store.rs",
        // Included modules above:
        "backup_recovery.rs",
        "batch.rs",
        "catalog_e2e.rs",
        "catalog_management.rs",
        "deletion_contents.rs",
        "develop_history.rs",
        "develop_snapshots.rs",
        "develop_versions.rs",
        "file_ops.rs",
        "history_steps.rs",
        "import_background.rs",
        "import_copy.rs",
        "import_events.rs",
        "import_hardening.rs",
        "import_safety.rs",
        "import_scan.rs",
        "link_indexes.rs",
        "location_resolution.rs",
        "organized_import.rs",
        "managed_reconnect.rs",
        "query_sql.rs",
        "reconnect.rs",
        "removal.rs",
        "rename.rs",
        "rescan_relink.rs",
        "roll_import.rs",
        "schema_migration.rs",
        "sqlite_version.rs",
        "tag_management.rs",
        "upgrade_rehearsal.rs",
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
        "unwired rpe-catalog integration test file(s): {missing:?}. \
         Add them to tests/catalog_suite.rs (or as a [[test]] entry in crates/rpe-catalog/Cargo.toml)."
    );
}
