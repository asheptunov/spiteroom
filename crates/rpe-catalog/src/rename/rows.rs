//! Which catalog rows use which file.
use super::{
    journal::Row,
    locate::is_listed,
    problem::{name, Problem},
    settle::{beside, may_alias},
};
use crate::{
    file_ops::{folded, same_file},
    AssetId, Catalog,
};
use std::{collections::HashMap, ffi::OsStr, path::Path};

struct Entry {
    asset: AssetId,
    path: String,
    hash: String,
}

pub(super) struct Rows {
    entries: Vec<Entry>,
    by_path: HashMap<String, Vec<usize>>,
    /// Ignoring case, for conflicts on filesystems that do.
    by_folded: HashMap<String, Vec<usize>>,
    by_folder: HashMap<String, Vec<usize>>,
}

fn folder_key(path: &str) -> String {
    let parent = Path::new(path).parent().unwrap_or(Path::new(""));
    folded(parent.as_os_str())
}

impl Rows {
    pub fn load(catalog: &Catalog) -> Result<Self, Problem> {
        let mut statement = catalog
            .conn
            .prepare("SELECT id, path, content_hash FROM assets ORDER BY id")?;
        let entries = statement
            .query_map([], |r| {
                Ok(Entry {
                    asset: r.get(0)?,
                    path: r.get(1)?,
                    hash: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut rows = Self {
            by_path: HashMap::new(),
            by_folded: HashMap::new(),
            by_folder: HashMap::new(),
            entries: Vec::new(),
        };
        for (i, entry) in entries.iter().enumerate() {
            let path = entry.path.clone();
            rows.by_folded
                .entry(folded(OsStr::new(&path)))
                .or_default()
                .push(i);
            rows.by_folder.entry(folder_key(&path)).or_default().push(i);
            rows.by_path.entry(path).or_default().push(i);
        }
        rows.entries = entries;
        Ok(rows)
    }

    pub fn at(&self, path: &Path) -> &[usize] {
        let path = path.to_string_lossy();
        self.by_path
            .get(path.as_ref())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Assets whose path is `path`, ignoring case.
    pub fn owners(&self, path: &str) -> impl Iterator<Item = AssetId> + '_ {
        self.by_folded
            .get(&folded(OsStr::new(path)))
            .into_iter()
            .flatten()
            .map(|&i| self.entries[i].asset)
    }

    /// Every row that uses the file at `stored`, with its path after the rename.
    /// This includes rows that spell the path differently.
    pub fn renamed(&self, stored: &Path, file: &Path, new_name: &str) -> Vec<(Row, String)> {
        let spelled = stored.to_string_lossy();
        let others = self
            .by_folder
            .get(&folder_key(&spelled))
            .into_iter()
            .flatten()
            .copied()
            .filter(|&i| {
                let path = Path::new(&self.entries[i].path);
                self.entries[i].path != spelled && may_alias(path, stored) && {
                    // A listed name is a file of its own, even as a hard link.
                    let same = file.with_file_name(name(path));
                    name(path) == name(stored)
                        || !is_listed(&same) && same_file(&same, file).unwrap_or(false)
                }
            });
        self.at(stored)
            .iter()
            .copied()
            .chain(others)
            .map(|i| {
                let entry = &self.entries[i];
                let row = Row {
                    asset: entry.asset,
                    from: entry.path.clone(),
                    to: beside(&entry.path, new_name),
                };
                (row, entry.hash.clone())
            })
            .collect()
    }
}
