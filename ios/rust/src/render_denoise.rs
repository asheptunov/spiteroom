//! Verified reusable denoise results. Missing results must never produce ordinary RAW pixels.
use rpe_catalog::{denoise_attachment as attachment, import::hash_file_until};
use rpe_core::{
    render::{
        bounded_preview::{BoundedPreview, PreviewHead},
        camera_dimensions,
        viewport::{AiWindowRender, AiWindowSource, Window},
    },
    AiPlate, CoreError, CpuRenderer, DecodedRaw, DevelopSettings, RenderedImage,
};
use std::{
    cell::RefCell,
    fs::{File, Metadata},
    io::{Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

pub(super) const MISSING: &str = "AI denoise result unavailable. Open this photo on desktop.";

pub(super) struct Source<'a> {
    pub original: &'a Path,
    pub catalog: Option<&'a Path>,
    pub frame: u32,
    original_stamp: Option<Metadata>,
    pinned: RefCell<Option<PlateFile>>,
}

impl<'a> Source<'a> {
    pub(super) fn new(original: &'a Path, catalog: Option<&'a Path>, frame: u32) -> Self {
        Self {
            original,
            catalog,
            frame,
            original_stamp: std::fs::metadata(original).ok(),
            pinned: RefCell::default(),
        }
    }

    fn hash(&self, cancel: &AtomicBool) -> Result<String, String> {
        use std::os::unix::fs::MetadataExt;
        let stamp = self.original_stamp.as_ref().ok_or(MISSING)?;
        let check = || {
            std::fs::metadata(self.original).is_ok_and(|current| {
                unchanged(stamp, &current)
                    && stamp.ino() == current.ino()
                    && stamp.dev() == current.dev()
            })
        };
        if !check() {
            return Err(MISSING.into());
        }
        let hash = hash_file_until(self.original, || cancel.load(Ordering::Relaxed))
            .map_err(|_| MISSING)?;
        if !check() {
            return Err(MISSING.into());
        }
        Ok(hash)
    }
}

pub(super) fn identity_changed(a: &DevelopSettings, b: &DevelopSettings) -> bool {
    a.ai_denoise.requested() != b.ai_denoise.requested()
        || (b.ai_denoise.requested()
            && (a.ai_denoise.detailed_input() != b.ai_denoise.detailed_input()
                || a.dng_lens_correction != b.dng_lens_correction
                || a.process_version != b.process_version))
}

pub(super) fn prepare(
    source: &Source<'_>,
    fit: &mut BoundedPreview,
    renderer: &CpuRenderer,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    cancel: &AtomicBool,
) -> Result<PreviewHead, String> {
    let mut head = fit
        .prepare(renderer, raw, settings, Some(cancel))
        .ok_or("Could not construct the sensor preview")?;
    if !settings.ai_denoise.requested() {
        source.pinned.borrow_mut().take();
        return Ok(head);
    }
    let hash = source.hash(cancel)?;
    let identity = attachment::Identity::for_settings(&hash, source.frame, raw, settings);
    let snapshot = PlateFile::open(source, identity, camera_dimensions(raw), cancel, false)?;
    let (w, h) = head.dimensions();
    let plate = snapshot.reduced(identity, fit.params(raw).downsample, w * h, cancel)?;
    head.set_ai_neutral_gains(raw);
    if !head.set_ai_plate(renderer, plate) {
        return Err(MISSING.into());
    }
    *source.pinned.borrow_mut() = Some(snapshot);
    Ok(head)
}

// File metadata is checked on the held handle. Atomic desktop replacement
// leaves the previously verified inode readable; in-place edits invalidate it.
fn unchanged(a: &Metadata, b: &Metadata) -> bool {
    a.len() == b.len()
        && a.modified()
            .ok()
            .zip(b.modified().ok())
            .is_some_and(|(a, b)| a == b)
}

#[derive(Clone)]
struct PlateFile {
    // A retained inode, shared by Fit, native detail, and both export paths.
    // The lock also keeps all seeks on that handle serialized.
    file: Arc<Mutex<File>>,
    stamp: Metadata,
    index: Arc<rpe_core::denoise_codec::StripIndex>,
    path: PathBuf,
    dimensions: (usize, usize),
}

impl PlateFile {
    fn open(
        source: &Source<'_>,
        identity: attachment::Identity<'_>,
        dimensions: (usize, usize),
        cancel: &AtomicBool,
        validate_all: bool,
    ) -> Result<Self, String> {
        let catalog = source.catalog.ok_or(MISSING)?;
        let path = attachment::path(catalog, identity).ok_or(MISSING)?;
        if let Some(snapshot) = source
            .pinned
            .borrow()
            .as_ref()
            .filter(|p| p.path == path && p.dimensions == dimensions)
        {
            snapshot.check(&snapshot.file.lock().unwrap())?;
            return Ok(snapshot.clone());
        }
        let mut file = File::open(&path).map_err(|_| MISSING)?;
        let stamp = file.metadata().map_err(|_| MISSING)?;
        let index = if validate_all {
            attachment::open_validated_index(&mut file, identity, dimensions, Some(cancel))
        } else {
            // Fit reduction itself checks every strip before pinning this file.
            attachment::open_index(&mut file, identity, dimensions)
        }
        .map_err(|_| MISSING)?;
        let snapshot = Self {
            file: Arc::new(Mutex::new(file)),
            stamp,
            index: Arc::new(index),
            path,
            dimensions,
        };
        snapshot.check(&snapshot.file.lock().unwrap())?;
        Ok(snapshot)
    }

    fn check(&self, file: &File) -> Result<(), String> {
        if !unchanged(&self.stamp, &file.metadata().map_err(|_| MISSING)?) {
            return Err(MISSING.into());
        }
        Ok(())
    }

    fn reduced(
        &self,
        identity: attachment::Identity<'_>,
        downsample: usize,
        max_pixels: usize,
        cancel: &AtomicBool,
    ) -> Result<AiPlate, String> {
        let mut file = self.file.lock().unwrap();
        self.check(&file)?;
        file.seek(SeekFrom::Start(0)).map_err(|_| MISSING)?;
        let plate = attachment::read(
            &mut *file,
            identity,
            self.dimensions,
            downsample,
            max_pixels,
            Some(cancel),
        )
        .map_err(|_| MISSING)?;
        self.check(&file)?;
        Ok(plate)
    }
}

impl AiWindowSource for PlateFile {
    fn read(&mut self, region: Window, cancel: Option<&AtomicBool>) -> rpe_core::Result<AiPlate> {
        let error = |_| CoreError::Decode(MISSING.into());
        let mut file = self.file.lock().unwrap();
        self.check(&file)
            .map_err(|_| CoreError::Decode(MISSING.into()))?;
        let plate = self
            .index
            .read_region(&mut *file, region, 4 * 1024 * 1024, cancel)
            .map_err(error)?;
        self.check(&file)
            .map_err(|_| CoreError::Decode(MISSING.into()))?;
        Ok(plate)
    }
}

pub(super) struct Native {
    render: AiWindowRender<PlateFile>,
}

impl Native {
    pub(super) fn open(
        source: &Source<'_>,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        settings: &DevelopSettings,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        Self::open_with_progress(source, renderer, raw, settings, cancel, |_| {})
    }

    pub(super) fn open_with_progress(
        source: &Source<'_>,
        renderer: &CpuRenderer,
        raw: &Arc<DecodedRaw>,
        settings: &DevelopSettings,
        cancel: &AtomicBool,
        progress: impl Fn(f32) + Sync,
    ) -> Result<Self, String> {
        let hash = source.hash(cancel)?;
        let identity = attachment::Identity::for_settings(&hash, source.frame, raw, settings);
        let plate = PlateFile::open(source, identity, camera_dimensions(raw), cancel, true)?;
        let render = AiWindowRender::new_with_progress(
            renderer,
            Arc::clone(raw),
            settings.clone(),
            plate,
            Some(cancel),
            progress,
        )
        .map_err(|error| error.to_string())?
        .ok_or("Could not prepare AI denoise result")?;
        Ok(Self { render })
    }

    pub(super) fn render(
        &mut self,
        renderer: &CpuRenderer,
        window: Window,
        output: Option<&rpe_core::render::OutputTransform<'_>>,
        cancel: &AtomicBool,
    ) -> Result<Option<RenderedImage>, String> {
        self.render
            .render(renderer, window, output, Some(cancel))
            .map_err(|error| error.to_string())
    }
}

#[test]
fn fit_uses_transferred_plate_and_rejects_missing_or_corrupt_results() {
    use rpe_core::{color, AiPlate};
    let (width, height) = (144, 96);
    let metadata = serde_json::from_value(serde_json::json!({
        "make":"Synthetic","model":"Denoise","orientation":"Normal","width":width,"height":height,
        "cfa_pattern":"RGGB","bits_per_sample":16,"white_level":65535,
        "black_levels":([0.;4]),"wb_coeffs":([1.8,1.,1.3,1.]),
        "color_matrix":color::invert3(&color::SRGB_TO_XYZ_D65).unwrap()
    }))
    .unwrap();
    let raw = DecodedRaw {
        width,
        height,
        metadata,
        dng_baseline_ev: None,
        as_shot_estimate: Default::default(),
        samples: (0..width * height).map(|i| (i % 16000) as u16).collect(),
    };
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("photo.raw");
    std::fs::write(&original, b"original").unwrap();
    let catalog = directory.path().join("Library.rpedb");
    let source = Source::new(&original, Some(&catalog), 2);
    let mut settings = DevelopSettings::default();
    settings.upgrade_process();
    settings.ai_denoise.enabled = true;
    settings.ai_denoise.amount = 100.;
    let renderer = CpuRenderer::default();
    let mut fit = BoundedPreview::new(72, 72 * 72).unwrap();
    let cancel = AtomicBool::default();
    assert!(
        matches!(prepare(&source,&mut fit,&renderer,&raw,&settings,&cancel), Err(error) if error == MISSING)
    );
    let hash = hash_file_until(&original, || false).unwrap();
    let identity = attachment::Identity::for_settings(&hash, 2, &raw, &settings);
    let path = attachment::path(&catalog, identity).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let plate = AiPlate::new(width, height, vec![[4000, 5000, 6000]; width * height]).unwrap();
    let mut bytes = vec![];
    attachment::write(&mut bytes, identity, &plate).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let head = prepare(&source, &mut fit, &renderer, &raw, &settings, &cancel).unwrap();
    let actual = fit
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    let mut expected = fit.prepare(&renderer, &raw, &settings, None).unwrap();
    let (w, h) = expected.dimensions();
    assert!(expected.set_ai_plate(
        &renderer,
        AiPlate::new(w, h, vec![[4000, 5000, 6000]; w * h]).unwrap()
    ));
    expected.set_ai_neutral_gains(&raw);
    let expected = fit
        .render(&renderer, &expected, &raw, &settings, None)
        .unwrap()
        .unwrap();
    assert_eq!(actual.rgba, expected.rgba);
    settings.exposure = 0.5;
    let edited = fit
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    assert_ne!(edited.rgba, actual.rgba);

    settings.ai_denoise.prior_manual = Some([0., 0.]);
    settings.ai_denoise.amount = 50.;
    let unfiltered = fit
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    settings.color_nr = 100.;
    settings.luma_nr = 100.;
    let filtered = fit
        .render(&renderer, &head, &raw, &settings, None)
        .unwrap()
        .unwrap();
    assert_ne!(unfiltered.rgba, filtered.rgba);
    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(
        matches!(prepare(&source,&mut fit,&renderer,&raw,&settings,&cancel), Err(error) if error == MISSING)
    );
    settings.ai_denoise.amount = 0.;
    assert!(prepare(&source, &mut fit, &renderer, &raw, &settings, &cancel).is_ok());
    std::fs::write(&original, b"changed original bytes").unwrap();
    assert!(source.hash(&cancel).is_err());
}
