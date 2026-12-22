//! Shared test fixtures. Not a test binary itself (lives under `tests/common/`
//! rather than directly under `tests/`), included via `mod common;` by the
//! integration tests that need it.

use rusqlite::Connection;

/// Minimal-but-valid metadata JSON as a v0 build would have serialized it
/// (notably: no `cpp` field — that default is exercised too).
#[allow(dead_code)]
pub const V0_METADATA_JSON: &str = r#"{
    "make":"Test","model":"Cam","lens":null,"iso":100,"shutter_speed":0.01,
    "aperture":2.8,"focal_length":35.0,"captured_at":"2026-06-13T08:05:25",
    "orientation":"Normal","width":100,"height":100,"cfa_pattern":"RGGB",
    "bits_per_sample":14,"white_level":16383,"black_levels":[512.0,512.0,512.0,512.0],
    "wb_coeffs":[2.0,1.0,1.7,1.0],"gps":null,"copyright":null,"artist":null
}"#;

/// Load `sql` into a fresh SQLite database at `path`.
///
/// `#[allow(dead_code)]`: each integration test binary compiles this shared
/// module standalone, so an item used by some binaries (`backup_recovery.rs`
/// via [`build_v0_catalog`]) but not others (`schema_migration.rs`, which
/// calls this directly) looks unused from the latter's perspective under
/// `-D warnings`.
#[allow(dead_code)]
pub fn load_sql_into(path: &std::path::Path, sql: &str) {
    Connection::open(path).unwrap().execute_batch(sql).unwrap();
}

/// Build a byte-for-byte legacy v0 catalog at `path` — two assets, one tag —
/// exactly what pre-roll builds created. Loads `tests/fixtures/schema_v0.sql`
/// (the same frozen fixture the schema-corpus test opens), so this and the
/// corpus test can never drift apart.
#[allow(dead_code)]
pub fn build_v0_catalog(path: &std::path::Path) {
    load_sql_into(path, include_str!("../fixtures/schema_v0.sql"));
}

/// Build a byte-for-byte legacy v1 catalog at `path` — two assets, one tag,
/// no import tracking yet. Loads `tests/fixtures/schema_v1.sql`, so this and
/// the corpus test can never drift apart.
#[allow(dead_code)]
pub fn build_v1_catalog(path: &std::path::Path) {
    load_sql_into(path, include_str!("../fixtures/schema_v1.sql"));
}
