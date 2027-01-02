//! Develop History without its contents.
//!
//! Each History row stores the photo's complete settings. With painted masks
//! that is hundreds of kilobytes a step, so reading every step froze the window
//! whenever a much-edited photo opened (#529). Lists use [`history_steps`], and
//! [`history_develop`] reads the one step somebody picks.

use rpe_core::DevelopSettings;
use rusqlite::{params, OptionalExtension};

use crate::{
    Catalog, CatalogError, DevelopHistoryEntry, DevelopHistoryId, DevelopVersionId, Result,
};

/// What a History list shows about one step.
///
/// `source_history_id` is left out on purpose. SQLite stores it after the
/// settings, so selecting it reads through all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryStep {
    pub id: DevelopHistoryId,
    pub created_at: String,
    pub action_key: String,
    pub label: String,
}

impl From<DevelopHistoryEntry> for HistoryStep {
    fn from(entry: DevelopHistoryEntry) -> Self {
        Self {
            id: entry.id,
            created_at: entry.created_at,
            action_key: entry.action_key,
            label: entry.label,
        }
    }
}

/// The steps of one Develop version, newest first.
pub fn history_steps(catalog: &Catalog, version_id: DevelopVersionId) -> Result<Vec<HistoryStep>> {
    catalog.ensure_version(version_id)?;
    let mut stmt = catalog.conn.prepare(
        "SELECT id, created_at, action_key, label
         FROM develop_history WHERE version_id = ?1 ORDER BY id DESC",
    )?;
    let rows = stmt.query_map(params![version_id], |row| {
        Ok(HistoryStep {
            id: row.get(0)?,
            created_at: row.get(1)?,
            action_key: row.get(2)?,
            label: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The settings saved by one step of `version_id`.
pub fn history_develop(
    catalog: &Catalog,
    version_id: DevelopVersionId,
    history_id: DevelopHistoryId,
) -> Result<DevelopSettings> {
    let json: String = catalog
        .conn
        .query_row(
            "SELECT develop_json FROM develop_history WHERE id = ?1 AND version_id = ?2",
            params![history_id, version_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(CatalogError::DevelopHistoryNotFound(history_id))?;
    Ok(DevelopSettings::from_json(&json)?)
}

/// Create an independently editable alternative directly from a History step.
/// The source version and its current state are untouched.
pub fn create_version_from_history(
    catalog: &Catalog,
    asset: crate::AssetId,
    version: DevelopVersionId,
    history: DevelopHistoryId,
) -> Result<crate::DevelopVersion> {
    let tx = catalog.conn.unchecked_transaction()?;
    let (name, label, json): (String, String, String) = tx
        .query_row(
            "SELECT v.name, h.label, h.develop_json FROM develop_history h
         JOIN develop_versions v ON v.id = h.version_id
         WHERE h.id = ?1 AND h.version_id = ?2 AND v.asset_id = ?3",
            params![history, version, asset],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or(CatalogError::DevelopHistoryNotFound(history))?;
    crate::compatibility::require_process(
        &tx,
        catalog.path(),
        &DevelopSettings::from_json(&json)?,
    )?;
    let result = crate::store::add_version(&tx, asset, None, &format!("{name}: {label}"), &json)?;
    tx.commit()?;
    Ok(result)
}

/// Rows suitable for a version picker, without loading their Develop recipes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedVersion {
    pub id: DevelopVersionId,
    pub name: String,
    pub is_primary: bool,
}

/// Rows suitable for a snapshot picker, without loading their Develop recipes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedSnapshot {
    pub id: crate::DevelopSnapshotId,
    pub name: String,
}

pub fn version_names(catalog: &Catalog, asset: crate::AssetId) -> Result<Vec<NamedVersion>> {
    let mut stmt = catalog.conn.prepare(
        "SELECT id, name, is_primary FROM develop_versions WHERE asset_id = ?1
         ORDER BY is_primary DESC, ordinal",
    )?;
    let rows = stmt.query_map(params![asset], |row| {
        Ok(NamedVersion {
            id: row.get(0)?,
            name: row.get(1)?,
            is_primary: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn snapshot_names(catalog: &Catalog, version: DevelopVersionId) -> Result<Vec<NamedSnapshot>> {
    catalog.ensure_version(version)?;
    let mut stmt = catalog
        .conn
        .prepare("SELECT id, name FROM develop_snapshots WHERE version_id = ?1 ORDER BY id DESC")?;
    let rows = stmt.query_map(params![version], |row| {
        Ok(NamedSnapshot {
            id: row.get(0)?,
            name: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn version_reference(
    catalog: &Catalog,
    asset: crate::AssetId,
    version: DevelopVersionId,
) -> Result<(String, DevelopSettings)> {
    let (name, json): (String, String) = catalog.conn.query_row(
        "SELECT name, current_develop_json FROM develop_versions WHERE id = ?1 AND asset_id = ?2",
        params![version, asset], |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?.ok_or(CatalogError::DevelopVersionNotFound(version))?;
    Ok((name, DevelopSettings::from_json(&json)?))
}

pub fn snapshot_reference(
    catalog: &Catalog,
    version: DevelopVersionId,
    snapshot: crate::DevelopSnapshotId,
) -> Result<(String, DevelopSettings)> {
    let (name, json): (String, String) = catalog
        .conn
        .query_row(
            "SELECT name, develop_json FROM develop_snapshots WHERE id = ?1 AND version_id = ?2",
            params![snapshot, version],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(CatalogError::DevelopSnapshotNotFound(snapshot))?;
    Ok((name, DevelopSettings::from_json(&json)?))
}
