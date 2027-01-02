//! The small row a virtualized photo browser needs before opening a full
//! asset. In particular, listing photos does not load their raster masks.
use crate::store::DEFAULT_ASSET_ORDER;
use crate::{Asset, AssetId, Catalog, ColorLabel, Flag, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoSummary {
    pub id: AssetId,
    pub filename: String,
    pub frame_index: u32,
    pub content_hash: String,
    pub rating: u8,
    pub flag: Flag,
    pub label: ColorLabel,
}

impl PhotoSummary {
    pub fn display_name(&self) -> String {
        crate::model::display_name(&self.filename, self.frame_index)
    }
}

impl From<&Asset> for PhotoSummary {
    fn from(asset: &Asset) -> Self {
        Self {
            id: asset.id,
            filename: asset.filename.clone(),
            frame_index: asset.frame_index,
            content_hash: asset.content_hash.clone(),
            rating: asset.cull.rating,
            flag: asset.cull.flag,
            label: asset.cull.label,
        }
    }
}

impl Catalog {
    /// The same visible photos and ordering as [`Self::all_assets`], without
    /// reading or decoding develop recipes or cached metadata.
    pub fn photo_summaries(&self) -> Result<Vec<PhotoSummary>> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT id, filename, frame_index, content_hash, rating, flag, label
             FROM assets WHERE hidden = 0 ORDER BY {DEFAULT_ASSET_ORDER}",
        ))?;
        let rows = statement.query_map([], |row| {
            Ok(PhotoSummary {
                id: row.get(0)?,
                filename: row.get(1)?,
                frame_index: row.get::<_, i64>(2)? as u32,
                content_hash: row.get(3)?,
                rating: row.get::<_, i64>(4)?.clamp(0, 5) as u8,
                flag: Flag::from_i64(row.get(5)?),
                label: ColorLabel::parse(&row.get::<_, String>(6)?).unwrap_or(ColorLabel::None),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
