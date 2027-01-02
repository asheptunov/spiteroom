//! Full-resolution export with bounded sensor windows and an on-disk RGB spool.
use std::{
    cell::RefCell,
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

use image::{codecs::jpeg::JpegEncoder, GenericImageView, ImageEncoder, Rgb};
use rpe_core::{
    render::viewport::{self, NativeHeadCache},
    CpuRenderer, DecodedRaw, DevelopSettings,
};
use tempfile::TempDir;

#[path = "export_stage.rs"]
pub(crate) mod stage;

pub(crate) fn export_root() -> PathBuf {
    std::env::temp_dir().join("spiteroom-private-exports")
}

/// Called once at iPad startup. Keep recently handed-off files available
/// to an activity extension that may have outlived the app process.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn recover_exports() {
    let _ = recover_in(&export_root());
}

fn recover_in(root: &Path) -> io::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || !entry.file_name().to_string_lossy().starts_with("job-")
        {
            continue;
        }
        let marker = entry.path().join("shared");
        let recent = marker
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < std::time::Duration::from_secs(86400));
        if !recent {
            std::fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

pub(super) fn source_name(
    path: &std::path::Path,
    frame: usize,
    catalog: bool,
    requested: &str,
) -> String {
    if !catalog {
        return requested.into();
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Photo");
    if frame == 0 {
        format!("{stem}.jpg")
    } else {
        format!("{stem}-{frame}.jpg")
    }
}

pub(super) struct ExportJob {
    pub(super) settings: DevelopSettings,
    pub(super) name: String,
    pub(super) quality: u8,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) progress: Arc<Mutex<f32>>,
    pub(super) result: std::sync::mpsc::Sender<Result<Output, String>>,
}

pub struct ExportTask {
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) progress: Arc<Mutex<f32>>,
    pub(super) result: std::sync::mpsc::Receiver<Result<Output, String>>,
}

impl ExportTask {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    pub fn progress(&self) -> f32 {
        *self.progress.lock().unwrap()
    }
    pub fn poll(&self) -> Option<Result<Output, String>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some(Err("Export interrupted".into()))
            }
        }
    }
}
impl Drop for ExportTask {
    fn drop(&mut self) {
        self.cancel();
    }
}

const TILE: usize = 512;

pub struct Output {
    folder: TempDir,
    path: PathBuf,
}

impl Output {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// UIKit owns the directory until the activity controller completes.
    #[cfg(target_os = "ios")]
    pub fn mark_handoff(&self) -> Result<(), String> {
        File::create(self.folder.path().join("shared")).map_err(io_error)?;
        Ok(())
    }

    #[cfg(target_os = "ios")]
    pub fn handoff(self) {
        let _ = self.folder.keep();
    }
}

fn check(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("Export cancelled".into())
    } else {
        Ok(())
    }
}

fn io_error(error: io::Error) -> String {
    format!("Could not write the export. {error}")
}

fn srgb_profile() -> Result<Vec<u8>, String> {
    // moxcms writes the profile creation time in its header. Reuse one built-in
    // profile across exports in this process, including every photo in a batch.
    static PROFILE: std::sync::OnceLock<Result<Vec<u8>, String>> = std::sync::OnceLock::new();
    PROFILE
        .get_or_init(|| {
            moxcms::ColorProfile::new_srgb()
                .encode()
                .map_err(|error| error.to_string())
        })
        .clone()
}

fn check_space(root: &Path, width: usize, height: usize) -> Result<(), String> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let path = CString::new(root.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(io_error(io::Error::last_os_error()));
    }
    // RGB spool plus conservative JPEG allowance and a temporary-space reserve.
    let stats = unsafe { stats.assume_init() };
    let available = u128::from(stats.f_bavail) * u128::from(stats.f_frsize);
    let required = width as u128 * height as u128 * 9 + 64 * 1024 * 1024;
    if available < required {
        return Err(
            "Not enough free space to prepare this photo. Free space and try again.".into(),
        );
    }
    Ok(())
}

/// Render complete, oriented pixels using the same native window pipeline as
/// the desktop renderer, with finite scratch independent of image area.

pub fn render(
    renderer: &CpuRenderer,
    raw: &Arc<DecodedRaw>,
    settings: &DevelopSettings,
    source: Option<&crate::render_denoise::Source<'_>>,
    name: &str,
    quality: u8,
    cancel: &AtomicBool,
    progress: impl Fn(f32) + Sync,
) -> Result<Output, String> {
    if !viewport::supports_ai(settings) {
        return Err(
            "Some edits require whole-photo rendering. Export this photo on desktop.".into(),
        );
    }
    check(cancel)?;
    let (width, height) = viewport::full_size(raw, settings);
    if width == 0 || height == 0 || width > u16::MAX as usize || height > u16::MAX as usize {
        return Err("Photo dimensions exceed JPEG limits.".into());
    }
    let mut ai = if settings.ai_denoise.requested() {
        Some(crate::render_denoise::Native::open_with_progress(
            source.ok_or(crate::render_denoise::MISSING)?,
            renderer,
            raw,
            settings,
            cancel,
            |fraction| progress(0.2 * fraction),
        )?)
    } else {
        None
    };
    let root = export_root();
    std::fs::create_dir_all(&root).map_err(io_error)?;
    check_space(&root, width, height)?;
    let folder = tempfile::Builder::new()
        .prefix("job-")
        .tempdir_in(root)
        .map_err(io_error)?;
    let filename = Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Photo");
    let path = folder.path().join(format!("{filename}.jpg"));
    let mut spool = tempfile::tempfile_in(folder.path()).map_err(io_error)?;
    let setup = if ai.is_some() { 0.2 } else { 0. };
    render_spool(
        renderer,
        raw,
        settings,
        (width, height),
        &mut ai,
        &mut spool,
        cancel,
        &|fraction| progress(setup + (0.9 - setup) * fraction / 0.9),
    )?;
    check(cancel)?;
    spool.seek(SeekFrom::Start(0)).map_err(io_error)?;
    let view = SpoolView::new(spool, width, height, &progress);
    let mut writer = CancelWriter {
        writer: BufWriter::new(File::create(&path).map_err(io_error)?),
        cancel,
        failed: &view.failed,
    };
    let mut encoder = JpegEncoder::new_with_quality(&mut writer, quality.clamp(1, 100));
    encoder
        .set_icc_profile(srgb_profile()?)
        .map_err(|error| error.to_string())?;
    let encoded = encoder.encode_image(&view);
    if let Some(error) = view.error.borrow_mut().take() {
        return Err(error);
    }
    check(cancel)?;
    encoded.map_err(|error| error.to_string())?;
    writer.flush().map_err(io_error)?;
    drop(writer);
    progress(1.0);
    Ok(Output { folder, path })
}

