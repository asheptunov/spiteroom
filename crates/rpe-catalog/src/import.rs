//! Importing files into a catalog. Importing means *recording pointers* to
//! originals (plus cached metadata) — files are read, never written or moved.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;
use rpe_core::DevelopSettings;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::error::Result;
use crate::model::AssetId;
use crate::store::{Catalog, NewAsset};

/// How to import multi-frame **roll files** (burst containers like a Canon
/// R6 II RAW-burst CR3, where one file holds a whole burst as track samples).
/// Ordinary single-frame files are unaffected by the choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RollPolicy {
    /// Catalogue every frame as its own asset (all sharing the file's path and
    /// content hash) so each can be culled/developed individually. The
    /// default: the point of shooting a burst is picking between its frames.
    #[default]
    Unpack,
    /// Catalogue only the first frame.
    First,
    /// Skip roll files entirely.
    Skip,
}

/// Summary of an import run.
#[derive(Debug, Default)]
pub struct ImportReport {
    pub imported: Vec<AssetId>,
    /// Frames already present (same (path, frame) or same (hash, frame)).
    pub skipped_duplicates: usize,
    /// Files (or individual roll frames) that could not be probed, with the reason.
    pub failed: Vec<(PathBuf, String)>,
    /// Multi-frame roll files detected among the new files.
    pub rolls_detected: usize,
    /// Frames imported from those rolls (0 with [`RollPolicy::Skip`],
    /// one per roll with [`RollPolicy::First`]).
    pub roll_frames_imported: usize,
}

impl ImportReport {
    pub fn imported_count(&self) -> usize {
        self.imported.len()
    }
}

/// Probe result for one candidate frame (computed in parallel before insertion).
struct Candidate {
    new: NewAsset,
    from_roll: bool,
}

/// Which frames of an `n`-frame file a policy imports. Single-frame files
/// always import their only frame; the policy only applies to rolls (`n > 1`).
fn frames_to_import(n: usize, policy: RollPolicy) -> std::ops::Range<usize> {
    match policy {
        _ if n <= 1 => 0..1,
        RollPolicy::Unpack => 0..n,
        RollPolicy::First => 0..1,
        RollPolicy::Skip => 0..0,
    }
}

/// A supported file found by [`scan_dir`] — what an import dialog previews
/// before anything is hashed or inserted.
#[derive(Debug, Clone)]
pub struct ScanCandidate {
    pub path: PathBuf,
    pub file_size: u64,
    /// Already catalogued by exact path (any frame of it): importing it again
    /// would only count as a skipped duplicate.
    pub already_imported: bool,
}

/// List the supported RAW files under `dir` without importing anything. No
/// hashing or decoding happens — just discovery plus a by-path catalog lookup —
/// so this is fast enough to drive an import dialog over a big folder.
/// Sorted by path for a stable display order.
pub fn scan_dir(catalog: &Catalog, dir: &Path, recursive: bool) -> Result<Vec<ScanCandidate>> {
    discover(dir, recursive)
        .into_iter()
        .map(|path| {
            let file_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            Ok(ScanCandidate {
                already_imported: catalog.find_by_path(&path)?.is_some(),
                path,
                file_size,
            })
        })
        .collect()
}

/// The supported files under `dir`, sorted by path.
fn discover(dir: &Path, recursive: bool) -> Vec<PathBuf> {
    let max_depth = if recursive { usize::MAX } else { 1 };
    let mut paths: Vec<PathBuf> = WalkDir::new(dir)
        .max_depth(max_depth)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file() && rpe_core::is_supported(e.path()))
        .map(|e| e.path().to_path_buf())
        .collect();
    paths.sort();
    paths
}

/// Import every supported RAW under `dir` with the default roll handling
/// ([`RollPolicy::Unpack`]). When `recursive` is false only the top level is
/// scanned.
pub fn import_dir(catalog: &Catalog, dir: &Path, recursive: bool) -> Result<ImportReport> {
    import_dir_with(catalog, dir, recursive, RollPolicy::default())
}

/// [`import_dir`] with explicit roll-file handling.
pub fn import_dir_with(
    catalog: &Catalog,
    dir: &Path,
    recursive: bool,
    rolls: RollPolicy,
) -> Result<ImportReport> {
    import_paths(catalog, discover(dir, recursive), rolls)
}

/// Import an explicit set of files — e.g. the checked subset of a [`scan_dir`]
/// — sharing the probe/dedup/insert pipeline with [`import_dir_with`].
/// Unsupported paths are ignored (not failed), like files a directory scan
/// wouldn't pick up.
pub fn import_files(
    catalog: &Catalog,
    paths: &[PathBuf],
    rolls: RollPolicy,
) -> Result<ImportReport> {
    let supported = paths
        .iter()
        .filter(|p| rpe_core::is_supported(p))
        .cloned()
        .collect();
    import_paths(catalog, supported, rolls)
}

/// The shared import pipeline: path-dedup, probe + hash in parallel, insert
/// serially with (hash, frame) dedup.
fn import_paths(catalog: &Catalog, paths: Vec<PathBuf>, rolls: RollPolicy) -> Result<ImportReport> {
    let (to_probe, already_catalogued) = split_new_paths(catalog, paths)?;
    let mut report = ImportReport {
        skipped_duplicates: already_catalogued,
        ..ImportReport::default()
    };

    // Probe + hash in parallel (CPU-bound, independent per file), keeping the
    // input order, then insert serially.
    let probed: Vec<ProbedFile> = to_probe.par_iter().map(|p| probe_file(p, rolls)).collect();
    for file in probed {
        insert_probed(catalog, file, &mut report)?;
    }

    Ok(report)
}

