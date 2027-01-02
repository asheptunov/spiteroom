//! Exact native windows supplied by an external, already-verified AI result.
use super::*;
use crate::denoise::{DenoisePlanes, NoiseModel};
use std::sync::Arc;

/// Whether a supplied AI result can use native window geometry.
pub fn supports_ai(settings: &DevelopSettings) -> bool {
    valid_crop(settings)
}

/// One source and immutable edit's native AI rendering session. The caller
/// binds the reader to the verified attachment for this exact RAW and settings.
/// The reader supplies padded, camera-relative windows, never inferred pixels.
pub trait AiWindowSource: Send {
    fn read(&mut self, region: Window, cancel: Option<&AtomicBool>) -> Result<AiPlate>;
}

/// A native renderer owns its verified source for its entire edit session.
/// The same reader is used for guide, mask references, preview and export.
pub struct AiWindowRender<S: AiWindowSource> {
    source: S,
    session: Session,
    pool: rayon::ThreadPool,
}

impl<S: AiWindowSource> AiWindowRender<S> {
    pub fn new(
        renderer: &CpuRenderer,
        raw: Arc<DecodedRaw>,
        settings: DevelopSettings,
        mut source: S,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<Self>> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(
                std::thread::available_parallelism()
                    .map_or(1, usize::from)
                    .min(4),
            )
            .build()
            .map_err(|error| CoreError::Decode(error.to_string()))?;
        let Some(session) =
            pool.install(|| Session::new(renderer, raw, settings, &mut source, cancel))?
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            source,
            session,
            pool,
        }))
    }

    pub fn render(
        &mut self,
        renderer: &CpuRenderer,
        window: Window,
        output: Option<&OutputTransform<'_>>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<RenderedImage>> {
        let session = &self.session;
        let source = &mut self.source;
        // Output transforms need to cross the same bounded worker pool as Fit.
        self.pool
            .install(|| session.render(renderer, window, source, output, cancel))
    }
}

struct Session {
    raw: Arc<DecodedRaw>,
    settings: DevelopSettings,
    noise: NoiseModel,
    guide: Option<Arc<DenoisePlanes>>,
    references: ReferenceCache,
}

impl Session {
    /// Prepare the edit-dependent whole-camera guide only for modern AI edits
    /// with global manual NR. Each 32-row band is consumed before the next.
    pub fn new(
        renderer: &CpuRenderer,
        raw: Arc<DecodedRaw>,
        settings: DevelopSettings,
        plate: &mut impl AiWindowSource,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<Self>> {
        if !settings.ai_denoise.requested() || !supports_ai(&settings) {
            return Err(CoreError::Decode("Invalid AI native edit".into()));
        }
        let frame = super::super::Frame::new(&raw);
        let noise = noise_model(&raw, &frame);
        let mut session = Self {
            raw,
            settings,
            noise,
            guide: None,
            references: Default::default(),
        };
        if ai::has_manual(&session.settings) {
            let (w, h) = camera_dimensions(&session.raw);
            let Some(mut guide) = DenoisePlanes::build_banded(
                (w, h),
                ai::neutral_gains(&session.raw),
                &renderer.calibration,
                cancel,
                |y, height| {
                    let params = RenderParams::for_region(0, y, w, height);
                    let Some(head) = session.camera(renderer, &params, plate, cancel)? else {
                        return Ok(None);
                    };
                    let qw = w.div_ceil(4);
                    let means = (0..qw * height.div_ceil(4))
                        .into_par_iter()
                        .map(|i| {
                            ai::blended_block_mean(
                                &head,
                                &session.settings,
                                (i % qw) * 4,
                                (i / qw) * 4,
                            )
                        })
                        .collect();
                    if is_cancelled(cancel) {
                        return Ok(None);
                    }
                    Ok(Some(means))
                },
            )?
            else {
                return Ok(None);
            };
            let frame = super::super::Frame::new(&session.raw);
            guide.set_noise_model(noise, v2_0::noise_model(&session.raw, &frame));
            session.guide = Some(Arc::new(guide));
        }
        Ok(Some(session))
    }

    fn camera(
        &self,
        renderer: &CpuRenderer,
        params: &RenderParams,
        plate: &mut impl AiWindowSource,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<WorkingImage>> {
        let (w, h) = camera_dimensions(&self.raw);
        let (x, y, rw, rh) = params
            .region
            .ok_or_else(|| CoreError::Decode("AI camera window missing".into()))?;
        let region = clamp_region(w, h, x, y, rw, rh);
        if region
            .2
            .checked_mul(region.3)
            .is_none_or(|n| n > 4 * 1024 * 1024)
        {
            return Err(CoreError::Decode(
                "AI camera window exceeds preview budget".into(),
            ));
        }
        let Some(mut head) =
            renderer.ai_camera_window(&self.raw, params, &self.settings, self.noise, cancel)
        else {
            return Ok(None);
        };
        let region = (
            head.origin.0 as usize,
            head.origin.1 as usize,
            head.width,
            head.height,
        );
        if !renderer.set_ai_plate(&mut head, Some(plate.read(region, cancel)?)) {
            return Err(CoreError::Decode(
                "AI result dimensions differ from native camera area".into(),
            ));
        }
        Ok(Some(head))
    }

    fn patch(
        &self,
        renderer: &CpuRenderer,
        params: &RenderParams,
        plate: &mut impl AiWindowSource,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<WorkingImage>> {
        let Some(head) = self.camera(renderer, params, plate, cancel)? else {
            return Ok(None);
        };
        if let Some(guide) = &self.guide {
            let Some(mut blended) = ai::blend_head(&head, &self.settings, cancel) else {
                return Ok(None);
            };
            blended.denoise = Some(Arc::clone(guide));
            Ok(Some(blended))
        } else {
            Ok(Some(head))
        }
    }

    pub fn render(
        &self,
        renderer: &CpuRenderer,
        window: Window,
        plate: &mut impl AiWindowSource,
        output: Option<&OutputTransform<'_>>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<RenderedImage>> {
        let plan = plan_window(&self.raw, &self.settings, window)
            .ok_or_else(|| CoreError::Decode("Invalid AI native preview window".into()))?;
        let Some(head) = self.patch(renderer, &plan.params, plate, cancel)? else {
            return Ok(None);
        };
        let pipeline = DisplayPipeline::new(&self.raw, &self.settings, renderer)?;
        let Some(references) = self.references.resolve_with(
            renderer,
            &head,
            &self.raw,
            &self.settings,
            &pipeline,
            None,
            cancel,
            |params| self.patch(renderer, params, plate, cancel),
        )?
        else {
            return Ok(None);
        };
        let Some(image) = develop_display_with_references(
            &head,
            &self.raw,
            &self.settings,
            &pipeline,
            false,
            output::Target::single(output),
            Some(&references),
            cancel,
        )?
        else {
            return Ok(None);
        };
        Ok(plan.finish(image, window, cancel))
    }
}
