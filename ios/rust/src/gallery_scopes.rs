//! Scope identities come from the shared catalog, never from Files bookmarks.
use std::collections::{HashMap, HashSet};

use rpe_catalog::{
    collections::{self, Collections},
    library_folder_tree, AssetId, Catalog, FolderFilter, FolderNode, ImportFilter, ImportInfo,
    LibraryLocation, PhotoSummary, Result,
};

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    #[default]
    All,
    Folder(FolderFilter),
    Import(ImportFilter),
    Album(i64),
}

#[derive(Default)]
pub(super) struct ScopeIndex {
    pub folders: Vec<FolderNode>,
    pub hidden_folders: Vec<FolderNode>,
    pub imports: Vec<ImportInfo>,
    pub albums: Collections,
    rows: Vec<LibraryLocation>,
    visible: HashSet<AssetId>,
    untracked: usize,
    album_counts: HashMap<i64, usize>,
    folder_labels: HashMap<std::path::PathBuf, String>,
}

impl ScopeIndex {
    pub fn load(catalog: &Catalog) -> Result<Self> {
        let rows = catalog.library_locations()?;
        let mut imports = catalog.list_imports()?;
        let visible: HashSet<_> = rows
            .iter()
            .filter(|row| !row.hidden)
            .map(|row| row.id)
            .collect();
        let mut counts = HashMap::new();
        for row in rows.iter().filter(|row| !row.hidden) {
            *counts.entry(row.import_id).or_insert(0) += 1;
        }
        imports.retain_mut(|entry| {
            entry.asset_count = counts.get(&Some(entry.id)).copied().unwrap_or(0);
            entry.asset_count > 0
        });
        let folders = library_folder_tree(&rows, false);
        let hidden_folders = library_folder_tree(&rows, true);
        let albums = collections::list(catalog)?;
        let album_counts = albums
            .groups
            .iter()
            .map(|(&id, (_, members))| {
                (id, members.iter().filter(|id| visible.contains(id)).count())
            })
            .collect();
        let folder_labels = folder_labels(&folders, &hidden_folders);
        Ok(Self {
            folders,
            hidden_folders,
            imports,
            albums,
            album_counts,
            folder_labels,
            rows,
            visible,
            untracked: counts.get(&None).copied().unwrap_or(0) as usize,
        })
    }

    pub fn count_untracked(&self) -> usize {
        self.untracked
    }

    pub fn ids(&self, scope: &Scope, hidden: bool) -> HashSet<AssetId> {
        self.rows
            .iter()
            .filter(|row| row.hidden == hidden)
            .filter(|row| match scope {
                Scope::All => true,
                Scope::Folder(folder) => folder.matches_path(&row.path),
                Scope::Import(ImportFilter::Known(id)) => row.import_id == Some(*id),
                Scope::Import(ImportFilter::Untracked) => row.import_id.is_none(),
                Scope::Album(id) => self
                    .albums
                    .groups
                    .get(id)
                    .is_some_and(|(_, members)| members.contains(&row.id)),
            })
            .map(|row| row.id)
            .collect()
    }

    pub fn filter(&self, scope: &Scope, photos: &mut Vec<PhotoSummary>) -> usize {
        if *scope == Scope::All {
            return self.visible.len();
        }
        let ids = self.ids(scope, false);
        photos.retain(|photo| ids.contains(&photo.id));
        ids.len()
    }

    pub fn is_album(&self, id: i64) -> bool {
        self.albums.groups.contains_key(&id) && !self.albums.shoots.contains(&id)
    }

    pub fn has_writable_album(&self) -> bool {
        self.albums.groups.keys().any(|id| self.is_album(*id))
    }

    pub fn album_count(&self, id: i64) -> usize {
        self.album_counts.get(&id).copied().unwrap_or(0)
    }

    pub fn folder_count(&self, folder: &FolderFilter, hidden: bool) -> usize {
        let nodes = if hidden {
            &self.hidden_folders
        } else {
            &self.folders
        };
        nodes
            .iter()
            .find(|node| &node.filter() == folder)
            .map_or(0, |node| node.total_assets)
    }

    pub fn folder_label(&self, node: &FolderNode) -> &str {
        node.path
            .as_ref()
            .and_then(|path| self.folder_labels.get(path))
            .map(String::as_str)
            .unwrap_or("Unknown folder")
    }

    pub fn album_names(&self) -> Vec<(i64, &str)> {
        let mut albums: Vec<_> = self
            .albums
            .groups
            .iter()
            .map(|(&id, (name, _))| (id, name.as_str()))
            .collect();
        albums.sort_by_cached_key(|(_, name)| name.to_lowercase());
        albums
    }

    pub fn label(&self, scope: &Scope) -> String {
        match scope {
            Scope::All => "All photos".into(),
            Scope::Folder(FolderFilter::Known(path)) => self
                .folder_labels
                .get(path)
                .cloned()
                .unwrap_or_else(|| path.display().to_string()),
            Scope::Folder(FolderFilter::Unknown) => "Unknown folder".into(),
            Scope::Import(filter) => {
                let key = match filter {
                    ImportFilter::Known(id) => format!("Known({id})"),
                    ImportFilter::Untracked => "Untracked".into(),
                };
                self.albums
                    .aliases
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| match filter {
                        ImportFilter::Known(id) => self
                            .imports
                            .iter()
                            .find(|entry| entry.id == *id)
                            .map(|entry| {
                                format!(
                                    "Import {}",
                                    entry
                                        .started_at
                                        .replace('T', " ")
                                        .chars()
                                        .take(16)
                                        .collect::<String>()
                                )
                            })
                            .unwrap_or_else(|| format!("Import {id}")),
                        ImportFilter::Untracked => "Untracked photos".into(),
                    })
            }
            Scope::Album(id) => self
                .albums
                .groups
                .get(id)
                .map(|(name, _)| name.clone())
                .unwrap_or_else(|| "Album".into()),
        }
    }
}

fn folder_labels(
    visible: &[FolderNode],
    hidden: &[FolderNode],
) -> HashMap<std::path::PathBuf, String> {
    let paths: HashSet<_> = visible
        .iter()
        .chain(hidden)
        .filter_map(|node| node.path.as_ref())
        .collect();
    let short = |path: &std::path::Path| {
        let mut suffix = path.components().rev().take(2).collect::<Vec<_>>();
        suffix.reverse();
        suffix
            .into_iter()
            .collect::<std::path::PathBuf>()
            .display()
            .to_string()
    };
    let mut counts = HashMap::new();
    for path in &paths {
        *counts.entry(short(path)).or_insert(0) += 1;
    }
    paths
        .into_iter()
        .map(|path| {
            let label = short(path);
            (
                path.clone(),
                if counts[&label] > 1 {
                    path.display().to_string()
                } else {
                    label
                },
            )
        })
        .collect()
}
