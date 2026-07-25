//! Integrity checking: report types plus the checks themselves, run against a
//! raw `Connection` so [`crate::store::Catalog::check_quick`] and
//! [`crate::store::Catalog::check_deep`] are thin delegations.

use rpe_core::{DevelopSettings, ImageMetadata};
use rusqlite::Connection;

use crate::error::Result;
use crate::model::{AssetId, ColorLabel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Data is unusual but the catalog remains usable (e.g. an out-of-range
    /// rating clamped on read).
    Warning,
    /// Data is corrupt or inconsistent; the catalog should not be trusted
    /// without recovery.
    Error,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub severity: Severity,
    /// The asset this finding is about, if it's row-scoped rather than
    /// database-wide (e.g. a `PRAGMA quick_check` failure has no asset id).
    pub asset_id: Option<AssetId>,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct IntegrityReport {
    pub findings: Vec<Finding>,
}

impl IntegrityReport {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }
}

/// Quick integrity check, cheap enough to run on every open: `PRAGMA
/// quick_check` + `PRAGMA foreign_key_check`.
pub(crate) fn check_quick(conn: &Connection) -> Result<IntegrityReport> {
    let mut findings = pragma_string_findings(conn, "PRAGMA quick_check", "quick_check")?;
    findings.extend(foreign_key_findings(conn)?);
    Ok(IntegrityReport { findings })
}

/// Deep, on-demand integrity check: `PRAGMA integrity_check` plus app-level
/// row validation (JSON blobs parse, label/rating are valid). Returns a
/// structured report rather than pass/fail so a caller can point at exactly
/// which assets are affected.
pub(crate) fn check_deep(conn: &Connection) -> Result<IntegrityReport> {
    let mut findings = pragma_string_findings(conn, "PRAGMA integrity_check", "integrity_check")?;
    findings.extend(foreign_key_findings(conn)?);
    findings.extend(row_findings(conn)?);
    Ok(IntegrityReport { findings })
}

fn foreign_key_findings(conn: &Connection) -> Result<Vec<Finding>> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        let rowid: Option<i64> = row.get(1)?;
        out.push(Finding {
            severity: Severity::Error,
            asset_id: rowid,
            message: format!("foreign key violation in {table}"),
        });
    }
    Ok(out)
}

