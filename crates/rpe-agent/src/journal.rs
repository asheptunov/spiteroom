//! A record of every applied plan, so it can be undone.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use rpe_catalog::{AssetId, Catalog, ColorLabel, DevelopVersionId, Flag};
use rpe_core::DevelopSettings;
use serde::{Deserialize, Serialize};

/// Save this often while a plan is being applied.
const SAVE_EVERY: usize = 25;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Done {
    Flag {
        from: Flag,
        to: Flag,
    },
    Rating {
        from: u8,
        to: u8,
    },
    Label {
        from: ColorLabel,
        to: ColorLabel,
    },
    Tag {
        name: String,
    },
    Collection {
        collection: i64,
    },
    Version {
        from: DevelopVersionId,
        version: DevelopVersionId,
        settings: Box<DevelopSettings>,
        shown: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: AssetId,
    pub photo: String,
    pub done: Done,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Batch {
    pub id: u32,
    pub title: String,
    pub applied_at: String,
    pub undone: bool,
    pub entries: Vec<Entry>,
    #[serde(skip)]
    file: PathBuf,
}

impl Batch {
    /// Start the next batch. Its number is one more than the highest so far.
    pub fn start(folder: &Path, title: &str) -> Result<Batch> {
        let id = list(folder)?.last().map_or(1, |b| b.id + 1);
        let batch = Batch {
            id,
            title: title.to_string(),
            applied_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            undone: false,
            entries: Vec::new(),
            file: folder.join("batches").join(format!("{id:05}.json")),
        };
        // Prove that undo can be recorded before anything is changed.
        batch.save()?;
        Ok(batch)
    }

    pub(crate) fn record(&mut self, entry: Entry) -> Result<()> {
        self.entries.push(entry);
        if self.entries.len().is_multiple_of(SAVE_EVERY) {
            self.save()?;
        }
        Ok(())
    }

    pub(crate) fn save(&self) -> Result<()> {
        crate::write_file(&self.file, &serde_json::to_vec(self)?)
    }
}

/// Copy the catalog into the agent's folder.
///
/// Spiteroom keeps only its newest few backups. Agent sessions can be frequent,
/// so storing theirs separately keeps them from pushing out the user's.
pub fn back_up(catalog: &Catalog, folder: &Path) -> Result<PathBuf> {
    const KEEP: usize = 3;
    let folder = folder.join("backups");
    std::fs::create_dir_all(&folder)?;
    let made = catalog.backup(rpe_catalog::BackupReason::Manual)?.path;
    let kept = folder.join(made.file_name().context("the backup has no name")?);
    std::fs::rename(&made, &kept)?;
    let mut all: Vec<PathBuf> = std::fs::read_dir(&folder)?
        .filter_map(|f| Some(f.ok()?.path()))
        .filter(|f| f.extension().is_some_and(|e| e == "rpedb"))
        .collect();
    // Names carry the time, so this is oldest first.
    all.sort();
    for old in all.iter().rev().skip(KEEP) {
        std::fs::remove_file(old)?;
    }
    Ok(kept)
}

/// Every batch for a catalog, oldest first.
pub fn list(folder: &Path) -> Result<Vec<Batch>> {
    let Ok(files) = std::fs::read_dir(folder.join("batches")) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for file in files {
        let file = file?.path();
        if file.extension().is_some_and(|e| e == "json") {
            let bytes = std::fs::read(&file)?;
            let mut batch: Batch = serde_json::from_slice(&bytes)
                .with_context(|| format!("couldn't read {}", file.display()))?;
            batch.file = file;
            out.push(batch);
        }
    }
    out.sort_by_key(|b| b.id);
    Ok(out)
}

#[derive(Debug, Default)]
pub struct Undone {
    pub restored: usize,
    /// Versions that stay in the photo's list, because nothing here deletes.
    pub versions_kept: usize,
    pub skipped: Vec<(String, String)>,
}

/// Put back what a batch changed, except where the user has changed it since.
pub fn undo(catalog: &Catalog, folder: &Path, id: u32) -> Result<Undone> {
    let mut batch = list(folder)?
        .into_iter()
        .find(|b| b.id == id)
        .ok_or_else(|| anyhow!("There is no batch {id}"))?;
    if batch.undone {
        return Err(anyhow!("Batch {id} has already been undone"));
    }
    let mut out = Undone::default();
    for entry in batch.entries.iter().rev() {
        let Some(asset) = catalog.get(entry.id)? else {
            let reason = "No longer in the catalog".to_string();
            out.skipped.push((entry.photo.clone(), reason));
            continue;
        };
        let restored = match &entry.done {
            Done::Flag { from, to } => {
                let ours = asset.cull.flag == *to;
                if ours {
                    catalog.set_flag(entry.id, *from)?;
                }
                ours
            }
            Done::Rating { from, to } => {
                let ours = asset.cull.rating == *to;
                if ours {
                    catalog.set_rating(entry.id, *from)?;
                }
                ours
            }
            Done::Label { from, to } => {
                let ours = asset.cull.label == *to;
                if ours {
                    catalog.set_label(entry.id, *from)?;
                }
                ours
            }
            Done::Tag { name } => {
                catalog.remove_tag(entry.id, name)?;
                true
            }
            Done::Collection { collection } => {
                rpe_catalog::collections::remove(catalog, *collection, &[entry.id])?;
                true
            }
            Done::Version {
                from,
                version,
                settings,
                shown,
            } => {
                out.versions_kept += 1;
                let active = catalog.active_develop_version(entry.id)?;
                // Once the user works on the new version, it is theirs.
                let ours = active.id == *version && active.develop == **settings;
                if ours {
                    catalog.select_develop_version(entry.id, *from)?;
                }
                ours || !shown
            }
        };
        if restored {
            out.restored += 1;
        } else {
            let reason = "Changed since, so left as it is".to_string();
            out.skipped.push((entry.photo.clone(), reason));
        }
    }
    batch.undone = true;
    batch.save()?;
    Ok(out)
}
