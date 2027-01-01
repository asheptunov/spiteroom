//! Path ownership snapshot used inside the relink write transaction.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::model::{Asset, AssetId};
use crate::store::Catalog;

/// Which asset has each (file, frame). Two photos must never share one: they
/// would be deleted, and rated, as if they were the same.
pub(super) struct Owners(HashMap<(PathBuf, u32), AssetId>);

pub(super) fn owners(catalog: &Catalog) -> Result<Owners> {
    let mut stmt = catalog
        .conn
        .prepare("SELECT path, frame_index, id FROM assets")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            (PathBuf::from(r.get::<_, String>(0)?), r.get(1)?),
            r.get(2)?,
        ))
    })?;
    Ok(Owners(rows.collect::<std::result::Result<_, _>>()?))
}

impl Owners {
    pub(super) fn is_free(&self, path: &Path, asset: &Asset) -> bool {
        let owner = self.0.get(&(path.to_path_buf(), asset.frame_index));
        owner.is_none_or(|id| *id == asset.id)
    }

    pub(super) fn claim(&mut self, path: &Path, asset: &Asset) -> bool {
        let free = self.is_free(path, asset);
        if free {
            self.0
                .insert((path.to_path_buf(), asset.frame_index), asset.id);
        }
        free
    }
}
