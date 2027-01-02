//! Lightweight catalog paths for Library folder and import browsing.
use std::path::PathBuf;

use crate::{AssetId, Catalog, FolderNode, ImportId, Result};

#[derive(Debug, Clone)]
pub struct LibraryLocation {
    pub id: AssetId,
    pub path: PathBuf,
    pub import_id: Option<ImportId>,
    pub hidden: bool,
    pub missing: bool,
}

impl Catalog {
    /// Includes hidden photos so the same paths can be used to restore folders.
    /// This projection does not read metadata, Develop recipes or masks.
    pub fn library_locations(&self) -> Result<Vec<LibraryLocation>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id,path,import_id,hidden,missing FROM assets")?;
        let rows = stmt.query_map([], |row| {
            Ok(LibraryLocation {
                id: row.get(0)?,
                path: PathBuf::from(row.get::<_, String>(1)?),
                import_id: row.get(2)?,
                hidden: row.get(3)?,
                missing: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// The same folder tree and recursive counts used by the desktop Library.
pub fn library_folder_tree(locations: &[LibraryLocation], hidden: bool) -> Vec<FolderNode> {
    crate::query::folder_tree_paths(
        locations
            .iter()
            .filter(|row| row.hidden == hidden)
            .map(|row| (row.path.as_path(), row.missing)),
    )
}
