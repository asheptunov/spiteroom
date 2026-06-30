//! SQLite-backed persistence for the catalog. Originals are never modified; this
//! store holds pointers to them plus cached metadata, non-destructive develop
//! settings, and cull state.

use std::path::{Path, PathBuf};

use rpe_core::{DevelopSettings, ImageMetadata};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::Result;
use crate::model::{Asset, AssetId, ColorLabel, CullState, Flag};

/// The data needed to catalogue a newly discovered file.
#[derive(Debug, Clone)]
pub struct NewAsset {
    pub path: PathBuf,
    pub filename: String,
    pub content_hash: String,
    pub file_size: u64,
    pub captured_at: Option<String>,
    pub metadata: ImageMetadata,
    pub develop: DevelopSettings,
}

/// A catalog database.
pub struct Catalog {
    conn: Connection,
}

impl Catalog {
    /// Open (creating if needed) a catalog at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path)?;
        let cat = Catalog { conn };
        cat.init_schema()?;
        Ok(cat)
    }

    /// In-memory catalog (used by tests).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let cat = Catalog { conn };
        cat.init_schema()?;
        Ok(cat)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS assets (
                id            INTEGER PRIMARY KEY,
                path          TEXT NOT NULL UNIQUE,
                filename      TEXT NOT NULL,
                content_hash  TEXT NOT NULL,
                file_size     INTEGER NOT NULL,
                imported_at   TEXT NOT NULL,
                captured_at   TEXT,
                metadata_json TEXT NOT NULL,
                develop_json  TEXT NOT NULL,
                rating        INTEGER NOT NULL DEFAULT 0,
                flag          INTEGER NOT NULL DEFAULT 0,
                label         TEXT NOT NULL DEFAULT 'none',
                notes         TEXT,
                missing       INTEGER NOT NULL DEFAULT 0
            );

            CREATE INDEX IF NOT EXISTS idx_assets_hash     ON assets(content_hash);
            CREATE INDEX IF NOT EXISTS idx_assets_captured ON assets(captured_at);
            CREATE INDEX IF NOT EXISTS idx_assets_rating   ON assets(rating);

            CREATE TABLE IF NOT EXISTS tags (
                id   INTEGER PRIMARY KEY,
                name TEXT NOT NULL UNIQUE
            );

            CREATE TABLE IF NOT EXISTS asset_tags (
                asset_id INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
                tag_id   INTEGER NOT NULL REFERENCES tags(id)   ON DELETE CASCADE,
                PRIMARY KEY (asset_id, tag_id)
            );
            "#,
        )?;
        Ok(())
    }

    /// Number of catalogued assets.
    pub fn count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM assets", [], |r| r.get(0))?;
        Ok(n as u64)
    }

    /// Insert a new asset, returning its id. Caller should check for duplicates
    /// first via [`Catalog::find_by_path`] / [`Catalog::find_by_hash`].
    pub fn insert_asset(&self, a: &NewAsset) -> Result<AssetId> {
        let metadata_json = serde_json::to_string(&a.metadata)?;
        let develop_json = a.develop.to_json()?;
        let imported_at = chrono::Local::now().to_rfc3339();
        self.conn.execute(
            r#"INSERT INTO assets
               (path, filename, content_hash, file_size, imported_at, captured_at,
                metadata_json, develop_json)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"#,
            params![
                a.path.to_string_lossy(),
                a.filename,
                a.content_hash,
                a.file_size as i64,
                imported_at,
                a.captured_at,
                metadata_json,
                develop_json,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn find_by_path(&self, path: impl AsRef<Path>) -> Result<Option<Asset>> {
        let path = path.as_ref().to_string_lossy().to_string();
        let asset = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM assets WHERE path = ?1"),
                params![path],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    pub fn find_by_hash(&self, hash: &str) -> Result<Option<Asset>> {
        let asset = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM assets WHERE content_hash = ?1"),
                params![hash],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    pub fn get(&self, id: AssetId) -> Result<Option<Asset>> {
        let asset = self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM assets WHERE id = ?1"),
                params![id],
                |r| self.row_to_asset(r),
            )
            .optional()?;
        self.attach_tags(asset)
    }

    /// All assets, capture-time ascending (nulls last), then filename.
    pub fn all_assets(&self) -> Result<Vec<Asset>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLS} FROM assets ORDER BY captured_at IS NULL, captured_at, filename"
        ))?;
        let rows = stmt.query_map([], |r| self.row_to_asset(r))?;
        let mut out = Vec::new();
        for a in rows {
            out.push(a?);
        }
        for a in &mut out {
            a.cull.tags = self.tags_for(a.id)?;
        }
        Ok(out)
    }

    // ---- mutations -------------------------------------------------------

    pub fn update_develop(&self, id: AssetId, settings: &DevelopSettings) -> Result<()> {
        let json = settings.to_json()?;
        self.exec_update(id, "develop_json = ?2", params![id, json])
    }

    pub fn set_rating(&self, id: AssetId, rating: u8) -> Result<()> {
        let rating = rating.min(5) as i64;
        self.exec_update(id, "rating = ?2", params![id, rating])
    }

    pub fn set_flag(&self, id: AssetId, flag: Flag) -> Result<()> {
        self.exec_update(id, "flag = ?2", params![id, flag.as_i64()])
    }

    pub fn set_label(&self, id: AssetId, label: ColorLabel) -> Result<()> {
        self.exec_update(id, "label = ?2", params![id, label.as_str()])
    }

    pub fn set_notes(&self, id: AssetId, notes: Option<&str>) -> Result<()> {
        self.exec_update(id, "notes = ?2", params![id, notes])
    }

    pub fn set_missing(&self, id: AssetId, missing: bool) -> Result<()> {
        self.exec_update(id, "missing = ?2", params![id, missing as i64])
    }

    /// Re-point an asset to a new original location and clear its `missing`
    /// flag. Used by [`crate::rescan::relink`] once a moved/renamed file is
    /// matched by content hash; `filename` is refreshed from the new path. The
    /// content hash is unchanged (same bytes), so this stays non-destructive.
    pub fn relink_path(&self, id: AssetId, new_path: &Path) -> Result<()> {
        let filename = new_path
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        self.exec_update(
            id,
            "path = ?2, filename = ?3, missing = 0",
            params![id, new_path.to_string_lossy(), filename],
        )
    }

    fn exec_update(&self, id: AssetId, set_clause: &str, p: impl rusqlite::Params) -> Result<()> {
        let n = self
            .conn
            .execute(&format!("UPDATE assets SET {set_clause} WHERE id = ?1"), p)?;
        if n == 0 {
            return Err(crate::error::CatalogError::AssetNotFound(id));
        }
        Ok(())
    }

    // ---- tags ------------------------------------------------------------

    pub fn add_tag(&self, id: AssetId, tag: &str) -> Result<()> {
        let tag = tag.trim();
        if tag.is_empty() {
            return Ok(());
        }
        self.conn
            .execute("INSERT OR IGNORE INTO tags(name) VALUES (?1)", params![tag])?;
        let tag_id: i64 =
            self.conn
                .query_row("SELECT id FROM tags WHERE name = ?1", params![tag], |r| {
                    r.get(0)
                })?;
        self.conn.execute(
            "INSERT OR IGNORE INTO asset_tags(asset_id, tag_id) VALUES (?1, ?2)",
            params![id, tag_id],
        )?;
        Ok(())
    }

    pub fn remove_tag(&self, id: AssetId, tag: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM asset_tags WHERE asset_id = ?1 AND tag_id =
                (SELECT id FROM tags WHERE name = ?2)",
            params![id, tag.trim()],
        )?;
        Ok(())
    }

    pub fn tags_for(&self, id: AssetId) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.name FROM tags t
             JOIN asset_tags at ON at.tag_id = t.id
             WHERE at.asset_id = ?1 ORDER BY t.name",
        )?;
        let rows = stmt.query_map(params![id], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    // ---- row mapping -----------------------------------------------------

    fn attach_tags(&self, mut asset: Option<Asset>) -> Result<Option<Asset>> {
        if let Some(a) = asset.as_mut() {
            a.cull.tags = self.tags_for(a.id)?;
        }
        Ok(asset)
    }

    /// Map a row (selected with [`COLS`]) into an [`Asset`]. Tags are not loaded
    /// here — callers attach them separately.
    fn row_to_asset(&self, r: &Row) -> rusqlite::Result<Asset> {
        let metadata_json: String = r.get("metadata_json")?;
        let develop_json: String = r.get("develop_json")?;
        let label_str: String = r.get("label")?;
        let path_str: String = r.get("path")?;

        let metadata: ImageMetadata =
            serde_json::from_str(&metadata_json).map_err(|e| from_serde("metadata_json", e))?;
        let develop =
            DevelopSettings::from_json(&develop_json).map_err(|e| from_serde("develop_json", e))?;

        Ok(Asset {
            id: r.get("id")?,
            path: PathBuf::from(path_str),
            filename: r.get("filename")?,
            content_hash: r.get("content_hash")?,
            file_size: r.get::<_, i64>("file_size")? as u64,
            imported_at: r.get("imported_at")?,
            captured_at: r.get("captured_at")?,
            metadata,
            develop,
            cull: CullState {
                rating: r.get::<_, i64>("rating")?.clamp(0, 5) as u8,
                flag: Flag::from_i64(r.get("flag")?),
                label: ColorLabel::parse(&label_str).unwrap_or(ColorLabel::None),
                tags: Vec::new(),
                notes: r.get("notes")?,
            },
            missing: r.get::<_, i64>("missing")? != 0,
        })
    }
}

/// Column list shared by all asset SELECTs so [`Catalog::row_to_asset`] can use
/// names consistently.
const COLS: &str = "id, path, filename, content_hash, file_size, imported_at, \
                    captured_at, metadata_json, develop_json, rating, flag, label, \
                    notes, missing";

fn from_serde(field: &str, e: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{field}: {e}"),
        )),
    )
}
