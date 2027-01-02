use super::{
    append_history_and_commit, AssetId, Catalog, CatalogError, DevelopAction, DevelopHistoryEntry,
    DevelopHistoryId, DevelopSettings, DevelopVersionId, Result,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::PathBuf;

#[derive(Debug, PartialEq)]
pub struct DevelopPasteTarget {
    pub asset: AssetId,
    pub version: DevelopVersionId,
    pub path: PathBuf,
    pub content_hash: String,
    pub frame: u32,
    pub before: DevelopSettings,
    ordinal: i64,
    imported_at: String,
    version_created_at: String,
    head: Option<DevelopHistoryId>,
    raw_develop: String,
}

impl DevelopPasteTarget {
    fn read(conn: &Connection, asset: AssetId) -> Result<Self> {
        let (
            version,
            path,
            content_hash,
            frame,
            raw_develop,
            head,
            ordinal,
            imported_at,
            version_created_at,
        ) = conn
            .query_row(
                "SELECT v.id, a.path, a.content_hash, a.frame_index, v.current_develop_json,
                        (SELECT MAX(id) FROM develop_history WHERE version_id = v.id),
                        v.ordinal, a.imported_at, v.created_at
                 FROM assets a
                 JOIN asset_active_versions av ON av.asset_id = a.id
                 JOIN develop_versions v ON v.id = av.version_id AND v.asset_id = a.id
                 WHERE a.id = ?1 AND a.hidden = 0",
                params![asset],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get::<_, String>(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get::<_, String>(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )
            .optional()?
            .ok_or(CatalogError::DevelopPasteChanged)?;
        let before = DevelopSettings::from_json(&raw_develop)?;
        Ok(Self {
            asset,
            version,
            path: path.into(),
            content_hash,
            frame,
            before,
            ordinal,
            imported_at,
            version_created_at,
            head,
            raw_develop,
        })
    }
}

impl Catalog {
    /// Version and source identity captured before asynchronous preparation.
    pub fn develop_paste_target(&self, asset: AssetId) -> Result<DevelopPasteTarget> {
        DevelopPasteTarget::read(&self.conn, asset)
    }

    /// Apply a prepared multi-photo paste as a single database transaction.
    /// A relink, version switch, intervening edit, or missing asset cancels
    /// the whole batch, including edits to otherwise unchanged destinations.
    pub fn commit_prepared_develop_paste(
        &self,
        edits: &[(DevelopPasteTarget, DevelopSettings)],
    ) -> Result<Vec<(AssetId, DevelopHistoryEntry)>> {
        let tx = self.conn.unchecked_transaction()?;
        let mut applied = Vec::new();
        for (target, after) in edits {
            if DevelopPasteTarget::read(&tx, target.asset)? != *target {
                return Err(CatalogError::DevelopPasteChanged);
            }
            if target.before == *after {
                continue;
            }
            crate::compatibility::require_process(&tx, self.path(), after)?;
            let (action, label) = DevelopAction::Auto.describe(&target.before, after);
            let entry = append_history_and_commit(
                &tx,
                target.version,
                action,
                label,
                after.to_json()?,
                after.clone(),
                None,
            )?;
            applied.push((target.asset, entry));
        }
        tx.commit()?;
        Ok(applied)
    }
}
