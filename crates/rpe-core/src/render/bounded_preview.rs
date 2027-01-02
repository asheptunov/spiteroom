//! Whole-photo fit rendering with limited output size and scratch concurrency.
//! The decoded sensor mosaic is borrowed and can still supply native detail.
use super::{is_cancelled, roi, CpuRenderer, RenderParams, RenderedImage, WorkingImage};
use crate::{AiPlate, CoreError, DecodedRaw, DevelopSettings, Result};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::sync::atomic::AtomicBool;

// Edge-aware reconstruction needs roughly 22 MiB of temporary data per
// 512-sensor-pixel Bayer tile. Limit simultaneous tiles independently of the
// number of CPU cores on the host. The pool is reused for the whole session.
const WORKERS: usize = 4;

/// A prepared fit head. It can be reused across Develop slider requests.
pub struct PreviewHead(WorkingImage);

impl PreviewHead {
    /// Attach a result already reduced to this head's camera dimensions.
    pub fn set_ai_plate(&mut self, renderer: &CpuRenderer, plate: AiPlate) -> bool {
        renderer.set_ai_plate(&mut self.0, Some(plate))
    }

    /// Bind neutral gains for reduced AI Amount and manual NR on the Fit grid.
    pub fn set_ai_neutral_gains(&mut self, raw: &DecodedRaw) {
        self.0.ai_wb = Some(super::ai::neutral_gains(raw));
    }

    pub fn dimensions(&self) -> (usize, usize) {
        (self.0.width, self.0.height)
    }

    pub fn matches_settings(&self, raw: &DecodedRaw, settings: &DevelopSettings) -> bool {
        self.0.matches_demosaic(raw, settings)
    }
}

/// Whole-photo preview with hard caps on the working dimensions, and a
/// dedicated pool for bounded demosaic and tail scratch. The input RAW,
/// caller-held heads, rendered outputs and edit data are independent costs.
/// Mutable methods serialize work within a preview session.
/// This API does not allocate a full-resolution camera plane to produce a
/// smaller preview. The export and native-window render APIs are separate.
pub struct BoundedPreview {
    max_dim: usize,
    max_pixels: usize,
    pool: ThreadPool,
}

impl BoundedPreview {
    /// `max_dim` and `max_pixels` must both be positive. Dimensions are in
    /// sensor-oriented working pixels, before crop and orientation.
    pub fn new(max_dim: usize, max_pixels: usize) -> Result<Self> {
        if max_dim == 0 || max_pixels == 0 {
            return Err(CoreError::Decode("Preview limits must be positive".into()));
        }
        let workers = std::thread::available_parallelism().map_or(1, usize::from);
        let pool = ThreadPoolBuilder::new()
            .num_threads(workers.min(WORKERS))
            .thread_name(|i| format!("bounded-preview-{i}"))
            .build()
            .map_err(|error| CoreError::Decode(error.to_string()))?;
        Ok(Self {
            max_dim,
            max_pixels,
            pool,
        })
    }

