//! Exposure-only compute experiment for the temporary Camera preview.
//! The CPU resolves RAW reconstruction, noise reduction, highlight repair,
//! white balance and the camera look. Only the gain changes during a sweep.
//! The experiment intentionally omits sharpening. Use the CPU for the settled
//! image and for any edit outside this subset.

use super::*;

/// The compute kernel consumes the three packed buffers below and writes RGBA8.
pub const SHADER: &str = include_str!("exposure_preview.wgsl");

/// Prepared for one immutable RAW, reconstruction and recipe except Exposure.
/// Discard on *any* other change. Never use for the final render or export.
pub struct ExposurePreview {
    /// One white-balanced camera RGB triple per pixel, little-endian floats.
    pub source: Vec<u8>,
    /// Three rows of the camera transform, shoulder, chroma and tone curve.
    pub look: Vec<u8>,
    look_ev: f32,
}

impl ExposurePreview {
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
            || edit.ai_denoise.enabled
            || !edit.masks.is_empty()
            || edit.process_version != ProcessVersion::V2
            || edit.profile != Profile::Camera
            || edit.dehaze != 0.
            || edit.highlights != 0.
            || edit.shadows != 0.
            || edit.vibrance != 0.
            || edit.saturation != 0.
            || edit.sharpen.amount != 0.
        {
            return None;
        }
        let display = DisplayPipeline::new(raw, edit, cpu).ok()?;
        if !display.smooth_camera_highlights || display.grade.is_some() {
            return None;
        }
        let passes = mask_preview::Prepared::new(head, raw, edit, &display, None, cancel)?;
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
            .chain(display.tone_lut?)
            .flat_map(f32::to_le_bytes)
            .collect();
        Some(Self {
            source,
            look,
            look_ev: display.look_ev,
        })
    }

    /// Match the process's DNG compensation and camera baseline on every edit.
    pub fn gain(&self, raw: &DecodedRaw, exposure: f32) -> f32 {
        raw.display_gain(Profile::Camera, self.look_ev + exposure)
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
        assert_eq!(table.len(), 16 + TONE_LUT_SIZE);
        let matrix = std::array::from_fn(|i| std::array::from_fn(|j| table[i * 3 + j]));
        for exposure in [-2., 0., 1.25] {
            edit.exposure = exposure;
            let pipeline = DisplayPipeline::new(&raw, &edit, &cpu).unwrap();
            assert_eq!(table[16..], pipeline.tone_lut.unwrap());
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
        assert!(prepare(&edit).is_none());
    }
}
