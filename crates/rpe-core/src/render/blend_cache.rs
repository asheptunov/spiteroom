//! Reuse filtered camera samples while the downstream edit or mask blend changes.
//! This belongs to one immutable working head. No cross-crop reuse.
use super::{
    demosaic, denoise, is_cancelled, noise_model, preview_nr, smooth_low_bit_edges, AtomicBool,
    Calibration, DecodedRaw, DevelopSettings, Frame, ManualNr, ProcessVersion, WorkingImage,
};
use rayon::prelude::*;
use std::mem::size_of;
use std::sync::{Arc, Mutex};

type Pixels = Arc<Vec<[f32; 3]>>;

struct Entry {
    key: Key,
    pixels: Pixels,
}

#[derive(Default)]
pub(super) struct Cache(Mutex<Option<Box<Entry>>>);

// Local 100 has fixed Detail, Contrast and Smoothness. A global pass also
// needs the exact slider values and the sensor measurements read at render time.
#[derive(PartialEq)]
struct Global {
    sliders: [u32; 6],
    edge_step: Option<u32>,
    noise: Option<denoise::NoiseModel>,
}

#[derive(PartialEq)]
struct Key {
    cfa: (usize, usize),
    supported: bool,
    iso: Option<u32>,
    wb: [u32; 4],
    calibration: [u32; 3],
    minor: crate::V2Minor,
    flags: [bool; 13],
    global: Option<Global>,
}
impl Key {
    fn new(raw: &DecodedRaw, s: &DevelopSettings, calib: &Calibration) -> Self {
        Self {
            cfa: raw.metadata.cfa_dims(),
            supported: demosaic::supported(&raw.metadata),
            iso: raw.metadata.iso,
            wb: raw.metadata.wb_coeffs.map(f32::to_bits),
            calibration: [
                calib.chroma_nr_radius,
                calib.chroma_nr_epsilon,
                calib.chroma_nr_strength,
            ]
            .map(f32::to_bits),
            minor: s.v2_minor,
            global: None,
            flags: [
                s.signed_luminance,
                s.smooth_mottling,
                s.smooth_bayer_shadows,
                s.balance_xtrans_guide,
                s.align_xtrans_color,
                s.match_xtrans_preview,
                s.protect_color_fringes,
                s.preserve_point_colors,
                s.limit_color_spread,
                s.smooth_color_steps,
                s.smooth_edge_support,
                s.limit_edge_tint,
                s.smooth_halo_guard,
            ],
        }
    }
}

// One RGB result up to 48 MiB, large enough for 2160×1440 Fit or a
// 1920×1080 viewport with overscan and filter padding. Smaller Fit heads
// already retain the pyramid. Never copy a whole native frame for export.
const MAX_PIXELS: usize = 48 * 1024 * 1024 / size_of::<[f32; 3]>();

fn fits(pixels: usize, downsample: usize, whole: bool) -> bool {
    if downsample == 1 {
        !whole && pixels <= MAX_PIXELS
    } else {
        pixels > preview_nr::Cache::MAX_PYRAMID_PIXELS && pixels <= MAX_PIXELS
    }
}

pub(super) fn global<'a>(
    head: &'a WorkingImage,
    raw: &DecodedRaw,
    s: &DevelopSettings,
    calib: &Calibration,
    cancel: Option<&AtomicBool>,
) -> Option<Option<ManualNr<'a>>> {
    if s.process_version != ProcessVersion::V2
        || crate::develop::uses_v2_0(s)
        || s.ai_denoise.requested()
        || !fits(
            head.cam.len(),
            head.downsample,
            (head.width, head.height) == head.full_dims,
        )
        || (denoise::effective_color_amount(s.color_nr) == 0.
            && denoise::effective_luma_amount(s.luma_nr) == 0.)
    {
        return ManualNr::prepare(head, raw, s, calib, None, cancel);
    }
    if is_cancelled(cancel) {
        return None;
    }
    cache_global(head, raw, s, calib, cancel)
}

