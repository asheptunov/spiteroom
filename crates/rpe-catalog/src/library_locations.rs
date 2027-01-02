//! Lightweight catalog paths for Library folder and import browsing.
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::{Asset, AssetId, Catalog, FolderFilter, ImportId, Result};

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
    folder_tree_paths(
        locations
            .iter()
            .filter(|row| row.hidden == hidden)
            .map(|row| (row.path.as_path(), row.missing)),
    )
}

/// One row in the Library folder sidebar. Rows are sorted so parents appear
/// before descendants; `total_assets` is recursive so clicking a parent shows
/// all photos below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderNode {
    /// `None` is the explicit "(unknown folder)" bucket.
    pub path: Option<PathBuf>,
    pub label: String,
    pub depth: usize,
    pub direct_assets: usize,
    pub total_assets: usize,
    pub missing_assets: usize,
}

impl FolderNode {
    pub fn filter(&self) -> FolderFilter {
        match &self.path {
            Some(path) => FolderFilter::Known(path.clone()),
            None => FolderFilter::Unknown,
        }
    }

    /// A known folder with any missing original below it. Unknown folders are
    /// distinct from known-but-missing folders and never count as missing here.
    pub fn contains_missing(&self) -> bool {
        self.path.is_some() && self.missing_assets > 0
    }
}

/// Build a nested folder summary from asset paths. The catalog stores original
/// file paths, not mutable folder records, so folder organization is derived
/// from each asset's parent path and can be rebuilt cheaply for views.
pub fn folder_tree(assets: &[Asset]) -> Vec<FolderNode> {
    folder_tree_paths(
        assets
            .iter()
            .map(|asset| (asset.path.as_path(), asset.missing)),
    )
}

pub(crate) fn folder_tree_paths<'a>(
    paths: impl IntoIterator<Item = (&'a Path, bool)>,
) -> Vec<FolderNode> {
    #[derive(Default)]
    struct Counts {
        direct: usize,
        total: usize,
        missing: usize,
    }

    // Count per folder as spelled first. Views call this every frame, and
    // walking and comparing paths for each photo took 60 ms for 10,000 (#529).
    let mut unknown = Counts::default();
    let mut folders: Vec<(&Path, Counts)> = Vec::new();
    let mut seen: HashMap<&OsStr, usize> = HashMap::new();
    for (path, missing) in paths {
        let counts = match photo_folder(path) {
            None => &mut unknown,
            Some(folder) => {
                let index = *seen.entry(folder.as_os_str()).or_insert(folders.len());
                if index == folders.len() {
                    folders.push((folder, Counts::default()));
                }
                &mut folders[index].1
            }
        };
        counts.direct += 1;
        counts.total += 1;
        counts.missing += usize::from(missing);
    }

    let mut by_folder: BTreeMap<PathBuf, Counts> = BTreeMap::new();
    for (folder, own) in folders {
        by_folder.entry(folder.to_path_buf()).or_default().direct += own.direct;
        for ancestor in folder_ancestors(folder) {
            let counts = by_folder.entry(ancestor).or_default();
            counts.total += own.total;
            counts.missing += own.missing;
        }
    }

    let mut out: Vec<FolderNode> = by_folder
        .into_iter()
        .map(|(path, counts)| FolderNode {
            label: folder_label(&path),
            depth: folder_depth(&path),
            path: Some(path),
            direct_assets: counts.direct,
            total_assets: counts.total,
            missing_assets: counts.missing,
        })
        .collect();
    out.sort_by(|a, b| {
        a.path
            .as_ref()
            .map(|p| p.to_string_lossy().to_lowercase())
            .cmp(&b.path.as_ref().map(|p| p.to_string_lossy().to_lowercase()))
    });

    if unknown.total > 0 {
        out.push(FolderNode {
            path: None,
            label: "(unknown folder)".into(),
            depth: 0,
            direct_assets: unknown.direct,
            total_assets: unknown.total,
            missing_assets: unknown.missing,
        });
    }
    out
}

pub(crate) fn asset_folder(asset: &Asset) -> Option<&Path> {
    photo_folder(&asset.path)
}

pub(crate) fn photo_folder(path: &Path) -> Option<&Path> {
    path.parent().filter(|p| !p.as_os_str().is_empty())
}

fn folder_ancestors(folder: &Path) -> Vec<PathBuf> {
    let mut ancestors = Vec::new();
    let mut current = Some(folder);
    while let Some(path) = current {
        if has_named_component(path) {
            ancestors.push(path.to_path_buf());
        }
        current = path.parent().filter(|p| !p.as_os_str().is_empty());
    }
    ancestors
}

fn has_named_component(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::Normal(_)))
}

fn folder_label(path: &Path) -> String {
    path.file_name()
        .map(|f| f.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn folder_depth(path: &Path) -> usize {
    path.components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count()
        .saturating_sub(1)
}
