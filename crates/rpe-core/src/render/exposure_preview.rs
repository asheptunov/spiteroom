//! Exposure-only compute for the temporary Camera preview.
//! The CPU resolves RAW reconstruction, noise reduction, highlight repair,
//! white balance and the camera look. Only the gain changes during a sweep.
//! Use the CPU for the settled image and for any edit outside this subset.

use super::*;

/// The compute kernel consumes the packed source, look and exposure gain and writes RGBA8.
pub const SHADER: &str = include_str!("exposure_preview.wgsl");

/// Prepared for one immutable RAW, reconstruction and recipe except Exposure.
/// Discard on *any* other change. Never use for the final render or export.
pub struct ExposurePreview {
    /// One white-balanced camera RGB triple per pixel, little-endian floats.
    pub source: Vec<u8>,
    /// See the WGSL Look structure for the packing of the color and detail parameters.
    pub look: Vec<u8>,
    gain: ExposureGain,
    sharpen: bool,
}

/// Small CPU state to keep after uploading a preview.
#[derive(Clone, Copy)]
pub struct ExposureGain(f32);

impl ExposureGain {
    /// Match the DNG compensation and camera baseline on every edit.
    pub fn gain(&self, raw: &DecodedRaw, exposure: f32) -> f32 {
        raw.display_gain(Profile::Camera, self.0 + exposure)
    }
}

impl ExposurePreview {
    /// Orientation is applied by the caller after readback. Spatial
    /// adjustments, extra color passes and legacy detail use the CPU.
    pub fn supports(edit: &DevelopSettings) -> bool {
        edit.process_version == ProcessVersion::V2
            && !crate::develop::uses_v2_0(edit)
            && edit.profile == Profile::Camera
            && camera_white::enabled(edit)
            && edit.creative_look.is_none()
            && !edit.ai_denoise.enabled
            && edit.masks.is_empty()
            && edit.crop.is_none()
            && edit.dehaze == 0.
            && edit.highlights == 0.
            && edit.shadows == 0.
            && edit.vibrance == 0.
            && edit.saturation == 0.
            && edit.color_grade.is_identity()
            && edit.exposure.is_finite()
            && (edit.sharpen.amount == 0.
                || (edit.uses_float_sharpen()
                    && edit.sharpen.masking == 0.
                    && edit.sharpen.amount.is_finite()))
    }