fn cache_global<'a>(
    head: &'a WorkingImage,
    raw: &DecodedRaw,
    s: &DevelopSettings,
    calib: &Calibration,
    cancel: Option<&AtomicBool>,
) -> Option<Option<ManualNr<'a>>> {
    let mut key = Key::new(raw, s, calib);
    key.global = Some(Global {
        sliders: [
            s.color_nr,
            s.color_detail,
            s.color_smoothness,
            s.luma_nr,
            s.luma_detail,
            s.luma_contrast,
        ]
        .map(f32::to_bits),
        edge_step: (head.downsample == 1 && smooth_low_bit_edges(s, raw)).then(|| {
            Frame::new(raw)
                .inv_range
                .into_iter()
                .fold(0., f32::max)
                .to_bits()
        }),
        // Native noise measurements live in the immutable head itself.
        noise: (head.downsample > 1).then(|| noise_model(raw, &Frame::new(raw))),
    });
    head.preview_filter
        .filtered
        .get_or_build(head, key, cancel, || {
            ManualNr::prepare(head, raw, s, calib, None, cancel)
        })
}

impl Cache {
    fn prepare<'a>(
        &self,
        head: &'a WorkingImage,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        calib: &Calibration,
        cancel: Option<&AtomicBool>,
    ) -> Option<Option<ManualNr<'a>>> {
        let run = || ManualNr::prepare(head, raw, settings, calib, Some(100.), cancel);
        // At most 8 MiB per head. A Fit pyramid uses at most another 24
        // bytes per pixel, so both together stay below the 32 MiB limit.
        // Full-size output shares the current render’s filter only.
        if head.cam.len() > 8 * 1024 * 1024 / size_of::<[f32; 3]>()
            || (head.downsample == 1 && (head.width, head.height) == head.full_dims)
            || settings.ai_denoise.requested()
        {
            return run();
        }
        if is_cancelled(cancel) {
            return None;
        }
        self.get_or_build(head, Key::new(raw, settings, calib), cancel, run)
    }

    fn get_or_build<'a>(
        &self,
        head: &'a WorkingImage,
        key: Key,
        cancel: Option<&AtomicBool>,
        run: impl FnOnce() -> Option<Option<ManualNr<'a>>>,
    ) -> Option<Option<ManualNr<'a>>> {
        {
            let slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if is_cancelled(cancel) {
                return None;
            }
            if let Some(hit) = slot.as_deref().filter(|e| e.key == key) {
                return Some(Some(ManualNr::Blend(Arc::clone(&hit.pixels))));
            }
        }
        let Some(pass) = run()? else {
            return Some(None);
        };
        let mut values = vec![[0.; 3]; head.cam.len()];
        values
            .par_chunks_mut(head.width)
            .enumerate()
            .try_for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (x, p) in row.iter_mut().enumerate() {
                    *p = pass.pixel(head, x, y);
                }
                Some(())
            })?;
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if is_cancelled(cancel) {
            return None;
        }
        if let Some(hit) = slot.as_deref().filter(|e| e.key == key) {
            return Some(Some(ManualNr::Blend(Arc::clone(&hit.pixels))));
        }
        let pixels = Arc::new(values);
        *slot = Some(Box::new(Entry {
            key,
            pixels: Arc::clone(&pixels),
        }));
        Some(Some(ManualNr::Blend(pixels)))
    }
}

// A full export may need several masks at different opacities. Borrow
// the same filter for all of them without retaining it on the next frame.
pub(super) struct Source<'a> {
    pub head: &'a WorkingImage,
    full: Option<Arc<ManualNr<'a>>>,
}

impl<'a> Source<'a> {
    pub(super) fn new(head: &'a WorkingImage) -> Self {
        Self { head, full: None }
    }

    pub(super) fn prepare(
        &mut self,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        calib: &Calibration,
        amount: f32,
        blend: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Option<Arc<ManualNr<'a>>>> {
        if !blend {
            return Some(
                ManualNr::prepare(self.head, raw, settings, calib, Some(amount), cancel)?
                    .map(Arc::new),
            );
        }
        if is_cancelled(cancel) {
            return None;
        }
        if self.full.is_none() {
            self.full = self
                .head
                .preview_filter
                .blend
                .prepare(self.head, raw, settings, calib, cancel)?
                .map(Arc::new);
        }
        Some(self.full.clone())
    }
}