    /// Preserve the ordinary fit long-side scale and increase its integer
    /// reduction if the total working pixels would exceed the cap.
    pub fn params(&self, raw: &DecodedRaw) -> RenderParams {
        let (_, _, width, height) = roi(raw);
        let mut low = RenderParams::for_max_dim(raw, self.max_dim).downsample;
        let mut high = width.max(height).max(low);
        while low < high {
            let mid = low + (high - low) / 2;
            let pixels = (width / mid).max(1).saturating_mul((height / mid).max(1));
            if pixels <= self.max_pixels {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        RenderParams {
            downsample: low,
            region: None,
        }
    }

    pub fn prepare(
        &mut self,
        renderer: &CpuRenderer,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<PreviewHead> {
        self.pool.install(|| {
            renderer
                .working_image_for_settings(raw, &self.params(raw), settings, cancel)
                .map(PreviewHead)
        })
    }

    /// An additional 2x reduction for transient interaction. Reuse the
    /// already-reconstructed camera samples when possible. Pass the same
    /// RAW and reconstruction settings as used to prepare the head.
    pub fn reduced(
        &mut self,
        renderer: &CpuRenderer,
        head: &PreviewHead,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<PreviewHead> {
        if is_cancelled(cancel)
            || settings.ai_denoise.requested()
            || !head.0.matches_demosaic(raw, settings)
        {
            return None;
        }
        let scale = head
            .0
            .downsample
            .checked_mul(2)?
            .max(self.params(raw).downsample);
        self.pool.install(|| {
            head.0
                .zoom_background(scale, cancel)
                .map(|(_, head)| head)
                .or_else(|| {
                    renderer.working_image_for_settings(
                        raw,
                        &RenderParams {
                            downsample: scale,
                            region: None,
                        },
                        settings,
                        cancel,
                    )
                })
                .map(PreviewHead)
        })
    }

    /// Render exact coverage alongside the bounded Fit image.
    pub fn render_with_mask(
        &mut self,
        renderer: &CpuRenderer,
        head: &PreviewHead,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        index: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<super::MaskPreview>> {
        self.render_with_mask_output(renderer, head, raw, settings, (index, None), cancel)
    }

    /// Render exact coverage and the optional display conversion in the same bounded pool.
    pub fn render_with_mask_output(
        &mut self,
        renderer: &CpuRenderer,
        head: &PreviewHead,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        (index, output): (usize, Option<&super::OutputTransform<'_>>),
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<super::MaskPreview>> {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        self.validate_head(head, raw, settings)?;
        self.pool.install(|| {
            super::render_mask_preview(renderer, &head.0, raw, settings, index, output, cancel)
        })
    }

    /// Produce bounded original sRGB and proof images with the same geometry.
    pub fn render_pair(
        &mut self,
        renderer: &CpuRenderer,
        head: &PreviewHead,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        output: &super::OutputTransform<'_>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<(RenderedImage, RenderedImage)>> {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        self.validate_head(head, raw, settings)?;
        self.pool.install(|| {
            super::render_preview_pair(renderer, &head.0, raw, settings, None, output, cancel)
        })
    }

    /// Render against the same RAW and reconstruction settings used to
    /// prepare the head. Re-prepare after changing reconstruction settings.
    pub fn render(
        &mut self,
        renderer: &CpuRenderer,
        head: &PreviewHead,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<RenderedImage>> {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        self.validate_head(head, raw, settings)?;
        self.pool
            .install(|| renderer.render_working_checked(&head.0, raw, settings, cancel))
    }

    fn validate_head(
        &self,
        head: &PreviewHead,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
    ) -> Result<()> {
        let (width, height) = head.dimensions();
        if width.max(height) > self.max_dim || width.saturating_mul(height) > self.max_pixels {
            return Err(CoreError::Decode("Preview head exceeds size limits".into()));
        }
        if settings.ai_denoise.requested() && head.0.ai_plate.is_none() {
            return Err(CoreError::Decode("AI denoise result is unavailable".into()));
        }
        if !head.0.matches_demosaic(raw, settings) {
            return Err(CoreError::Decode("Preview head needs to be rebuilt".into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::synth_raw;

    #[test]
    fn sizing_and_reconstruction_identity_are_checked() {
        let renderer = CpuRenderer::default();
        let raw = synth_raw(143, 97, 4095, [1.9, 1., 1.2, 1.], None, |x, y| {
            ((x + y * 11) % 2048) as u16
        });
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        assert!(BoundedPreview::new(0, 10).is_err());
        assert!(BoundedPreview::new(10, 0).is_err());
        let mut preview = BoundedPreview::new(100, 2_000).unwrap();
        assert_eq!(preview.params(&raw).downsample, 3);
        let head = preview.prepare(&renderer, &raw, &settings, None).unwrap();
        assert_eq!(head.dimensions(), (47, 32));
        let reduced = preview
            .reduced(&renderer, &head, &raw, &settings, None)
            .unwrap();
        assert_eq!(reduced.dimensions(), (23, 16));
        let cancel = AtomicBool::new(true);
        assert!(preview
            .prepare(&renderer, &raw, &settings, Some(&cancel))
            .is_none());
        assert!(preview
            .render(&renderer, &head, &raw, &settings, Some(&cancel))
            .unwrap()
            .is_none());
        let mut smaller = BoundedPreview::new(40, 1000).unwrap();
        assert!(smaller
            .render(&renderer, &head, &raw, &settings, None)
            .is_err());
        settings.set_edge_demosaic(false);
        assert!(preview
            .reduced(&renderer, &head, &raw, &settings, None)
            .is_none());
        assert!(preview
            .render(&renderer, &head, &raw, &settings, None)
            .is_err());
    }
    #[test]
    fn range_coverage_matches_exact_fit_pixels_within_bounds() {
        use crate::develop::{Mask, MaskGeometry, RangeMask};
        let renderer = CpuRenderer::default();
        let raw = synth_raw(143, 97, 4095, [1., 1., 1., 1.], None, |x, _| {
            (x * 28) as u16
        });
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        let mut mask = Mask::from_geometry(MaskGeometry::Rect {
            min: [0., 0.],
            max: [1., 1.],
            feather: 0.,
        });
        mask.components[0].range = Some(RangeMask {
            low: 0.4,
            high: 0.7,
            feather: 0.,
            ..Default::default()
        });
        settings.masks.push(mask);
        let mut preview = BoundedPreview::new(100, 2000).unwrap();
        let head = preview.prepare(&renderer, &raw, &settings, None).unwrap();
        let selected = preview
            .render_with_mask(&renderer, &head, &raw, &settings, 0, None)
            .unwrap()
            .unwrap();
        let ordinary = preview
            .render(&renderer, &head, &raw, &settings, None)
            .unwrap()
            .unwrap();
        assert_eq!(selected.image, ordinary);
        assert_eq!(
            (selected.coverage.width, selected.coverage.height),
            (ordinary.width, ordinary.height)
        );
        assert!(selected.coverage.coverage.iter().any(|&x| x > 0.9));
        assert!(selected.coverage.coverage.iter().any(|&x| x < 0.1));
        assert!(selected.coverage.width * selected.coverage.height <= 2000);
    }

    #[test]
    fn proof_pair_preserves_unconverted_fit_and_selected_mask_after_crop() {
        use crate::develop::{Mask, MaskGeometry};
        let renderer = CpuRenderer::default();
        let raw = synth_raw(143, 97, 4095, [1.9, 1., 1.2, 1.], None, |x, y| {
            ((x * 17 + y * 31) % 2048) as u16
        });
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        settings.crop = Some(crate::Crop {
            x: 0.1,
            y: 0.12,
            width: 0.75,
            height: 0.7,
            angle: 4.,
        });
        settings.masks.push(Mask::from_geometry(MaskGeometry::Rect {
            min: [0.1, 0.2],
            max: [0.6, 0.7],
            feather: 0.1,
        }));
        let mut preview = BoundedPreview::new(100, 2000).unwrap();
        let head = preview.prepare(&renderer, &raw, &settings, None).unwrap();
        let convert = |source: &[f32], destination: &mut [f32]| {
            for (s, d) in source.iter().zip(destination) {
                *d = s * 0.4;
            }
            Ok(())
        };
        let ordinary = preview
            .render_with_mask(&renderer, &head, &raw, &settings, 0, None)
            .unwrap()
            .unwrap();
        let profiled = preview
            .render_with_mask_output(&renderer, &head, &raw, &settings, (0, Some(&convert)), None)
            .unwrap()
            .unwrap();
        let (original, proof) = preview
            .render_pair(&renderer, &head, &raw, &settings, &convert, None)
            .unwrap()
            .unwrap();
        assert_eq!(ordinary.image, original);
        assert_eq!(profiled.image, original);
        assert_eq!(profiled.screen.unwrap(), proof);
        assert_eq!(ordinary.coverage.coverage, profiled.coverage.coverage);
        assert_ne!(proof.rgba, original.rgba);
        let cancel = AtomicBool::new(true);
        assert!(preview
            .render_pair(&renderer, &head, &raw, &settings, &convert, Some(&cancel))
            .unwrap()
            .is_none());
    }

    #[test]
    fn requested_ai_requires_a_matching_plate_and_disables_unplated_reduction() {
        let renderer = CpuRenderer::default();
        let raw = synth_raw(143, 97, 4095, [1.9, 1., 1.2, 1.], None, |x, y| {
            ((x + y * 11) % 2048) as u16
        });
        let mut settings = DevelopSettings::default();
        settings.upgrade_process();
        settings.ai_denoise.enabled = true;
        settings.ai_denoise.amount = 100.;
        let mut preview = BoundedPreview::new(100, 2000).unwrap();
        let mut head = preview.prepare(&renderer, &raw, &settings, None).unwrap();
        assert!(preview
            .render(&renderer, &head, &raw, &settings, None)
            .is_err());
        assert!(!head.set_ai_plate(&renderer, AiPlate::new(1, 1, vec![[100; 3]]).unwrap()));
        let (w, h) = head.dimensions();
        assert!(head.set_ai_plate(
            &renderer,
            AiPlate::new(w, h, vec![[100; 3]; w * h]).unwrap()
        ));
        let result = preview
            .render(&renderer, &head, &raw, &settings, None)
            .unwrap()
            .unwrap();
        assert!(!result.rgba.is_empty());
        assert!(preview
            .reduced(&renderer, &head, &raw, &settings, None)
            .is_none());
    }
}
