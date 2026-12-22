//! Importing files into a catalog. Importing means *recording pointers* to
//! originals (plus cached metadata). In the default [`FileHandling::Add`]
//! mode files are read, never written or moved; [`FileHandling::Copy`] first
//! copies each file into a destination folder (verified, never overwriting)
//! and catalogues the copy — sources are still never touched.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use rpe_core::DevelopSettings;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::error::Result;
use crate::model::{AssetId, ImportId};
use crate::store::{Catalog, NewAsset};

mod backend;
pub use backend::{ImportBackend, SystemBackend};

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

/// How import lands files on disk (Lightroom's Add vs Copy).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FileHandling {
    /// Catalogue files where they are; nothing on disk is written. The
    /// default — right for photos already organized on disk.
    #[default]
    Add,
    /// Copy each file under `dest` first and catalogue the copy — the source
    /// is read, never modified or removed. With `dated`, copies land in
    /// `YYYY/YYYY-MM-DD/` subfolders from the capture date (source file date,
    /// then `undated/`, as fallbacks); otherwise directly in `dest`. Bytes
    /// already in the library are never copied again.
    Copy { dest: PathBuf, dated: bool },
}

/// Options for one import run: roll handling plus how files land on disk.
/// `From<RollPolicy>` keeps plain Add-mode call sites terse.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportOptions {
    pub rolls: RollPolicy,
    pub handling: FileHandling,
    /// Extract each frame of an unpacked roll into its own standalone DNG so
    /// every burst frame owns exactly one physical file (independently
    /// deletable/relinkable). Opt-in — it costs ~N× the container's storage.
    /// Only takes effect with [`RollPolicy::Unpack`] (First/Skip would drop
    /// frames, so replacing the container would lose data). In Add mode the
    /// original container, now superseded, is reported for the caller to remove;
    /// in Copy mode the frames land in the destination and the source is left
    /// untouched. Any per-frame failure rolls back and falls back to the shared-
    /// container behaviour, so a roll is never left half-extracted.
    pub extract_frames: bool,
}