fn row_findings(conn: &Connection) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    let mut stmt = conn.prepare("SELECT id, metadata_json, label, rating FROM assets")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: AssetId = row.get(0)?;
        let metadata_json: String = row.get(1)?;
        let label: String = row.get(2)?;
        let rating: i64 = row.get(3)?;

        if serde_json::from_str::<ImageMetadata>(&metadata_json).is_err() {
            findings.push(Finding {
                severity: Severity::Error,
                asset_id: Some(id),
                message: "metadata_json failed to parse".to_string(),
            });
        }
        if ColorLabel::parse(&label).is_none() {
            findings.push(Finding {
                severity: Severity::Warning,
                asset_id: Some(id),
                message: format!("unrecognized label {label:?}"),
            });
        }
        if !(0..=5).contains(&rating) {
            findings.push(Finding {
                severity: Severity::Warning,
                asset_id: Some(id),
                message: format!("rating {rating} out of range 0..=5"),
            });
        }
    }

    let mut stmt = conn
        .prepare("SELECT asset_id, id, current_develop_json FROM develop_versions ORDER BY id")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let asset_id: AssetId = row.get(0)?;
        let version_id: i64 = row.get(1)?;
        let develop_json: String = row.get(2)?;
        if DevelopSettings::from_json(&develop_json).is_err() {
            findings.push(Finding {
                severity: Severity::Error,
                asset_id: Some(asset_id),
                message: format!("Develop version {version_id} current JSON failed to parse"),
            });
        }
    }

    let mut stmt = conn.prepare(
        r#"SELECT versions.asset_id, history.id, history.develop_json
           FROM develop_history history
           JOIN develop_versions versions ON versions.id = history.version_id
           ORDER BY history.id"#,
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let asset_id: AssetId = row.get(0)?;
        let history_id: i64 = row.get(1)?;
        let develop_json: String = row.get(2)?;
        if DevelopSettings::from_json(&develop_json).is_err() {
            findings.push(Finding {
                severity: Severity::Error,
                asset_id: Some(asset_id),
                message: format!("Develop History entry {history_id} JSON failed to parse"),
            });
        }
    }

    let mut stmt = conn.prepare(
        r#"SELECT versions.asset_id, snapshots.id, snapshots.develop_json
           FROM develop_snapshots snapshots
           JOIN develop_versions versions ON versions.id = snapshots.version_id
           ORDER BY snapshots.id"#,
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let asset_id: AssetId = row.get(0)?;
        let snapshot_id: i64 = row.get(1)?;
        let develop_json: String = row.get(2)?;
        if DevelopSettings::from_json(&develop_json).is_err() {
            findings.push(Finding {
                severity: Severity::Error,
                asset_id: Some(asset_id),
                message: format!("Develop snapshot {snapshot_id} JSON failed to parse"),
            });
        }
    }

    let mut stmt = conn.prepare(
        r#"SELECT assets.id
           FROM assets
           LEFT JOIN develop_versions versions
             ON versions.asset_id = assets.id AND versions.is_primary = 1
           GROUP BY assets.id HAVING COUNT(versions.id) != 1"#,
    )?;
    let missing_primary = stmt.query_map([], |row| row.get::<_, AssetId>(0))?;
    for asset_id in missing_primary {
        findings.push(Finding {
            severity: Severity::Error,
            asset_id: Some(asset_id?),
            message: "asset does not have exactly one Primary Develop version".to_string(),
        });
    }

    let mut stmt = conn.prepare(
        r#"SELECT assets.id
           FROM assets LEFT JOIN develop_version_sequences sequences
             ON sequences.asset_id = assets.id
           WHERE sequences.next_ordinal IS NULL OR sequences.next_ordinal < 2"#,
    )?;
    let invalid_sequences = stmt.query_map([], |row| row.get::<_, AssetId>(0))?;
    for asset_id in invalid_sequences {
        findings.push(Finding {
            severity: Severity::Error,
            asset_id: Some(asset_id?),
            message: "asset has no valid Develop version sequence".to_string(),
        });
    }

    // Every asset must have exactly one row in `asset_active_versions`, and it
    // must point at a version that (a) exists at all and (b) belongs to that
    // same asset. `ASSET_FROM`'s inner join silently drops an asset from every
    // query result if its mapping is missing or dangling — the worst-case
    // failure mode for this table, so it gets its own explicit check rather
    // than relying on `PRAGMA foreign_key_check` alone (which only fires when
    // `PRAGMA foreign_keys = ON`, and even then reports the violation, not the
    // "vanished from the Library" symptom a caller would actually see).
    let mut stmt = conn.prepare(
        r#"SELECT assets.id
           FROM assets LEFT JOIN asset_active_versions active
             ON active.asset_id = assets.id
           WHERE active.version_id IS NULL"#,
    )?;
    let missing_mapping = stmt.query_map([], |row| row.get::<_, AssetId>(0))?;
    for asset_id in missing_mapping {
        findings.push(Finding {
            severity: Severity::Error,
            asset_id: Some(asset_id?),
            message: "asset has no active Develop version mapping".to_string(),
        });
    }

    let mut stmt = conn.prepare(
        r#"SELECT active.asset_id
           FROM asset_active_versions active
           LEFT JOIN develop_versions v
             ON v.id = active.version_id AND v.asset_id = active.asset_id
           WHERE v.id IS NULL"#,
    )?;
    let dangling_mapping = stmt.query_map([], |row| row.get::<_, AssetId>(0))?;
    for asset_id in dangling_mapping {
        findings.push(Finding {
            severity: Severity::Error,
            asset_id: Some(asset_id?),
            message:
                "asset's active Develop version mapping points at a version that doesn't exist \
                 or belongs to a different asset"
                    .to_string(),
        });
    }

    Ok(findings)
}

/// Run a PRAGMA that reports one row per problem (`ok` when clean), turning
/// any non-`ok` row into a database-wide (no asset id) [`Finding`].
fn pragma_string_findings(conn: &Connection, sql: &str, label: &str) -> Result<Vec<Finding>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for msg in rows {
        let msg = msg?;
        if msg != "ok" {
            out.push(Finding {
                severity: Severity::Error,
                asset_id: None,
                message: format!("{label}: {msg}"),
            });
        }
    }
    Ok(out)
}