/// Split `paths` into those not yet catalogued (by exact path, any frame) and
/// the count of those already there — the cheap pre-flight every import does
/// before the expensive probe/hash stage.
pub fn split_new_paths(catalog: &Catalog, paths: Vec<PathBuf>) -> Result<(Vec<PathBuf>, usize)> {
    let mut new = Vec::new();
    let mut already_catalogued = 0;
    for p in paths {
        if catalog.find_by_path(&p)?.is_some() {
            already_catalogued += 1;
        } else {
            new.push(p);
        }
    }
    Ok((new, already_catalogued))
}

/// One file's probe outcome — the unit of work the parallel stage of the
/// pipeline hands to the serial insert stage ([`insert_probed`]). Opaque
/// beyond the source path: callers shuttle it, they don't interpret it.
pub struct ProbedFile {
    /// The file this probe came from.
    pub path: PathBuf,
    candidates: Vec<Candidate>,
    failed: Vec<(PathBuf, String)>,
    is_roll: bool,
}

/// Probe `paths` in parallel, handing each file to `sink` the moment it
/// finishes — the streaming face of the pipeline's probe stage. It touches no
/// catalog, so it can run on a worker thread while the catalog stays with the
/// UI; per-file problems ride inside the [`ProbedFile`] rather than failing
/// the run. `cancel` is checked before each file (a cooperative stop between
/// files) — files already handed to `sink` are unaffected.
pub fn probe_files(
    paths: &[PathBuf],
    rolls: RollPolicy,
    cancel: &AtomicBool,
    sink: &(dyn Fn(ProbedFile) + Sync),
) {
    paths.par_iter().for_each(|path| {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        sink(probe_file(path, rolls));
    });
}

/// Probe one file into an insertable [`ProbedFile`]; a whole-file failure
/// (unreadable, undecodable container) becomes its one failed entry.
fn probe_file(path: &Path, rolls: RollPolicy) -> ProbedFile {
    match probe_candidates(path, rolls) {
        Ok((candidates, failed, is_roll)) => ProbedFile {
            path: path.to_path_buf(),
            candidates,
            failed,
            is_roll,
        },
        Err(reason) => ProbedFile {
            path: path.to_path_buf(),
            candidates: Vec::new(),
            failed: vec![(path.to_path_buf(), reason)],
            is_roll: false,
        },
    }
}

/// Fold one probed file into the catalog — the serial insert stage (SQLite is
/// single-writer), deduping by (hash, frame): frames of one roll share the
/// file's hash, so hash alone would treat every frame after the first as a
/// duplicate. Updates `report` exactly as the blocking import functions do.
pub fn insert_probed(catalog: &Catalog, file: ProbedFile, report: &mut ImportReport) -> Result<()> {
    report.rolls_detected += usize::from(file.is_roll);
    report.failed.extend(file.failed);
    for cand in file.candidates {
        if catalog
            .find_by_hash_and_frame(&cand.new.content_hash, cand.new.frame_index)?
            .is_some()
        {
            report.skipped_duplicates += 1;
            continue;
        }
        let id = catalog.insert_asset(&cand.new)?;
        report.imported.push(id);
        report.roll_frames_imported += usize::from(cand.from_roll);
    }
    Ok(())
}

/// Probe a file into candidates — one per frame selected by `policy` — plus
/// per-frame failures. The outer `Err` is a whole-file failure (unreadable,
/// undecodable container); per-frame errors don't sink sibling frames.
#[allow(clippy::type_complexity)]
fn probe_candidates(
    path: &Path,
    policy: RollPolicy,
) -> std::result::Result<(Vec<Candidate>, Vec<(PathBuf, String)>, bool), String> {
    let frame_count = rpe_core::frame_count(path).map_err(|e| e.to_string())?;
    let is_roll = frame_count > 1;
    // File-level facts, computed once and shared by all frames.
    let file_size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    let content_hash = hash_file(path).map_err(|e| e.to_string())?;
    let filename = path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();

    let mut candidates = Vec::new();
    let mut failed = Vec::new();
    for frame in frames_to_import(frame_count, policy) {
        let metadata = match rpe_core::probe_frame(path, frame) {
            Ok(m) => m,
            Err(e) => {
                // Frame context only means something for rolls.
                let reason = if is_roll {
                    format!("frame {frame}: {e}")
                } else {
                    e.to_string()
                };
                failed.push((path.to_path_buf(), reason));
                continue;
            }
        };
        let captured_at = metadata.captured_at.clone();
        candidates.push(Candidate {
            new: NewAsset {
                path: path.to_path_buf(),
                filename: filename.clone(),
                content_hash: content_hash.clone(),
                file_size,
                captured_at,
                metadata,
                develop: DevelopSettings::default(),
                frame_index: frame as u32,
            },
            from_roll: is_roll,
        });
    }
    Ok((candidates, failed, is_roll))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_to_import_applies_policy_only_to_rolls() {
        // Single-frame files always import their one frame.
        for p in [RollPolicy::Unpack, RollPolicy::First, RollPolicy::Skip] {
            assert_eq!(frames_to_import(1, p), 0..1, "{p:?} on single-frame");
            assert_eq!(frames_to_import(0, p), 0..1, "{p:?} on zero-frame");
        }
        // Rolls follow the policy.
        assert_eq!(frames_to_import(5, RollPolicy::Unpack), 0..5);
        assert_eq!(frames_to_import(5, RollPolicy::First), 0..1);
        assert_eq!(frames_to_import(5, RollPolicy::Skip), 0..0);
    }
}
