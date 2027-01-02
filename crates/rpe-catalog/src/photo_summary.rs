//! The small row a virtualized photo browser needs before opening a full
//! asset. In particular, listing photos does not load their raster masks.
use crate::store::{build_where, pushable_order};
use crate::{Asset, AssetId, Catalog, ColorLabel, Flag, Result};
use crate::{QuerySpec, SortKey, SortOrder};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoSummary {
    pub id: AssetId,
    pub filename: String,
    pub frame_index: u32,
    pub content_hash: String,
    pub captured_at: Option<String>,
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
            captured_at: asset.captured_at.clone(),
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
        self.query_photo_summaries(&QuerySpec::default())
    }

    /// Total number of photos available in the library view.
    pub fn visible_photo_count(&self) -> Result<usize> {
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM assets WHERE hidden = 0", [], |row| {
                    row.get(0)
                })?;
        Ok(count as usize)
    }

    /// Query the lightweight photo rows using the same criteria and order as
    /// `query`. Columnar queries never deserialize Develop settings.
    pub fn query_photo_summaries(&self, spec: &QuerySpec) -> Result<Vec<PhotoSummary>> {
        // The remaining sort keys are supported by the projected columns or
        // metadata JSON, without materializing a Develop recipe.
        let filename_sort = matches!(spec.sort, Some((SortKey::Filename, _)));
        let order = pushable_order(spec.sort).unwrap_or_else(|| match spec.sort {
            Some((SortKey::Iso, SortOrder::Asc)) => "json_extract(metadata_json, '$.iso') ASC, filename ASC",
            Some((SortKey::Iso, SortOrder::Desc)) => "json_extract(metadata_json, '$.iso') DESC, filename DESC",
            Some((SortKey::FocalLength, SortOrder::Asc)) => "json_extract(metadata_json, '$.focal_length') IS NULL, json_extract(metadata_json, '$.focal_length') ASC, filename ASC",
            Some((SortKey::FocalLength, SortOrder::Desc)) => "json_extract(metadata_json, '$.focal_length') IS NOT NULL, json_extract(metadata_json, '$.focal_length') DESC, filename DESC",
            _ => "id",
        });
        if spec.filter.folder.is_some() || spec.filter.edited.is_some() {
            return self.full_photo_summaries(spec);
        }
        let (criteria, params) = build_where(&spec.filter);
        let mut sql = String::from("SELECT id, filename, frame_index, content_hash, rating, flag, label, captured_at FROM assets WHERE hidden = 0");
        if !criteria.is_empty() {
            sql.push_str(" AND ");
            sql.push_str(&criteria);
        }
        sql.push_str(" ORDER BY ");
        sql.push_str(order);
        sql.push_str(", id");
        if let Some(page) = spec.page.filter(|_| !filename_sort) {
            sql.push_str(&format!(" LIMIT {} OFFSET {}", page.limit, page.offset));
        }
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(rusqlite::params_from_iter(params.iter()), |row| {
            Ok(PhotoSummary {
                id: row.get(0)?,
                filename: row.get(1)?,
                frame_index: row.get::<_, i64>(2)? as u32,
                content_hash: row.get(3)?,
                captured_at: row.get(7)?,
                rating: row.get::<_, i64>(4)?.clamp(0, 5) as u8,
                flag: Flag::from_i64(row.get(5)?),
                label: ColorLabel::parse(&row.get::<_, String>(6)?).unwrap_or(ColorLabel::None),
            })
        })?;
        let mut photos = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if let Some((SortKey::Filename, direction)) = spec.sort {
            photos.sort_by_cached_key(|photo| {
                let name = (photo.filename.to_lowercase(), photo.filename.clone());
                match direction {
                    SortOrder::Asc => (Some(name), None),
                    SortOrder::Desc => (None, Some(std::cmp::Reverse(name))),
                }
            });
            if let Some(page) = spec.page {
                return Ok(photos
                    .into_iter()
                    .skip(page.offset)
                    .take(page.limit)
                    .collect());
            }
        }
        Ok(photos)
    }

    fn full_photo_summaries(&self, spec: &QuerySpec) -> Result<Vec<PhotoSummary>> {
        let mut unpaged = spec.clone();
        unpaged.page = None;
        let assets = self.query(&unpaged)?;
        let photos = assets
            .iter()
            .filter(|asset| !asset.hidden)
            .map(PhotoSummary::from);
        Ok(match spec.page {
            Some(page) => photos.skip(page.offset).take(page.limit).collect(),
            None => photos.collect(),
        })
    }
}