fn render_spool(
    renderer: &CpuRenderer,
    raw: &Arc<DecodedRaw>,
    settings: &DevelopSettings,
    (width, height): (usize, usize),
    ai: &mut Option<crate::render_denoise::Native>,
    spool: &mut File,
    cancel: &AtomicBool,
    progress: &impl Fn(f32),
) -> Result<(), String> {
    let mut cache = NativeHeadCache::default();
    let mut band = vec![0; width * TILE.min(height) * 3];
    let cols = width.div_ceil(TILE);
    let rows = height.div_ceil(TILE);
    for (j, y) in (0..height).step_by(TILE).enumerate() {
        let h = TILE.min(height - y);
        for (i, x) in (0..width).step_by(TILE).enumerate() {
            check(cancel)?;
            let w = TILE.min(width - x);
            let window = (x, y, w, h);
            let image = if let Some(ai) = ai.as_mut() {
                ai.render(renderer, window, None, cancel)?
                    .ok_or("Could not render export pixels")?
            } else {
                let params = viewport::params(raw, settings, window)
                    .ok_or("Could not prepare export window")?;
                let head = cache
                    .prepare(renderer, raw, &params, settings, Some(cancel))
                    .ok_or("Could not prepare export pixels")?;
                viewport::render_checked(renderer, head, raw, settings, window, Some(cancel))
                    .map_err(|e| e.to_string())?
                    .ok_or("Could not render export pixels")?
            };
            for (row, rgba) in image.rgba.chunks_exact(w * 4).enumerate() {
                let start = (row * width + x) * 3;
                for (rgb, pixel) in band[start..start + w * 3]
                    .chunks_exact_mut(3)
                    .zip(rgba.chunks_exact(4))
                {
                    rgb.copy_from_slice(&pixel[..3]);
                }
            }
            progress(0.9 * (j * cols + i + 1) as f32 / (cols * rows) as f32);
        }
        spool.write_all(&band[..width * h * 3]).map_err(io_error)?;
    }
    Ok(())
}

// The JPEG encoder's documented encode_image interface reads 8-by-8 pixel
// blocks. Retain only the eight rows needed for the current block band.
struct SpoolView<'a> {
    width: usize,
    height: usize,
    source: RefCell<(BufReader<File>, usize, Vec<u8>)>,
    failed: AtomicBool,
    error: RefCell<Option<String>>,
    progress: &'a dyn Fn(f32),
}

impl<'a> SpoolView<'a> {
    fn new(file: File, width: usize, height: usize, progress: &'a dyn Fn(f32)) -> Self {
        Self {
            width,
            height,
            source: RefCell::new((BufReader::new(file), usize::MAX, vec![0; width * 8 * 3])),
            failed: AtomicBool::default(),
            error: RefCell::new(None),
            progress,
        }
    }
}

impl GenericImageView for SpoolView<'_> {
    type Pixel = Rgb<u8>;
    fn dimensions(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }
    fn get_pixel(&self, x: u32, y: u32) -> Rgb<u8> {
        let (x, y) = (x as usize, y as usize);
        let start = y / 8 * 8;
        let mut source = self.source.borrow_mut();
        let (file, cached, bytes) = &mut *source;
        if *cached != start && !self.failed.load(Ordering::Relaxed) {
            let n = (self.height - start).min(8) * self.width * 3;
            let result = file
                .seek(SeekFrom::Start((start * self.width * 3) as u64))
                .and_then(|_| file.read_exact(&mut bytes[..n]));
            if let Err(error) = result {
                self.failed.store(true, Ordering::Relaxed);
                *self.error.borrow_mut() =
                    Some(format!("Could not read temporary export pixels. {error}"));
            }
            *cached = start;
            (self.progress)(0.9 + 0.1 * start as f32 / self.height as f32);
        }
        let offset = ((y - start) * self.width + x) * 3;
        Rgb([bytes[offset], bytes[offset + 1], bytes[offset + 2]])
    }
}

struct CancelWriter<'a> {
    writer: BufWriter<File>,
    cancel: &'a AtomicBool,
    failed: &'a AtomicBool,
}
impl Write for CancelWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) || self.failed.load(Ordering::Relaxed) {
            return Err(io::Error::other("Export interrupted"));
        }
        self.writer.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

#[cfg(test)]
#[path = "render_export_tests.rs"]
mod tests;