    /// Reject unsupported edits, full-size heads and cancelled preparations.
    pub fn prepare(
        cpu: &CpuRenderer,
        head: &WorkingImage,
        raw: &DecodedRaw,
        edit: &DevelopSettings,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        if is_cancelled(cancel)
            || head.downsample <= 1
            || head.width.max(head.height) > 1600
            || head.full_dims != (head.width, head.height)
            || !head.matches_demosaic(raw, edit)
            || head.ai_plate.is_some()
            || head.width == 0
            || head.height == 0
            || !Self::supports(edit)
        {
            return None;
        }
        let display = DisplayPipeline::new(raw, edit, cpu).ok()?;
        if display.grade.is_some()
            || display.dcp.is_some()
            || display.working_space != color::WorkingSpace::LinearSrgb
            || display.shoulder[1] <= 0.
            || !display.calib.sharpen_scale.is_finite()
        {
            return None;
        }
        let passes = mask_preview::Prepared::new(head, raw, edit, &display, None, None, cancel)?;
        if passes.haze.is_some() {
            return None;
        }
        let mut source = vec![0u8; 12 * head.cam.len()];
        source
            .par_chunks_mut(12 * head.width)
            .enumerate()
            .try_for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (x, out) in row.chunks_exact_mut(12).enumerate() {
                    let cam = passes.denoise.as_ref().map_or_else(
                        || head.cam[y * head.width + x],
                        |noise| noise.pixel(head, x, y),
                    );
                    let cam = passes.scene.as_ref().map_or(cam, |m| m.apply(x, y, cam));
                    for ((dst, c), gain) in out.chunks_exact_mut(4).zip(cam).zip(display.wb) {
                        dst.copy_from_slice(&(c * gain).to_le_bytes());
                    }
                }
                Some(())
            })?;
        let (gain, by_luma) = display
            .color_adjust
            .as_ref()
            .map_or((1., [1.; 4]), |c| (c.chroma_gain, c.chroma_by_luma));
        let look = display
            .cam2rgb
            .into_iter()
            .flatten()
            .chain(display.shoulder)
            .chain([gain])
            .chain(by_luma)
            .chain([head.width as f32, head.height as f32])
            .chain(float_sharpen::preview(edit, raw, display.calib, head))
            .chain(display.tone_lut?)
            .flat_map(f32::to_le_bytes)
            .collect();
        Some(Self {
            source,
            look,
            gain: ExposureGain(display.look_ev),
            sharpen: edit.sharpen.amount > 0.,
        })
    }

    /// Calculate the current exposure before dropping the staging data.
    pub fn gain(&self, raw: &DecodedRaw, exposure: f32) -> f32 {
        self.gain.gain(raw, exposure)
    }

    pub fn sharpening(&self) -> bool {
        self.sharpen
    }

    /// Release both staging buffers after upload.
    pub fn into_gain(self) -> ExposureGain {
        self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::synth_raw;

    #[test]
    fn exposure_preview_uses_the_camera_pipeline_before_exposure() {
        let cpu = CpuRenderer::default();
        let mut raw = synth_raw(128, 96, 4095, [2., 1., 1.5, 1.], None, |x, y| {
            ((x * 25 + y * 17) % 4096) as u16
        });
        raw.dng_baseline_ev = Some(-0.75);
        let mut edit = DevelopSettings::default();
        edit.upgrade_process();
        edit.edge_demosaic = false;
        edit.sharpen.amount = 0.;
        edit.contrast = 15.;
        let p = RenderParams::for_max_dim(&raw, 32);
        let head = cpu
            .working_image_for_settings(&raw, &p, &edit, None)
            .unwrap();
        let prepare = |s: &DevelopSettings| ExposurePreview::prepare(&cpu, &head, &raw, s, None);
        let input = prepare(&edit).unwrap();
        let floats = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
        let table: Vec<_> = input.look.chunks_exact(4).map(floats).collect();
        let lut_start = 46 + 2 * (table[18] as usize + table[19] as usize + 1);
        assert_eq!(table.len(), lut_start + TONE_LUT_SIZE);
        assert_eq!(table[16..18], [head.width as f32, head.height as f32]);
        let matrix = std::array::from_fn(|i| std::array::from_fn(|j| table[i * 3 + j]));
        for exposure in [-2., 0., 1.25] {
            edit.exposure = exposure;
            let pipeline = DisplayPipeline::new(&raw, &edit, &cpu).unwrap();
            assert_eq!(table[lut_start..], pipeline.tone_lut.unwrap());
            let gain = input.gain(&raw, exposure);
            let reference = cpu.render_working(&head, &raw, &edit, None).unwrap();
            for (cam, expected) in input
                .source
                .chunks_exact(12)
                .zip(reference.rgba.chunks_exact(4))
            {
                let camera = std::array::from_fn(|i| floats(&cam[4 * i..4 * i + 4]) * gain);
                let rgb = color::mat3_apply(&matrix, camera);
                let display = pipeline.adjust(pipeline.finish_linear(rgb, None));
                assert_eq!(display.map(|c| (255. * c + 0.5) as u8), expected[..3]);
            }
        }
        assert!(
            ExposurePreview::prepare(&cpu, &head, &raw, &edit, Some(&AtomicBool::new(true)))
                .is_none()
        );
        edit.vibrance = 10.;
        assert!(prepare(&edit).is_none());
        edit.vibrance = 0.;
        edit.sharpen.amount = 40.;
        let sharp = prepare(&edit).unwrap();
        assert!(sharp.sharpening());
        assert_eq!(sharp.source, input.source);
        assert_eq!(
            sharp.into_gain().gain(&raw, 1.),
            input.into_gain().gain(&raw, 1.)
        );
    }

    #[test]
    fn supported_edits_include_default_precision_but_exclude_spatial_and_legacy_cases() {
        let mut edit = DevelopSettings::default();
        assert!(!ExposurePreview::supports(&edit));
        edit.upgrade_process();
        assert!(ExposurePreview::supports(&edit));
        edit.orientation = Some(crate::Orientation::Rotate90);
        assert!(ExposurePreview::supports(&edit));
        let cases: [fn(&mut DevelopSettings); 9] = [
            |s: &mut DevelopSettings| s.sharpen.masking = 1.,
            |s| s.float_sharpen = false,
            |s| s.highlights = -1.,
            |s| s.dehaze = 1.,
            |s| s.saturation = 1.,
            |s| s.ai_denoise.enabled = true,
            |s| s.crop = Some(crate::Crop::default()),
            |s| s.profile = Profile::Linear,
            |s| s.color_grade.global.luma = 0.1,
        ];
        for mutate in cases {
            let mut rejected = edit.clone();
            mutate(&mut rejected);
            assert!(!ExposurePreview::supports(&rejected));
        }
    }
}
