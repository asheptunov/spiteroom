//! Importing files into a catalog. Importing means *recording pointers* to
//! originals (plus cached metadata). In the default [`FileHandling::Add`]
//! mode files are read, never written or moved; [`FileHandling::Copy`] first
//! copies each file into a destination folder (verified, never overwriting)
//! and catalogues the copy — sources are still never touched. Removing an
//! original burst after extraction is a separate step: [`crate::originals`].

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use rpe_core::DevelopSettings;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::error::{CatalogError, Result};
use crate::file_ops::FileIdentity;
use crate::model::{AssetId, ImportId};
use crate::originals::BurstOriginal;
use crate::store::{Catalog, NewAsset};

mod backend;
mod copy;
mod extract;
mod insert;
#[path = "import/located.rs"]
mod located;
pub use located::{import_managed_dir, import_referenced_file, recover_referenced_file};
mod landing;
pub use backend::{ImportBackend, SystemBackend};
use copy::{stage_copy, Known};
use extract::{extract_roll, file_name, Extraction};
pub use insert::insert_probed;
pub(crate) use landing::is_private;
use landing::CreatedFile;
pub use landing::LeftBehind;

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
    /// frames). The original burst is always left in place; in Add mode it is
    /// also reported so the caller may offer to remove it. Any per-frame failure
    /// undoes the extraction and imports the burst as one shared file, so a roll
    /// is never left half-extracted.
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
    /// Bursts that were asked to be extracted but were imported whole instead,
    /// with the reason.
    pub not_extracted: Vec<(PathBuf, String)>,
    /// In-place (Add-mode) bursts whose frames all have their own catalogued
    /// DNGs. They are still on disk; [`crate::review_burst`] decides whether
    /// removing one may be offered.
    pub extracted_bursts: Vec<BurstOriginal>,
    /// Files this import wrote, does not need and could not remove, with the
    /// reason. See [`LeftBehind`].
    pub left_behind: Vec<(PathBuf, String)>,
    /// Files an early stop left unread. Nothing was written for them.
    pub not_started: usize,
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
    /// The file this import wrote for the frame, shared with every candidate
    /// that points at it. Removed again if no catalog entry claims it.
    created: Option<Arc<CreatedFile>>,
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
    let cancel = AtomicBool::new(false);
    let mut files = Vec::new();
    let _ = discover_streaming(dir, recursive, &cancel, &mut |batch| files.extend(batch));
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let (paths, sizes): (Vec<_>, Vec<_>) = files.into_iter().unzip();
    let states = catalog.path_states(&paths)?;
    Ok(paths
        .into_iter()
        .zip(sizes)
        .zip(states)
        .map(|((path, file_size), state)| ScanCandidate {
            path,
            file_size,
            already_imported: state == crate::PathState::Visible,
        })
        .collect())
}

/// Walk a source in bounded batches without catalog access.
pub fn discover_streaming(
    dir: &Path,
    recursive: bool,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Vec<(PathBuf, u64)>),
) -> std::result::Result<(), walkdir::Error> {
    let mut error = None;
    let mut batch = Vec::with_capacity(200);
    for entry in source_walk(dir, recursive) {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                error.get_or_insert(e);
                continue;
            }
        };
        if !entry.file_type().is_file() || !rpe_core::is_supported(entry.path()) {
            continue;
        }
        let size = match entry.metadata() {
            Ok(metadata) => metadata.len(),
            Err(e) => {
                error.get_or_insert(e);
                0
            }
        };
        batch.push((entry.into_path(), size));
        if batch.len() == 200 {
            sink(std::mem::replace(&mut batch, Vec::with_capacity(200)));
        }
    }
    if !batch.is_empty() && !cancel.load(Ordering::Relaxed) {
        sink(batch);
    }
    error.map_or(Ok(()), Err)
}

pub(crate) fn source_walk(
    dir: &Path,
    recursive: bool,
) -> impl Iterator<Item = walkdir::Result<walkdir::DirEntry>> {
    WalkDir::new(dir)
        .max_depth(if recursive { usize::MAX } else { 1 })
        .into_iter()
        .filter_entry(|e| !is_private(e.file_name()))
}

