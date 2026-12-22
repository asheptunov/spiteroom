//! The durable record of a rename in progress.
use super::problem::{self, Problem};
use crate::{
    file_ops::{self, FileIdentity, OnCollision, PendingFile, Publication},
    AssetId, Catalog,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Row {
    pub asset: AssetId,
    /// Paths exactly as the catalog stores them.
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct File {
    /// Absolute, so that recovery does not depend on the current folder.
    pub from: PathBuf,
    pub to: PathBuf,
    /// Used only while files swap names.
    pub aside: PathBuf,
    pub identity: FileIdentity,
    /// Empty for a sidecar.
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    version: u32,
    pub files: Vec<File>,
}

impl Record {
    pub fn new(files: Vec<File>) -> Self {
        Self {
            version: VERSION,
            files,
        }
    }

    /// Old and new paths, the photos first.
    pub fn renames(&self) -> Vec<(PathBuf, PathBuf)> {
        let pair = |f: &File| (f.from.clone(), f.to.clone());
        let photos = self.files.iter().filter(|f| !f.rows.is_empty()).map(pair);
        let sidecars = self.files.iter().filter(|f| f.rows.is_empty()).map(pair);
        photos.chain(sidecars).collect()
    }
}

pub(super) struct Journal {
    /// `None` for an in-memory catalog, which has nothing to recover.
    path: Option<PathBuf>,
    pub record: Record,
}

/// Where a catalog keeps records of unfinished renames. The folder exists only
/// after the first rename.
pub fn journal_dir(catalog_path: &Path) -> PathBuf {
    let mut name = catalog_path.as_os_str().to_owned();
    name.push(".renames");
    name.into()
}

impl Journal {
    /// Store the record. It is on disk when this returns.
    pub fn write(catalog: &Catalog, record: Record) -> io::Result<Self> {
        let Some(catalog_path) = catalog.path() else {
            return Ok(Self { path: None, record });
        };
        let dir = journal_dir(catalog_path);
        std::fs::create_dir_all(&dir)?;
        file_ops::sync_parent(&dir);
        let json = serde_json::to_vec(&record)?;
        let mut file = PendingFile::create(&dir).map_err(io::Error::other)?;
        file.copy_from(json.as_slice(), None)
            .map_err(io::Error::other)?;
        let name = format!("{}.json", chrono::Utc::now().format("%Y%m%dT%H%M%S%9f"));
        let published = file
            .publish(OsStr::new(&name), OnCollision::Suffix)
            .map_err(io::Error::other)?;
        match published {
            Publication::Created(file) => Ok(Self {
                path: Some(file.keep().0),
                record,
            }),
            Publication::Existing(_) => Err(io::ErrorKind::AlreadyExists.into()),
        }
    }

    /// Whether the record is still there. Check while holding the catalog's write
    /// lock, because another window may have settled this rename.
    pub fn is_current(&self) -> bool {
        self.path.as_ref().is_none_or(|path| path.exists())
    }

    pub fn id(&self) -> String {
        self.path.as_deref().map(problem::name).unwrap_or_default()
    }

    pub fn clear(&self) -> io::Result<()> {
        match &self.path {
            Some(path) => delete(path),
            None => Ok(()),
        }
    }

    /// Every record beside this catalog, oldest first.
    pub fn unfinished(catalog: &Catalog) -> Vec<(String, Result<Self, Problem>)> {
        let Some(catalog_path) = catalog.path() else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(journal_dir(catalog_path)) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .collect();
        paths.sort();
        paths
            .into_iter()
            .map(|path| {
                let id = problem::name(&path);
                let journal = read(&path).map(|record| Self {
                    path: Some(path),
                    record,
                });
                (id, journal.map_err(Problem::UnreadableRecord))
            })
            .collect()
    }
}

fn read(path: &Path) -> Result<Record, String> {
    let json = std::fs::read(path).map_err(|e| e.to_string())?;
    let record: Record = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
    if record.version != VERSION || record.files.is_empty() {
        return Err("a different version of the application wrote it".into());
    }
    Ok(record)
}

pub(super) fn remove(catalog: &Catalog, id: &str) -> io::Result<()> {
    let dir = catalog.path().map(journal_dir).unwrap_or_default();
    let path = dir.join(id);
    if path.parent() != Some(dir.as_path()) || path.extension().is_none_or(|e| e != "json") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    delete(&path)
}

/// The deletion must reach the disk before a later rename, or a power failure
/// could bring back a record that no longer applies.
fn delete(path: &Path) -> io::Result<()> {
    std::fs::remove_file(path)?;
    file_ops::sync_parent(path);
    Ok(())
}
