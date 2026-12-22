//! Guards the SQLite that `rusqlite` bundles into Spiteroom.

/// SQLite before 3.54.0 can return uninitialized memory when a catalog is opened
/// beside a `-wal` file with a different page size (RUSTSEC-2026-0459).
#[test]
fn bundled_sqlite_includes_the_wal_page_size_fix() {
    assert!(
        rusqlite::version_number() >= 3_054_000,
        "bundled SQLite is {}",
        rusqlite::version()
    );
}