pub(crate) fn discover(dir: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut paths: Vec<_> = source_walk(dir, recursive)
        .flatten()
        .filter(|e| e.file_type().is_file() && rpe_core::is_supported(e.path()))
        .map(walkdir::DirEntry::into_path)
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
    let paths = discover(dir, recursive);
    import_paths(catalog, paths, options.into(), Some(dir))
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
    let left_behind = plan.left_behind();
    let (to_probe, already_catalogued) = split_new_paths(catalog, paths)?;
    let import_id = catalog.begin_import(source)?;
    let mut report = ImportReport {
        skipped_duplicates: already_catalogued,
        import_id: Some(import_id),
        ..ImportReport::default()
    };

    // Probe + hash in parallel (CPU-bound, independent per file), keeping the
    // input order, then insert serially.
    let never = AtomicBool::new(false);
    let probed: Vec<ProbedFile> = to_probe
        .par_iter()
        .filter_map(|p| probe_file(p, &plan, &never))
        .collect();
    let mut inserts = probed.into_iter();
    let result =
        inserts.try_for_each(|file| insert_probed(catalog, file, Some(import_id), &mut report));
    // Whatever these still hold is not in the catalog and is removed here.
    drop((inserts, plan));
    report.left_behind = left_behind.take();
    match result {
        Ok(()) => Ok(report),
        Err(e) if report.left_behind.is_empty() => Err(e),
        Err(e) => Err(CatalogError::ImportLeftFiles {
            cause: Box::new(e),
            files: report.left_behind,
        }),
    }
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
    companions: Vec<Arc<CreatedFile>>,
    manual: Option<crate::shoots::Manual>,
    group: Option<u16>,
    destination: Option<crate::organization::Destination>,
    /// The file this probe came from.
    pub path: PathBuf,
    candidates: Vec<Candidate>,
    failed: Vec<(PathBuf, String)>,
    not_extracted: Vec<(PathBuf, String)>,
    /// Frames the file holds, whether or not each could be read.
    frames: usize,
    /// The source as it was before anything was read from it. `None` for a
    /// symbolic link, which is imported but has no identity of its own.
    stamp: Option<FileIdentity>,
    /// The same with the hash of what was read.
    identity: Option<FileIdentity>,
    /// This run wrote the file's copy or DNGs into the Copy destination.
    copied: bool,
    allow_distinct_content_duplicate: bool,
    /// This roll's frames were extracted to their own standalone DNGs.
    extracted: bool,
    /// The burst those DNGs came from. Only set for in-place (Add-mode)
    /// extraction; in Copy mode the source is never a candidate for removal.
    original: Option<BurstOriginal>,
}

/// A prepared probe stage for one import run: the options plus — for Copy
/// mode — a hash → path snapshot of the library, so bytes it already holds
/// are pointed at rather than copied again (the map also grows with this
/// run's own copies, deduping identical files within one card dump). Built
/// where the catalog lives; the plan itself needs no catalog, so it can move
/// to a worker thread.
pub struct ProbePlan {
    allow_distinct_content_duplicate: bool,
    copies: Mutex<copy::ManagedCopies>,
    manual: HashMap<PathBuf, crate::shoots::Manual>,
    pub(crate) group: Option<u16>,
    pub(crate) destination: Option<crate::organization::Destination>,
    options: ImportOptions,
    known: Mutex<HashMap<String, Known>>,
    /// Provenance of every burst frame already extracted into the library.
    extracted: HashSet<String>,
    backend: Arc<dyn ImportBackend>,
    left_behind: LeftBehind,
}

impl ProbePlan {
    /// Allow an explicitly selected, physically distinct single-frame original
    /// to have its own catalog row in this Add-in-place run.
    pub fn allow_distinct_content_duplicate(&mut self) {
        if matches!(self.options.handling, FileHandling::Add) && self.destination.is_none() {
            self.allow_distinct_content_duplicate = true;
        }
    }