#[cfg(test)]
#[path = "blend_cache_global_tests.rs"]
mod global_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{tests::synth_raw, CpuRenderer, RenderParams};

    #[test]
    fn completed_local_samples_are_reused_only_for_the_same_head_and_filter() {
        let raw = synth_raw(192, 144, 4096, [2., 1., 1.5, 1.], None, |x, y| {
            250 + ((x * 41 + y * 13) % 300) as u16
        });
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        let cpu = CpuRenderer::default();
        let params = RenderParams {
            downsample: 3,
            region: None,
        };
        let head = cpu
            .working_image_for_settings(&raw, &params, &edit, None)
            .unwrap();
        let mut calibration = Calibration::default();
        let cache = &head.preview_filter.blend;
        let cancelled = AtomicBool::new(true);
        assert!(cache
            .prepare(&head, &raw, &edit, &calibration, Some(&cancelled))
            .is_none());
        assert!(cache.0.lock().unwrap().is_none());
        let get = |s: &DevelopSettings, c: &Calibration| {
            let Some(ManualNr::Blend(pixels)) = cache.prepare(&head, &raw, s, c, None).unwrap()
            else {
                panic!("expected the local samples")
            };
            // The non-retained path evaluates only requested positions.
            let pass = ManualNr::prepare(&head, &raw, s, c, Some(100.), None)
                .unwrap()
                .unwrap();
            for (i, &value) in pixels.iter().enumerate() {
                assert_eq!(value, pass.pixel(&head, i % head.width, i / head.width));
            }
            pixels
        };
        let first = get(&edit, &calibration);
        edit.exposure = 2.;
        edit.luma_nr = 50.;
        edit.color_detail = 90.;
        assert!(Arc::ptr_eq(&first, &get(&edit, &calibration)));
        assert!(cache
            .prepare(&head, &raw, &edit, &calibration, Some(&cancelled))
            .is_none());
        let clone = head.clone();
        assert!(clone.preview_filter.blend.0.lock().unwrap().is_none());
        assert_eq!(head, clone);
        calibration.chroma_nr_strength *= 0.5;
        let changed = get(&edit, &calibration);
        assert!(!Arc::ptr_eq(&first, &changed));
        edit.signed_luminance = !edit.signed_luminance;
        let signed = get(&edit, &calibration);
        assert!(!Arc::ptr_eq(&changed, &signed));
        edit.smooth_color_steps = !edit.smooth_color_steps;
        let smooth = get(&edit, &calibration);
        assert!(!Arc::ptr_eq(&signed, &smooth));
        edit.smooth_edge_support = !edit.smooth_edge_support;
        assert!(!Arc::ptr_eq(&smooth, &get(&edit, &calibration)));
        edit.ai_denoise.enabled = true;
        assert!(cache
            .prepare(&head, &raw, &edit, &calibration, None)
            .unwrap()
            .is_none());
    }

    #[test]
    fn native_export_shares_one_filter_across_blends_without_an_rgb_copy() {
        let raw = synth_raw(96, 72, 4096, [2., 1., 1.5, 1.], None, |x, y| {
            500 + ((x * 13 + y * 71) % 300) as u16
        });
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        let cpu = CpuRenderer::default();
        let head = cpu
            .working_image_for_settings(&raw, &RenderParams::full(), &edit, None)
            .unwrap();
        let mut src = Source::new(&head);
        let cal = Calibration::default();
        let first = src
            .prepare(&raw, &edit, &cal, 100., true, None)
            .unwrap()
            .unwrap();
        assert!(src
            .prepare(&raw, &edit, &cal, 100., true, Some(&AtomicBool::new(true)))
            .is_none());
        let second = src
            .prepare(&raw, &edit, &cal, 100., true, None)
            .unwrap()
            .unwrap();
        assert!(matches!(first.as_ref(), ManualNr::Native { .. }));
        assert!(Arc::ptr_eq(&first, &second));
        assert!(head.preview_filter.blend.0.lock().unwrap().is_none());

        let mut m = crate::Mask::from_geometry(crate::MaskGeometry::Linear {
            start: [0., 0.],
            end: [1., 1.],
        });
        m.adjustments.noise = 1.;
        m.adjustments.blend_noise = true;
        edit.masks.push(m);
        edit.color_nr = 0.;
        let padding = crate::render::manual::support(&raw, &edit, 3);
        edit.masks[0].adjustments.blend_noise = false;
        assert!(padding >= crate::render::manual::support(&raw, &edit, 3));
        edit.masks[0].adjustments.noise = 100.;
        assert_eq!(padding, crate::render::manual::support(&raw, &edit, 3));
    }
}
