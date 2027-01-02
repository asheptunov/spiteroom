//! Exact Auto Mask pointer-down colors, independent of viewport placement.
use super::*;
use crate::mask::reference_points;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, Weak};

/// Shared by heads from one immutable source. Clones of a working image
/// used as scratch must start cold; the viewport cache shares explicitly.
#[derive(Default)]
pub(in crate::render) struct ReferenceCache(Arc<Mutex<Option<Entry>>>);

impl Clone for ReferenceCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for ReferenceCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for ReferenceCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReferenceCache")
    }
}

type Points = BTreeSet<(usize, usize)>;

struct Request {
    key: Key,
    points: Points,
}

struct Entry {
    request: Arc<Request>,
    samples: Arc<ReferenceSamples>,
}

struct Key {
    scale: usize,
    global: DevelopSettings,
    haze: [bool; 3],
    calibration: Calibration,
    profile: Option<Weak<crate::dcp::ResolvedProfile>>,
    look: Option<Weak<crate::dcp::ResolvedLook>>,
}

impl Key {
    fn new(renderer: &CpuRenderer, head: &WorkingImage, settings: &DevelopSettings) -> Self {
        // Keep every global setting, but do not clone brush polylines or large
        // persisted selection rasters. Mask geometry selects the coordinates;
        // only the presence/sign of masked Dehaze enters pre-local RGB.
        Self {
            scale: head.downsample,
            global: DevelopSettings {
                masks: Vec::new(),
                ..*settings
            },
            haze: haze::mask_dehaze_flags(settings),
            calibration: renderer.calibration.clone(),
            profile: renderer.dcp.as_ref().map(Arc::downgrade),
            look: renderer.creative_look.as_ref().map(Arc::downgrade),
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.scale == other.scale
            && self.global == other.global
            && self.haze == other.haze
            && self.calibration == other.calibration
            && same_binding(&self.profile, &other.profile)
            && same_binding(&self.look, &other.look)
    }
}

fn same_binding<T>(a: &Option<Weak<T>>, b: &Option<Weak<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.ptr_eq(b),
        (None, None) => true,
        _ => false,
    }
}