    /// A manual assignment is scoped to one import and the original source path.
    pub fn set_manual_shoot(&mut self, path: PathBuf, shoot: crate::shoots::Manual) {
        self.manual.insert(path, shoot);
    }
    /// An override applies only to this import, including subsequent probes.
    pub fn set_shoot_gap(&mut self, minutes: u16) {
        if self.group.is_some() {
            self.group = Some(minutes.clamp(1, 1440));
        }
    }
    /// Plan a run with `options`, snapshotting the catalog's hash index when
    /// Copy mode needs it.
    pub fn new(catalog: &Catalog, options: ImportOptions) -> Result<ProbePlan> {
        let known = match &options.handling {
            FileHandling::Add => HashMap::new(),
            FileHandling::Copy { .. } => catalog.hash_index()?,
        };
        let known = known
            .into_iter()
            .map(|(hash, path)| {
                let created = None;
                (
                    hash,
                    Known {
                        path,
                        created,
                        companions: vec![],
                    },
                )
            })
            .collect();
        let extracted = if options.extract_frames {
            extracted_origins(catalog)?
        } else {
            HashSet::new()
        };
        Ok(ProbePlan {
            allow_distinct_content_duplicate: false,
            copies: Mutex::default(),
            manual: HashMap::new(),
            group: None,
            destination: None,
            options,
            known: Mutex::new(known),
            extracted,
            backend: Arc::new(SystemBackend),
            left_behind: LeftBehind::default(),
        })
    }

    /// Plan an Add-mode run — needs nothing from the catalog.
    pub fn add(rolls: RollPolicy) -> ProbePlan {
        ProbePlan {
            allow_distinct_content_duplicate: false,
            copies: Mutex::default(),
            manual: HashMap::new(),
            group: None,
            destination: None,
            options: rolls.into(),
            known: Mutex::new(HashMap::new()),
            extracted: HashSet::new(),
            backend: Arc::new(SystemBackend),
            left_behind: LeftBehind::default(),
        }
    }

    /// A handle on the files this run could not take back.
    pub fn left_behind(&self) -> LeftBehind {
        self.left_behind.clone()
    }

    /// Run this plan's file work through `backend` (fault injection).
    pub fn with_backend(mut self, backend: Arc<dyn ImportBackend>) -> ProbePlan {
        self.backend = backend;
        self
    }
}

fn extracted_origins(catalog: &Catalog) -> Result<HashSet<String>> {
    let mut stmt = catalog
        .conn
        .prepare("SELECT roll_origin FROM assets WHERE roll_origin IS NOT NULL")?;
    let origins = stmt.query_map([], |r| r.get(0))?;
    Ok(origins.collect::<std::result::Result<_, _>>()?)
}

/// Probe `paths` in parallel, handing each file to `sink` the moment it
/// finishes — the streaming face of the pipeline's probe stage. It touches no
/// catalog (the [`ProbePlan`] carries what Copy mode needs), so it can run on
/// a worker thread while the catalog stays with the UI; per-file problems
/// ride inside the [`ProbedFile`] rather than failing the run. `cancel` stops
/// before the next file, or before the next frame of a burst being extracted,
/// whose finished frames are then removed. Files already handed to `sink` are
/// unaffected.
pub fn probe_files(
    paths: &[PathBuf],
    plan: &ProbePlan,
    cancel: &AtomicBool,
    sink: &(dyn Fn(ProbedFile) + Sync),
) {
    paths.par_iter().for_each(|path| {
        if let Some(file) = probe_file(path, plan, cancel) {
            sink(file);
        }
    });
}

