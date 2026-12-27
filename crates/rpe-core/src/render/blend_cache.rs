//! Reuse the strongest local filter while only the blend fraction changes.
//! This belongs to one immutable working head. No cross-crop reuse.
use super::{
    demosaic, is_cancelled, AtomicBool, Calibration, DecodedRaw, DevelopSettings, ManualNr,
    WorkingImage,
};
use rayon::prelude::*;
use std::mem::size_of;
use std::sync::{Arc, Mutex};

type Pixels = Arc<Vec<[f32; 3]>>;
#[derive(Default)]
pub(super) struct Cache(Mutex<Option<(Key, Pixels)>>);

// Local 100 has fixed Detail, Contrast and Smoothness. Global amounts,
// masks, tone and color edits are applied separately from these samples.
#[derive(PartialEq)]
struct Key {
    cfa: (usize, usize),
    supported: bool,
    iso: Option<u32>,
    wb: [u32; 4],
    calibration: [u32; 3],
    minor: crate::V2Minor,
    flags: [bool; 12],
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
            flags: [
                s.signed_luminance,
                s.smooth_mottling,
                s.smooth_bayer_shadows,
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
        let key = Key::new(raw, settings, calib);
        {
            let slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, pixels)) = slot.as_ref().filter(|(k, _)| *k == key) {
                return Some(Some(ManualNr::Blend(Arc::clone(pixels))));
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
        if is_cancelled(cancel) {
            return None;
        }
        let pixels = Arc::new(values);
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, Arc::clone(&pixels)));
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
