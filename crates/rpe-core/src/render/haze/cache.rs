//! One immutable field and its brightness statistics per working image.
//! The head binds the RAW and its active area. The display transform can
//! change on every edit, even a render of the same recipe with new calibration.
use super::{
    color, is_cancelled, Arc, AtomicBool, Cells, ColorAdjust, DecodedRaw, DisplayPipeline,
    GradePass, Kind, Model, Profile, TONE_LUT_SIZE,
};
use std::sync::Mutex;

#[derive(PartialEq)]
struct Inputs {
    profile: Profile,
    wb: [f32; 3],
    exposure_gain: f32,
    working_space: color::WorkingSpace,
    cam2rgb: [[f32; 3]; 3],
    shoulder: [f32; 2],
    smooth_camera_highlights: bool,
    smooth_linear_highlights: bool,
    tone_lut: Option<[f32; TONE_LUT_SIZE]>,
    color_adjust: Option<ColorAdjust>,
    grade: Option<GradePass>,
}

impl Inputs {
    fn new(pipeline: &DisplayPipeline, profile: Profile) -> Option<Self> {
        // Keep this exhaustive. Measurement uses the calibrated display
        // math, without scene mapping, local passes or spatial adjustments.
        // Short-neutral gains have already been applied to the effective WB.
        let DisplayPipeline {
            calib: _,
            short_gains: _,
            dcp,
            wb,
            exposure_gain,
            look_ev: _, // Already included in the global gain above.
            working_space,
            cam2rgb,
            shoulder,
            smooth_camera_highlights,
            smooth_linear_highlights,
            profile_tone,
            tone_lut,
            color_adjust,
            grade,
        } = pipeline;
        // A DCP also borrows profile tables and a file-specific transform.
        // Avoid retaining either or relying on profile ID alone.
        if dcp.is_some() || profile_tone.is_some() {
            return None;
        }
        Some(Self {
            profile,
            wb: *wb,
            exposure_gain: *exposure_gain,
            working_space: *working_space,
            cam2rgb: *cam2rgb,
            shoulder: *shoulder,
            smooth_camera_highlights: *smooth_camera_highlights,
            smooth_linear_highlights: *smooth_linear_highlights,
            tone_lut: *tone_lut,
            color_adjust: color_adjust.clone(),
            grade: grade.clone(),
        })
    }
}

struct Entry {
    inputs: Inputs,
    model: Model,
}

#[derive(Default)]
pub(in crate::render) struct Cache {
    last: Mutex<Option<Box<Entry>>>,
    /// The only input that needs a pass over the whole RAW.
    cells: Mutex<Option<Arc<Cells>>>,
}

// Derived data neither changes camera-head equality nor follows a clone
// into a mutable scratch image.
impl Clone for Cache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cache")
    }
}

impl Cache {
    pub(super) fn resolve(
        &self,
        pipeline: &DisplayPipeline,
        profile: Profile,
        kind: Kind,
        cancel: Option<&AtomicBool>,
        build: impl FnOnce() -> Option<Model>,
    ) -> Option<Model> {
        if is_cancelled(cancel) {
            return None;
        }
        let inputs = Inputs::new(pipeline, profile);
        let lock = || self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = &inputs {
            if let Some(entry) = lock().as_ref() {
                if kind == entry.model.kind() && *key == entry.inputs {
                    return Some(entry.model.clone());
                }
            }
        }
        // Never hold a lock across Rayon work. Simultaneous edits can finish
        // in either order, and each renderer keeps its own completed field.
        let model = build()?;
        if is_cancelled(cancel) {
            return None;
        }
        if let Some(inputs) = inputs {
            *lock() = Some(Box::new(Entry {
                inputs,
                model: model.clone(),
            }));
        }
        Some(model)
    }

    pub(in crate::render) fn cells(
        &self,
        raw: &DecodedRaw,
        cancel: Option<&AtomicBool>,
    ) -> Option<Arc<Cells>> {
        let lock = || self.cells.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cells) = lock().as_ref() {
            return Some(Arc::clone(cells));
        }
        let cells = Arc::new(Cells::measure(raw, cancel)?);
        *lock() = Some(Arc::clone(&cells));
        Some(cells)
    }
}