impl ReferenceCache {
    pub(super) fn share(&self) -> Self {
        Self(Arc::clone(&self.0))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve(
        &self,
        renderer: &CpuRenderer,
        head: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        pipeline: &DisplayPipeline<'_>,
        selected: Option<usize>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<Arc<ReferenceSamples>>> {
        self.resolve_with(
            renderer,
            head,
            raw,
            settings,
            pipeline,
            selected,
            cancel,
            |params| {
                let mut guide = head.denoise.clone();
                Ok(renderer.working_image_with_guide(raw, params, settings, cancel, &mut guide))
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_with(
        &self,
        renderer: &CpuRenderer,
        head: &WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        pipeline: &DisplayPipeline<'_>,
        selected: Option<usize>,
        cancel: Option<&AtomicBool>,
        mut patch: impl FnMut(&RenderParams) -> Result<Option<WorkingImage>>,
    ) -> Result<Option<Arc<ReferenceSamples>>> {
        let frame = coverage_frame(head, raw, settings);
        let mut points = BTreeSet::new();
        for (i, mask) in settings.masks.iter().enumerate() {
            if is_cancelled(cancel) {
                return Ok(None);
            }
            if mask.needs_pixels() || Some(i) == selected {
                reference_points(mask, &frame, &mut points);
            }
        }
        let key = Key::new(renderer, head, settings);
        self.resolve_samples(key, points, cancel, |request, samples| {
            // The haze model belongs to the whole RAW, not a patch. Measure
            // once and retarget its coordinates for each reference sample.
            let Some(haze) = haze::Pass::prepare(head, raw, settings, pipeline, cancel) else {
                return sample_failed(cancel);
            };
            for &point in &request.points {
                if is_cancelled(cancel) {
                    return Ok(None);
                }
                if let std::collections::btree_map::Entry::Vacant(slot) = samples.entry(point) {
                    let Some(rgb) = sample(
                        &mut patch,
                        head,
                        raw,
                        settings,
                        &request.key.global,
                        pipeline,
                        haze.as_ref(),
                        point,
                        cancel,
                    )?
                    else {
                        return sample_failed(cancel);
                    };
                    slot.insert(rgb);
                }
            }
            Ok(Some(()))
        })
    }

    fn resolve_samples(
        &self,
        key: Key,
        points: Points,
        cancel: Option<&AtomicBool>,
        build: impl FnOnce(&Request, &mut ReferenceSamples) -> Result<Option<()>>,
    ) -> Result<Option<Arc<ReferenceSamples>>> {
        let lock = || self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (request, mut samples) = {
            let mut slot = lock();
            if is_cancelled(cancel) {
                return Ok(None);
            }
            if points.is_empty() {
                *slot = None;
                return Ok(Some(Arc::default()));
            }
            let same_key = slot
                .as_ref()
                .filter(|entry| entry.request.key.matches(&key));
            if let Some(entry) = same_key.filter(|entry| entry.request.points == points) {
                (Arc::clone(&entry.request), Arc::clone(&entry.samples))
            } else {
                let mut samples =
                    same_key.map_or_else(Arc::default, |entry| Arc::clone(&entry.samples));
                Arc::make_mut(&mut samples).retain(|point, _| points.contains(point));
                let request = Arc::new(Request { key, points });
                *slot = Some(Entry {
                    request: Arc::clone(&request),
                    samples: Arc::clone(&samples),
                });
                (request, samples)
            }
        };
        if samples.len() == request.points.len() {
            return Ok(Some(samples));
        }
        // Compute without a mutex across Rayon work. The request allocation
        // identifies this exact generation, including the live point set.
        if build(&request, Arc::make_mut(&mut samples))?.is_none() || is_cancelled(cancel) {
            return Ok(None);
        }
        let mut slot = lock();
        if is_cancelled(cancel) {
            return Ok(None);
        }
        if let Some(entry) = slot
            .as_mut()
            .filter(|entry| Arc::ptr_eq(&entry.request, &request))
        {
            if entry.samples.len() == request.points.len() {
                return Ok(Some(Arc::clone(&entry.samples)));
            }
            entry.samples = Arc::clone(&samples);
        }
        // An overlapping render may have replaced or removed this generation.
        // Its own cache remains current; this render still has its exact result.
        Ok(Some(samples))
    }
}

fn sample_failed(cancel: Option<&AtomicBool>) -> Result<Option<()>> {
    if is_cancelled(cancel) {
        Ok(None)
    } else {
        Err(CoreError::Decode(
            "Could not resolve the Auto Mask stroke reference.".into(),
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn sample(
    patch: &mut impl FnMut(&RenderParams) -> Result<Option<WorkingImage>>,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    global: &DevelopSettings,
    pipeline: &DisplayPipeline<'_>,
    haze: Option<&haze::Pass>,
    (x, y): (usize, usize),
    cancel: Option<&AtomicBool>,
) -> Result<Option<[f32; 3]>> {
    let ds = head.downsample;
    let params = RenderParams {
        downsample: ds,
        region: Some((x * ds, y * ds, ds, ds)),
    };
    // Reference colors are upstream of local passes. Pad on the exact block
    // grid for the global filter, then keep only this sample's float RGB.
    let (params, trim) = padded_region(raw, global, &params);
    let (x, y) = trim.map_or((0, 0), |(x, y, _, _)| (x, y));
    let Some(patch) = patch(&params)? else {
        return Ok(None);
    };
    let Some(denoise) = ManualNr::prepare(&patch, raw, settings, pipeline.calib, None, cancel)
    else {
        return Ok(None);
    };
    let Some(scene) =
        scene_mapping::Mapping::prepare(&patch, raw, settings, pipeline.short_gains, None, cancel)
    else {
        return Ok(None);
    };
    let haze = haze.map(|pass| pass.at_origin(patch.origin));
    let rgb = pre_local_pixel(
        &patch,
        (x, y),
        settings,
        denoise.as_ref(),
        pipeline,
        scene.as_ref(),
        haze.as_ref(),
    );
    Ok((!is_cancelled(cancel)).then_some(rgb))
}

#[cfg(test)]
#[path = "references_tests.rs"]
mod tests;