impl From<RollPolicy> for ImportOptions {
    fn from(rolls: RollPolicy) -> Self {
        ImportOptions {
            rolls,
            ..ImportOptions::default()
        }
    }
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
    /// Files that landed in the Copy destination (0 in Add mode; duplicates
    /// the library already holds are pointed at, not copied again).
    pub copied: usize,
    /// Roll files whose frames were extracted to their own standalone DNGs
    /// (opt-in `extract_frames`; 0 otherwise).
    pub rolls_extracted: usize,
    /// In-place (Add-mode) roll containers fully superseded by per-frame DNGs
    /// and safe for the caller to remove (recoverably). The catalog itself
    /// never deletes originals — it hands these back so the GUI/CLI can trash
    /// them, matching how Delete-from-Disk (#150) is wired.
    pub replaced_containers: Vec<PathBuf>,
    /// The import event this run created. `Some` for every blocking-path run
    /// ([`import_dir_with`]/[`import_files`]); if the run ends up importing
    /// nothing (all duplicates, all failed), the event row still exists but
    /// [`Catalog::list_imports`] never surfaces it (only imports owning ≥1
    /// asset are listed), so it's effectively invisible either way.
    pub import_id: Option<ImportId>,
    /// Frames that matched a *hidden* existing asset (issue #231's "Remove
    /// folder from catalog") by content, and were un-hidden in place instead
    /// of being re-imported as a duplicate or skipped.
    pub restored: usize,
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
    /// Already catalogued (by exact path, any frame) *and visible*: importing
    /// it again would only count as a skipped duplicate. A path that matches
    /// a *hidden* asset (#231) scans in as importable instead — the actual
    /// import restores (un-hides) it rather than duplicating.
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
                already_imported: catalog.find_by_path(&path)?.is_some_and(|a| !a.hidden),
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

/// [`import_dir`] with explicit options (roll and file handling).
pub fn import_dir_with(
    catalog: &Catalog,
    dir: &Path,
    recursive: bool,
    options: impl Into<ImportOptions>,
) -> Result<ImportReport> {
    import_paths(catalog, discover(dir, recursive), options.into(), Some(dir))
}

/// Import an explicit set of files — e.g. the checked subset of a [`scan_dir`]
/// — sharing the probe/dedup/insert pipeline with [`import_dir_with`].
/// Unsupported paths are ignored (not failed), like files a directory scan
/// wouldn't pick up. An explicit file list has no single source directory, so
/// the resulting import event carries no `source`.
pub fn import_files(
    catalog: &Catalog,
    paths: &[PathBuf],
    options: impl Into<ImportOptions>,
) -> Result<ImportReport> {
    let supported = paths
        .iter()
        .filter(|p| rpe_core::is_supported(p))
        .cloned()
        .collect();
    import_paths(catalog, supported, options.into(), None)
}

/// The shared import pipeline: path-dedup, probe + hash (+ copy, in Copy
/// mode) in parallel, insert serially with (hash, frame) dedup. Records one
/// import event up front (`source` is the scanned directory, if any) and
/// stamps every inserted asset with it.
fn import_paths(
    catalog: &Catalog,
    paths: Vec<PathBuf>,
    options: ImportOptions,
    source: Option<&Path>,
) -> Result<ImportReport> {
    let plan = ProbePlan::new(catalog, options)?;
    let (to_probe, already_catalogued) = split_new_paths(catalog, paths)?;
    let import_id = catalog.begin_import(source)?;
    let mut report = ImportReport {
        skipped_duplicates: already_catalogued,
        import_id: Some(import_id),
        ..ImportReport::default()
    };

    // Probe + hash in parallel (CPU-bound, independent per file), keeping the
    // input order, then insert serially.
    let probed: Vec<ProbedFile> = to_probe.par_iter().map(|p| probe_file(p, &plan)).collect();
    for file in probed {
        insert_probed(catalog, file, Some(import_id), &mut report)?;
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
        match catalog.find_by_path(&p)? {
            // A hidden match isn't a duplicate to skip — it's a candidate for
            // `insert_probed` to restore (#231), so it still needs probing.
            Some(a) if !a.hidden => already_catalogued += 1,
            _ => new.push(p),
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
    /// The file landed in the Copy destination (Copy mode, non-duplicate).
    copied: bool,
    /// This roll's frames were extracted to their own standalone DNGs.
    extracted: bool,
    /// The original container, now fully superseded by per-frame files and safe
    /// for the caller to remove (recoverably). Only set for in-place (Add-mode)
    /// extraction — in Copy mode the source is left untouched, so this stays
    /// `None`.
    replaced_container: Option<PathBuf>,
}

/// A prepared probe stage for one import run: the options plus — for Copy
/// mode — a hash → path snapshot of the library, so bytes it already holds
/// are pointed at rather than copied again (the map also grows with this
/// run's own copies, deduping identical files within one card dump). Built
/// where the catalog lives; the plan itself needs no catalog, so it can move
/// to a worker thread.
pub struct ProbePlan {
    options: ImportOptions,
    known: Mutex<HashMap<String, PathBuf>>,
    backend: Arc<dyn ImportBackend>,
}

impl ProbePlan {
    /// Plan a run with `options`, snapshotting the catalog's hash index when
    /// Copy mode needs it.
    pub fn new(catalog: &Catalog, options: ImportOptions) -> Result<ProbePlan> {
        let known = match &options.handling {
            FileHandling::Add => HashMap::new(),
            FileHandling::Copy { .. } => catalog.hash_index()?,
        };
        Ok(ProbePlan {
            options,
            known: Mutex::new(known),
            backend: Arc::new(SystemBackend),
        })
    }

    /// Plan an Add-mode run — needs nothing from the catalog.
    pub fn add(rolls: RollPolicy) -> ProbePlan {
        ProbePlan {
            options: rolls.into(),
            known: Mutex::new(HashMap::new()),
            backend: Arc::new(SystemBackend),
        }
    }

    /// Run this plan's file work through `backend` (fault injection).
    pub fn with_backend(mut self, backend: Arc<dyn ImportBackend>) -> ProbePlan {
        self.backend = backend;
        self
    }
}

/// Probe `paths` in parallel, handing each file to `sink` the moment it
/// finishes — the streaming face of the pipeline's probe stage. It touches no
/// catalog (the [`ProbePlan`] carries what Copy mode needs), so it can run on
/// a worker thread while the catalog stays with the UI; per-file problems
/// ride inside the [`ProbedFile`] rather than failing the run. `cancel` is
/// checked before each file (a cooperative stop between files) — files
/// already handed to `sink` are unaffected.
pub fn probe_files(
    paths: &[PathBuf],
    plan: &ProbePlan,
    cancel: &AtomicBool,
    sink: &(dyn Fn(ProbedFile) + Sync),
) {
    paths.par_iter().for_each(|path| {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        sink(probe_file(path, plan));
    });
}

/// Probe one file into an insertable [`ProbedFile`] — and, in Copy mode, land
/// it at the destination; a whole-file failure (unreadable, undecodable
/// container, failed copy) becomes its one failed entry.
fn probe_file(path: &Path, plan: &ProbePlan) -> ProbedFile {
    let mut file = match probe_candidates(path, plan.options.rolls, &*plan.backend) {
        Ok((candidates, failed, is_roll)) => ProbedFile {
            path: path.to_path_buf(),
            candidates,
            failed,
            is_roll,
            copied: false,
            extracted: false,
            replaced_container: None,
        },
        Err(reason) => ProbedFile {
            path: path.to_path_buf(),
            candidates: Vec::new(),
            failed: vec![(path.to_path_buf(), reason)],
            is_roll: false,
            copied: false,
            extracted: false,
            replaced_container: None,
        },
    };
    // Roll extraction (opt-in) supersedes the shared-container copy: on success
    // each frame is its own DNG, so there's nothing left to stage_copy. On any
    // failure it rolls back and we fall through to today's shared-container path.
    if !extract_roll(&mut file, &plan.options, &*plan.backend) {
        if let FileHandling::Copy { dest, dated } = &plan.options.handling {
            stage_copy(&mut file, dest, *dated, &plan.known, &*plan.backend);
        }
    }
    file
}

/// Extract every frame of an unpacked roll `file` into its own standalone DNG,
/// repointing each candidate at its DNG. All-or-nothing: on any failure every
/// DNG written so far is removed, the candidates are left untouched, and this
/// returns `false` so the caller falls back to shared-container handling — a
/// roll is never left half-extracted and no original is ever lost.
///
/// Returns `true` only when every frame extracted and verified. The source
/// container is only read; when it's an in-place (Add-mode) original it's
/// recorded in `file.replaced_container` for the caller to remove.
fn extract_roll(
    file: &mut ProbedFile,
    options: &ImportOptions,
    backend: &dyn ImportBackend,
) -> bool {
    // Preconditions: opt-in, a genuine multi-frame roll, and Unpack (First/Skip
    // import a subset of frames, so removing the container would drop the rest).
    if !options.extract_frames
        || !file.is_roll
        || options.rolls != RollPolicy::Unpack
        || file.candidates.is_empty()
    {
        return false;
    }

    let container = file.path.clone();
    let container_hash = file.candidates[0].new.content_hash.clone();
    let dir = match extraction_dir(file, &options.handling) {
        Some(dir) if std::fs::create_dir_all(&dir).is_ok() => dir,
        _ => return false,
    };
    let stem = container
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "frame".into());

    // Extract every frame first; only commit once all N are faithful.
    let mut extracted: Vec<(usize, PathBuf, String, u64)> = Vec::new();
    for (idx, cand) in file.candidates.iter().enumerate() {
        let frame = cand.new.frame_index as usize;
        let Some(dng) = free_frame_path(&dir, &stem, frame) else {
            rollback_extraction(&extracted);
            return false;
        };
        if backend.extract_frame(&container, frame, &dng).is_err() {
            rollback_extraction(&extracted);
            return false;
        }
        let (Ok(hash), Ok(meta)) = (hash_file(&dng), std::fs::metadata(&dng)) else {
            let _ = std::fs::remove_file(&dng);
            rollback_extraction(&extracted);
            return false;
        };
        extracted.push((idx, dng, hash, meta.len()));
    }

    // Commit: repoint every candidate at its own DNG (own path, own bytes/hash,
    // now a single-frame file), tagged with the container provenance for dedup.
    for (idx, dng, hash, size) in extracted {
        let cand = &mut file.candidates[idx];
        let origin = format!("{container_hash}:{}", cand.new.frame_index);
        cand.new.filename = dng
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();
        cand.new.path = dng;
        cand.new.content_hash = hash;
        cand.new.file_size = size;
        cand.new.frame_index = 0;
        cand.new.roll_origin = Some(origin);
    }
    file.extracted = true;
    match &options.handling {
        // Copy: the frames now live in the library; the source card file stays.
        FileHandling::Copy { .. } => file.copied = true,
        // Add: the in-place container is superseded — hand it back to be trashed.
        FileHandling::Add => file.replaced_container = Some(container),
    }
    true
}

/// Where a roll's per-frame DNGs should land: the dated/flat Copy destination in
/// Copy mode, or beside the original (its own folder) for an in-place import.
fn extraction_dir(file: &ProbedFile, handling: &FileHandling) -> Option<PathBuf> {
    match handling {
        FileHandling::Copy { dest, dated } => Some(if *dated {
            dest.join(dated_subdir(
                file.candidates[0].new.captured_at.as_deref(),
                &file.path,
            ))
        } else {
            dest.clone()
        }),
        FileHandling::Add => file.path.parent().map(Path::to_path_buf),
    }
}

/// A free `<stem>_<NNN>.dng` path in `dir` (suffixing `-1`, `-2`, … on
/// collision). DNG bytes aren't reproducible, so — unlike a byte-copy — a
/// name clash is never "the same file"; we just pick the next free name.
fn free_frame_path(dir: &Path, stem: &str, frame: usize) -> Option<PathBuf> {
    let base = format!("{stem}_{frame:03}");
    for n in 0..1000 {
        let name = if n == 0 {
            format!("{base}.dng")
        } else {
            format!("{base}-{n}.dng")
        };
        let path = dir.join(name);
        if std::fs::symlink_metadata(&path).is_err() {
            return Some(path);
        }
    }
    None
}

/// Delete the DNGs written so far by a roll extraction that then failed.
fn rollback_extraction(written: &[(usize, PathBuf, String, u64)]) {
    for (_, path, _, _) in written {
        let _ = std::fs::remove_file(path);
    }
}

/// Land a probed file at its Copy destination and re-point every candidate
/// frame at the copy. Bytes the library already holds (or that landed earlier
/// this run) are pointed at their existing home instead of copied again. A
/// fresh copy is verified by re-hashing it against the source's hash; any
/// copy/verify failure turns the whole file into a failed entry. The source
/// is never modified either way.
fn stage_copy(
    file: &mut ProbedFile,
    dest: &Path,
    dated: bool,
    known: &Mutex<HashMap<String, PathBuf>>,
    backend: &dyn ImportBackend,
) {
    // Nothing probed (whole-file failure) → nothing to copy.
    let Some(first) = file.candidates.first() else {
        return;
    };
    let hash = first.new.content_hash.clone();
    let size = first.new.file_size;
    // The lock is held across the copy on purpose: it makes identical files
    // within one run land exactly one copy (lookup and insert are atomic),
    // and serializing the writes costs nothing — copies to one disk don't
    // parallelize, and the CPU-heavy hash/probe work stays parallel.
    let mut known = known.lock().unwrap();
    if let Some(existing) = known.get(&hash).cloned() {
        drop(known);
        repoint(file, &existing);
        return;
    }

    let dir = if dated {
        dest.join(dated_subdir(first.new.captured_at.as_deref(), &file.path))
    } else {
        dest.to_path_buf()
    };
    let filename = file
        .path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let landed = (|| -> std::result::Result<PathBuf, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        match unique_dest(&dir, &filename, size, &hash)? {
            // Identical bytes already at the destination (say, an earlier
            // interrupted run): reuse them, done.
            UniqueDest::Existing(p) => Ok(p),
            UniqueDest::Fresh(p) => {
                backend
                    .copy(&file.path, &p)
                    .map_err(|e| format!("copying to {}: {e}", p.display()))?;
                if hash_file(&p).map_err(|e| e.to_string())? != hash {
                    let _ = std::fs::remove_file(&p);
                    return Err(format!(
                        "verification failed: {} does not match the source",
                        p.display()
                    ));
                }
                Ok(p)
            }
        }
    })();
    match landed {
        Ok(p) => {
            known.insert(hash, p.clone());
            drop(known);
            repoint(file, &p);
            file.copied = true;
        }
        Err(reason) => {
            file.candidates.clear();
            file.failed
                .push((file.path.clone(), format!("copy: {reason}")));
        }
    }
}

/// Re-point every candidate frame of `file` at `path` (the copy, or the
/// library's existing home for these bytes).
fn repoint(file: &mut ProbedFile, path: &Path) {
    let filename = path
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    for cand in &mut file.candidates {
        cand.new.path = path.to_path_buf();
        cand.new.filename = filename.clone();
    }
}

/// `YYYY/YYYY-MM-DD` for a copy's dated subfolder, from the frame's capture
/// time ("YYYY-MM-DDTHH:MM:SS", normalized by the probe layer), falling back
/// to the source file's modification date, then to `undated`.
pub fn dated_subdir(captured_at: Option<&str>, src: &Path) -> PathBuf {
    if let Some((year, day)) = captured_at.and_then(|ts| ts.get(..4).zip(ts.get(..10))) {
        return PathBuf::from(year).join(day);
    }
    if let Ok(mtime) = std::fs::metadata(src).and_then(|m| m.modified()) {
        let d = chrono::DateTime::<chrono::Local>::from(mtime);
        return PathBuf::from(d.format("%Y").to_string()).join(d.format("%Y-%m-%d").to_string());
    }
    PathBuf::from("undated")
}

/// Where a copy may land in `dir` without overwriting anything: `filename`
/// itself, else `stem-1.ext`, `-2`, … A collision that already holds the very
/// same bytes (size, then hash) is reused rather than duplicated.
enum UniqueDest {
    Fresh(PathBuf),
    Existing(PathBuf),
}

fn unique_dest(
    dir: &Path,
    filename: &str,
    size: u64,
    hash: &str,
) -> std::result::Result<UniqueDest, String> {
    let (stem, ext) = match filename.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, Some(e)),
        _ => (filename, None),
    };
    for n in 0..1000 {
        let name = match (n, ext) {
            (0, _) => filename.to_string(),
            (n, Some(e)) => format!("{stem}-{n}.{e}"),
            (n, None) => format!("{stem}-{n}"),
        };
        let path = dir.join(&name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return Ok(UniqueDest::Fresh(path));
        };
        if meta.is_file()
            && meta.len() == size
            && hash_file(&path).map_err(|e| e.to_string())? == hash
        {
            return Ok(UniqueDest::Existing(path));
        }
    }
    Err(format!("no free name for {filename} in {}", dir.display()))
}

