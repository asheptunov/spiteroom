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
