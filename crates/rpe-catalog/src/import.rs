//! Importing files into a catalog. Importing means *recording pointers* to
//! originals (plus cached metadata) — files are read, never written or moved.

use std::io::Read;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use rpe_core::DevelopSettings;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::error::Result;
use crate::model::AssetId;
use crate::store::{Catalog, NewAsset};

/// Summary of an import run.
#[derive(Debug, Default)]
pub struct ImportReport {
    pub imported: Vec<AssetId>,
    /// Files already present (same path or same content hash).
    pub skipped_duplicates: usize,
    /// Files that could not be probed/decoded, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

impl ImportReport {
    pub fn imported_count(&self) -> usize {
        self.imported.len()
    }
}

/// Probe result for one candidate file (computed in parallel before insertion).
struct Candidate {
    new: NewAsset,
}

/// Import every supported RAW under `dir`. When `recursive` is false only the
/// top level is scanned.
pub fn import_dir(catalog: &Catalog, dir: &Path, recursive: bool) -> Result<ImportReport> {
    let max_depth = if recursive { usize::MAX } else { 1 };

    // 1. Discover candidate files (skip anything already catalogued by path).
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in WalkDir::new(dir).max_depth(max_depth).into_iter().flatten() {
        let path = entry.path();
        if entry.file_type().is_file() && rpe_core::is_supported(path) {
            paths.push(path.to_path_buf());
        }
    }

    let mut report = ImportReport::default();

    // Filter out files already catalogued by exact path.
    let mut to_probe = Vec::new();
    for p in paths {
        if catalog.find_by_path(&p)?.is_some() {
            report.skipped_duplicates += 1;
        } else {
            to_probe.push(p);
        }
    }

    // 2. Probe + hash in parallel (CPU-bound, independent per file).
    let probed: Vec<std::result::Result<Candidate, (PathBuf, String)>> = to_probe
        .par_iter()
        .map(|path| probe_candidate(path).map_err(|e| (path.clone(), e)))
        .collect();

    // 3. Insert serially (SQLite single-writer), deduping by content hash.
    for result in probed {
        match result {
            Ok(cand) => {
                if catalog.find_by_hash(&cand.new.content_hash)?.is_some() {
                    report.skipped_duplicates += 1;
                    continue;
                }
                let id = catalog.insert_asset(&cand.new)?;
                report.imported.push(id);
            }
            Err((path, reason)) => report.failed.push((path, reason)),
        }
    }

    Ok(report)
}

/// Probe a single file into a [`Candidate`], or return a human-readable error.
fn probe_candidate(path: &Path) -> std::result::Result<Candidate, String> {
    let metadata = rpe_core::probe(path).map_err(|e| e.to_string())?;
    let file_size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    let content_hash = hash_file(path).map_err(|e| e.to_string())?;
    let filename = path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let captured_at = metadata.captured_at.clone();

    Ok(Candidate {
        new: NewAsset {
            path: path.to_path_buf(),
            filename,
            content_hash,
            file_size,
            captured_at,
            metadata,
            develop: DevelopSettings::default(),
        },
    })
}

/// Streaming SHA-256 of a file's bytes (for duplicate detection across
/// renames/moves). Shared with [`crate::rescan`], which uses the same hash to
/// re-point moved originals.
pub(crate) fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20]; // 1 MiB
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}