/// Fold one probed file into the catalog — the serial insert stage (SQLite is
/// single-writer), deduping by (hash, frame): frames of one roll share the
/// file's hash, so hash alone would treat every frame after the first as a
/// duplicate. Updates `report` exactly as the blocking import functions do.
/// `import_id` stamps every newly inserted asset; a frame that's already
/// catalogued keeps whichever import first brought it in — dedup skips the
/// insert entirely, so there's no reassignment to do.
pub fn insert_probed(
    catalog: &Catalog,
    file: ProbedFile,
    import_id: Option<ImportId>,
    report: &mut ImportReport,
) -> Result<()> {
    report.rolls_detected += usize::from(file.is_roll);
    report.copied += usize::from(file.copied);
    report.rolls_extracted += usize::from(file.extracted);
    report.failed.extend(file.failed);
    if let Some(container) = file.replaced_container {
        report.replaced_containers.push(container);
    }
    for mut cand in file.candidates {
        // An extracted frame is its own file with its own bytes/hash, so
        // `(hash, frame)` can't recognise a re-imported container — dedup on the
        // source provenance instead. A dedup hit means we just re-extracted a
        // DNG we already have; drop that orphan so a re-import leaves no litter.
        let existing = match &cand.new.roll_origin {
            Some(origin) => catalog.find_by_roll_origin(origin)?,
            None => catalog.find_by_hash_and_frame(&cand.new.content_hash, cand.new.frame_index)?,
        };
        if let Some(existing) = existing {
            if existing.hidden {
                // Re-importing a hidden asset restores it in place (#231)
                // rather than duplicating or silently skipping it — its row
                // and `develop` state were never touched while hidden.
                if cand.new.roll_origin.is_some() {
                    let _ = std::fs::remove_file(&cand.new.path);
                }
                catalog.unhide_assets(&[existing.id])?;
                report.restored += 1;
            } else {
                if cand.new.roll_origin.is_some() {
                    let _ = std::fs::remove_file(&cand.new.path);
                }
                report.skipped_duplicates += 1;
            }
            continue;
        }
        cand.new.import_id = import_id;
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
    backend: &dyn ImportBackend,
) -> std::result::Result<(Vec<Candidate>, Vec<(PathBuf, String)>, bool), String> {
    let frame_count = backend.frame_count(path)?;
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
        let metadata = match backend.probe_frame(path, frame) {
            Ok(m) => m,
            Err(e) => {
                // Frame context only means something for rolls.
                let reason = if is_roll {
                    format!("frame {frame}: {e}")
                } else {
                    e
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
                import_id: None,
                roll_origin: None,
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
    fn default_roll_policy_unpacks_bursts() {
        assert_eq!(RollPolicy::default(), RollPolicy::Unpack);
    }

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

    #[test]
    fn dated_subdir_prefers_capture_date_then_file_date_then_undated() {
        let capture = dated_subdir(Some("2024-06-15T10:31:02"), Path::new("/nowhere"));
        assert_eq!(capture, Path::new("2024").join("2024-06-15"));

        // No capture date: a real file falls back to its modification date.
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("x.arw");
        std::fs::write(&f, b"x").unwrap();
        let today = chrono::Local::now();
        assert_eq!(
            dated_subdir(None, &f),
            PathBuf::from(today.format("%Y").to_string())
                .join(today.format("%Y-%m-%d").to_string())
        );

        // Neither available (missing file, malformed timestamp).
        assert_eq!(
            dated_subdir(None, Path::new("/nowhere")),
            Path::new("undated")
        );
        assert_eq!(
            dated_subdir(Some("bad"), Path::new("/nowhere")),
            Path::new("undated")
        );
    }

    #[test]
    fn unique_dest_suffixes_clashes_and_reuses_identical_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let body = b"the bytes";
        let hash = {
            let f = tmp.path().join("hashme");
            std::fs::write(&f, body).unwrap();
            hash_file(&f).unwrap()
        };

        // Free name: taken as-is.
        match unique_dest(tmp.path(), "a.arw", body.len() as u64, &hash).unwrap() {
            UniqueDest::Fresh(p) => assert_eq!(p, tmp.path().join("a.arw")),
            UniqueDest::Existing(_) => panic!("nothing exists yet"),
        }

        // Different bytes at the name: suffix, never overwrite.
        std::fs::write(tmp.path().join("a.arw"), b"different").unwrap();
        match unique_dest(tmp.path(), "a.arw", body.len() as u64, &hash).unwrap() {
            UniqueDest::Fresh(p) => assert_eq!(p, tmp.path().join("a-1.arw")),
            UniqueDest::Existing(_) => panic!("different bytes must not be reused"),
        }

        // The same bytes at the name: reused.
        std::fs::write(tmp.path().join("b.arw"), body).unwrap();
        match unique_dest(tmp.path(), "b.arw", body.len() as u64, &hash).unwrap() {
            UniqueDest::Existing(p) => assert_eq!(p, tmp.path().join("b.arw")),
            UniqueDest::Fresh(_) => panic!("identical bytes should be reused"),
        }
    }
}