/// Probe one file into an insertable [`ProbedFile`] — and, in Copy mode, land
/// it at the destination; a whole-file failure (unreadable, undecodable
/// container, failed copy) becomes its one failed entry. `None` if cancelled.
fn probe_file(path: &Path, plan: &ProbePlan, cancel: &AtomicBool) -> Option<ProbedFile> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let mut file = ProbedFile {
        companions: vec![],
        manual: plan.manual.get(path).cloned(),
        group: plan.group,
        destination: plan.destination.clone(),
        path: path.to_path_buf(),
        candidates: Vec::new(),
        failed: Vec::new(),
        not_extracted: Vec::new(),
        frames: 0,
        stamp: FileIdentity::read(path).ok(),
        identity: None,
        copied: false,
        allow_distinct_content_duplicate: plan.allow_distinct_content_duplicate,
        extracted: false,
        original: None,
    };
    if let Some(dest) = &plan.destination {
        if let Err(e) = dest.check_source(path) {
            file.failed.push((path.to_owned(), e.to_string()));
            return Some(file);
        }
    }
    if let Err(reason) = probe_candidates(&mut file, plan.options.rolls, &*plan.backend) {
        file.failed.push((file.path.clone(), reason));
        return Some(file);
    }
    match extract_roll(&mut file, plan, cancel) {
        Extraction::Done => return Some(file),
        Extraction::Cancelled => return None,
        Extraction::NotNeeded => {}
        Extraction::Failed(reason) => file.not_extracted.push((file.path.clone(), reason)),
    }
    if let FileHandling::Copy { dest, dated } = &plan.options.handling {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        stage_copy(&mut file, dest, *dated, plan);
    }
    Some(file)
}

/// `YYYY/YYYY-MM-DD` for a copy's dated subfolder, from the frame's capture
/// time ("YYYY-MM-DDTHH:MM:SS", normalized by the probe layer), falling back
/// to the source file's modification date, then to `undated`.
pub fn dated_subdir(captured_at: Option<&str>, src: &Path) -> PathBuf {
    if let Some((year, day)) = captured_at
        .and_then(crate::shoots::day)
        .map(|day| (&day[..4], day))
    {
        return PathBuf::from(year).join(day);
    }
    if let Ok(mtime) = std::fs::metadata(src).and_then(|m| m.modified()) {
        let d = chrono::DateTime::<chrono::Local>::from(mtime);
        return PathBuf::from(d.format("%Y").to_string()).join(d.format("%Y-%m-%d").to_string());
    }
    PathBuf::from("undated")
}

/// Fill `file` with candidates — one per frame selected by `policy` — plus
/// per-frame failures. The `Err` is a whole-file failure (unreadable,
/// undecodable container); per-frame errors don't sink sibling frames.
fn probe_candidates(
    file: &mut ProbedFile,
    policy: RollPolicy,
    backend: &dyn ImportBackend,
) -> std::result::Result<(), String> {
    let path = file.path.clone();
    file.frames = backend.frame_count(&path)?;
    let is_roll = file.frames > 1;
    // File-level facts, computed once and shared by all frames.
    if file.stamp.is_some() {
        let identity = FileIdentity::read_with_hash(&path).map_err(|e| e.to_string())?;
        file.identity = Some(identity);
    }
    let known = file.identity.as_ref();
    let file_size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
    let content_hash = match known.and_then(FileIdentity::sha256) {
        Some(hash) => hash.to_string(),
        None => hash_file(&path).map_err(|e| e.to_string())?,
    };
    for frame in frames_to_import(file.frames, policy) {
        let metadata = match backend.probe_frame(&path, frame) {
            Ok(m) => m,
            Err(e) => {
                // Frame context only means something for rolls.
                let reason = if is_roll {
                    format!("frame {frame}: {e}")
                } else {
                    e
                };
                file.failed.push((path.clone(), reason));
                continue;
            }
        };
        let captured_at = metadata.captured_at.clone();
        file.candidates.push(Candidate {
            new: NewAsset {
                path: path.clone(),
                filename: file_name(&path),
                content_hash: content_hash.clone(),
                file_size,
                captured_at,
                metadata,
                develop: DevelopSettings::default(),
                frame_index: frame as u32,
                import_id: None,
                roll_origin: None,
            },
            created: None,
        });
    }
    if FileIdentity::read(&path).ok() != file.stamp {
        file.candidates.clear();
        file.failed.clear();
        return Err("the file changed while it was being read. Import it again".into());
    }
    Ok(())
}

/// Streaming SHA-256 of a file's bytes (for duplicate detection across
/// renames/moves). Shared with [`crate::rescan`], which uses the same hash to
/// re-point moved originals.
pub fn hash_file(path: &Path) -> std::io::Result<String> {
    hash_file_until(path, || false)
}

/// Hash an original, checking for cancellation between bounded reads.
pub fn hash_file_until(path: &Path, cancelled: impl Fn() -> bool) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20]; // 1 MiB
    loop {
        if cancelled() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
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
}
