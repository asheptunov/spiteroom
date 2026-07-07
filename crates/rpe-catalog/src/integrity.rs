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
    let mut stmt =
        conn.prepare("SELECT id, metadata_json, develop_json, label, rating FROM assets")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: AssetId = row.get(0)?;
        let metadata_json: String = row.get(1)?;
        let develop_json: String = row.get(2)?;
        let label: String = row.get(3)?;
        let rating: i64 = row.get(4)?;

        if serde_json::from_str::<ImageMetadata>(&metadata_json).is_err() {
            findings.push(Finding {
                severity: Severity::Error,
                asset_id: Some(id),
                message: "metadata_json failed to parse".to_string(),
            });
        }
        if DevelopSettings::from_json(&develop_json).is_err() {
            findings.push(Finding {
                severity: Severity::Error,
                asset_id: Some(id),
                message: "develop_json failed to parse".to_string(),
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
