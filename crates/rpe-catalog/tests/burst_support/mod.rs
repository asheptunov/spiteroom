//! A synthetic burst importer: real files and a real catalog, with the decode
//! and copy steps scripted so a test can fail any one of them on demand.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rpe_catalog::file_ops::{PublishedFile, Removal};
use rpe_catalog::recycle_bin::TrashDecides;
use rpe_catalog::{
    insert_probed, probe_files, Catalog, FileHandling, ImportBackend, ImportOptions, ImportReport,
    ProbePlan, ProbedFile, RollPolicy, Trash,
};
use rpe_core::{ImageMetadata, Orientation};

pub fn metadata() -> ImageMetadata {
    ImageMetadata {
        make: "Test".into(),
        model: "Cam".into(),
        lens: None,
        iso: Some(100),
        shutter_speed: Some(0.01),
        aperture: Some(2.8),
        focal_length: Some(35.0),
        captured_at: Some("2026-06-13T08:05:25".into()),
        orientation: Orientation::Normal,
        width: 100,
        height: 100,
        cfa_pattern: "RGGB".into(),
        cpp: 1,
        bits_per_sample: 14,
        white_level: 16383,
        black_levels: vec![512.0; 4],
        wb_coeffs: [2.0, 1.0, 1.7, 1.0],
        color_matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        active_area: None,
        crop_area: None,
        gps: None,
        copyright: None,
        artist: None,
    }
}

type Hook = Box<dyn Fn(&Path, usize, &Path) -> Result<(), String> + Send + Sync>;
type CopyHook = Box<dyn Fn(&Path, &Path) -> std::io::Result<()> + Send + Sync>;

/// Files starting with `burst` hold three frames, everything else one. An
/// extracted frame's bytes name its source, so a mix-up is visible on disk.
#[derive(Default)]
pub struct FakeBackend {
    pub fail_probe: Option<usize>,
    /// Runs instead of the default extraction when set.
    pub extract: Option<Hook>,
    /// Runs instead of the default copy when set.
    pub copy: Option<CopyHook>,
    /// Act like a drive on which a published file cannot be taken back.
    pub undeletable: bool,
}

pub const FRAMES: usize = 3;

pub fn dng_bytes(src: &Path, frame: usize) -> Vec<u8> {
    let mut bytes = format!("dng frame {frame} of ").into_bytes();
    bytes.extend(fs::read(src).unwrap());
    bytes
}

pub fn write_dng(src: &Path, frame: usize, dst: &Path) -> Result<(), String> {
    fs::write(dst, dng_bytes(src, frame)).map_err(|e| e.to_string())
}

impl ImportBackend for FakeBackend {
    fn frame_count(&self, path: &Path) -> Result<usize, String> {
        let name = path.file_name().unwrap().to_string_lossy();
        let burst = name.starts_with("burst") && !name.ends_with(".dng");
        Ok(if burst { FRAMES } else { 1 })
    }

    fn probe_frame(&self, _path: &Path, frame: usize) -> Result<ImageMetadata, String> {
        if self.fail_probe == Some(frame) {
            return Err("injected probe failure".into());
        }
        Ok(metadata())
    }

    fn extract_frame(&self, src: &Path, frame: usize, dst: &Path) -> Result<(), String> {
        match &self.extract {
            Some(hook) => hook(src, frame, dst),
            None => write_dng(src, frame, dst),
        }
    }

    fn copy(&self, src: &Path, dst: &Path) -> std::io::Result<()> {
        match &self.copy {
            Some(hook) => hook(src, dst),
            None => fs::copy(src, dst).map(drop),
        }
    }

    fn discard(&self, file: PublishedFile) -> std::io::Result<Removal> {
        if self.undeletable {
            file.keep();
            return Err(std::io::ErrorKind::Unsupported.into());
        }
        file.discard()
    }
}

pub fn add() -> ImportOptions {
    ImportOptions {
        rolls: RollPolicy::Unpack,
        handling: FileHandling::Add,
        extract_frames: true,
    }
}

pub fn copy_to(dest: &Path) -> ImportOptions {
    ImportOptions {
        handling: FileHandling::Copy {
            dest: dest.to_path_buf(),
            dated: false,
        },
        ..add()
    }
}

pub fn plan(cat: &Catalog, options: ImportOptions, backend: FakeBackend) -> ProbePlan {
    ProbePlan::new(cat, options)
        .unwrap()
        .with_backend(Arc::new(backend))
}

/// Probe `paths` on two workers and return the results in path order.
pub fn probe(paths: &[PathBuf], plan: &ProbePlan, cancel: &AtomicBool) -> Vec<ProbedFile> {
    let out = Mutex::new(Vec::new());
    rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap()
        .install(|| probe_files(paths, plan, cancel, &|f| out.lock().unwrap().push(f)));
    let mut out = out.into_inner().unwrap();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Probe and insert `paths`, the way the GUI's worker and UI thread do.
pub fn import(cat: &Catalog, paths: &[PathBuf], plan: ProbePlan) -> ImportReport {
    let mut report = ImportReport::default();
    let left_behind = plan.left_behind();
    for file in probe(paths, &plan, &AtomicBool::new(false)) {
        insert_probed(cat, file, None, &mut report).unwrap();
    }
    drop(plan);
    report.left_behind = left_behind.take();
    report
}

/// Every file under `dir` and its bytes.
pub fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| (e.path().to_path_buf(), fs::read(e.path()).unwrap()))
        .collect()
}

pub fn write(path: PathBuf, bytes: &[u8]) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

/// A stand-in for the Trash that records what it was asked to move.
#[derive(Default)]
pub struct FakeTrash {
    pub moved: Mutex<Vec<PathBuf>>,
    pub fail: AtomicBool,
}

impl FakeTrash {
    /// A batch that does not look at this computer's Recycle Bin settings.
    pub fn batch(&self) -> Trash<'_> {
        Trash::with_bins(|path| self.send(path), TrashDecides)
    }

    pub fn send(&self, path: &Path) -> Result<(), String> {
        if self.fail.load(Ordering::Relaxed) {
            return Err("injected Trash failure".into());
        }
        fs::rename(path, path.with_extension("trashed")).map_err(|e| e.to_string())?;
        self.moved.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }

    pub fn moved(&self) -> Vec<PathBuf> {
        self.moved.lock().unwrap().clone()
    }
}
