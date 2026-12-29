//! Keep one verified Camera recipe on the display device for Exposure drags.
//! Prime it after a settled request goes quiet. Nothing waits for a GPU to
//! become ready, and release, export and managed display always use the CPU.
use super::*;
use crate::{
    graphics::{self, PreviewStatus},
    preview_compute::{Pipeline, Sweep},
};
use eframe::wgpu;
use rpe_core::{
    render::exposure_preview::{ExposureGain, ExposurePreview},
    Orientation,
};
use std::sync::{OnceLock, Weak};

struct Graphics {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: OnceLock<Result<Pipeline, String>>,

    #[cfg(test)]
    verified: AtomicBool,
    #[cfg(test)]
    draws: std::sync::atomic::AtomicUsize,
}

fn slot() -> egui::Id {
    egui::Id::new("Develop preview device")
}

pub(crate) fn install_gpu(cc: &eframe::CreationContext<'_>) {
    if let Some(display) = &cc.wgpu_render_state {
        install(&cc.egui_ctx, display.device.clone(), display.queue.clone());
    }
}

fn install(ctx: &Context, device: wgpu::Device, queue: wgpu::Queue) {
    let shared = Arc::new(Graphics {
        device,
        queue,
        pipeline: OnceLock::new(),

        #[cfg(test)]
        verified: AtomicBool::new(false),
        #[cfg(test)]
        draws: std::sync::atomic::AtomicUsize::new(0),
    });
    ctx.data_mut(|d| d.insert_temp(slot(), shared));
}

fn eligible(req: &Request) -> bool {
    req.screen.is_none()
        && !req.sharpen_mask
        && req.mask_overlay.is_none()
        && req.settings.creative_look.is_none()
        && ExposurePreview::supports(&req.settings)
}

// The worker resolves a fresh default calibration for every built-in Camera
// request. DCP and creative looks are ineligible. Never key by path alone:
// relinking or replacing the file can keep the asset and version unchanged.
struct Key {
    source: Weak<DecodedRaw>,
    scale: usize,
    recipe: DevelopSettings,
}

impl Key {
    fn matches(&self, raw: &Arc<DecodedRaw>, scale: usize, edit: &DevelopSettings) -> bool {
        if self.scale != scale || !self.source.ptr_eq(&Arc::downgrade(raw)) {
            return false;
        }
        let mut recipe = edit.clone();
        recipe.edge_demosaic = false;
        recipe.exposure = self.recipe.exposure;
        recipe == self.recipe
    }
}

struct Resident {
    key: Key,
    gain: ExposureGain,
    sweep: Sweep,
    width: usize,
    height: usize,
}

impl Resident {
    fn draw(
        &mut self,
        graphics: &Graphics,
        pipeline: &Pipeline,
        raw: &DecodedRaw,
        ev: f32,
    ) -> Result<RenderedImage, String> {
        let (rgba, _) = self.sweep.render(
            &graphics.device,
            &graphics.queue,
            pipeline,
            self.gain.gain(raw, ev),
        )?;
        let orientation = raw
            .metadata
            .orientation
            .then(self.key.recipe.orientation.unwrap_or(Orientation::Normal));
        if rgba.len() != self.width * self.height * 4 {
            return Err("Unexpected GPU preview size".into());
        }
        let (rgba, width, height) = if orientation == Orientation::Normal {
            (rgba, self.width, self.height)
        } else {
            rpe_core::geometry::apply_orientation(&rgba, self.width, self.height, orientation)
        };
        Ok(RenderedImage {
            rgba,
            width,
            height,
        })
    }
}

/// Reject a broken driver, a shader mismatch or a different color pipeline
/// before displaying any result. Rounding around LUT and byte boundaries can
/// differ by one or two codes. Keep the overall error below 0.01 code/channel.
fn agrees(reference: &RenderedImage, actual: &RenderedImage) -> bool {
    if (reference.width, reference.height, reference.rgba.len())
        != (actual.width, actual.height, actual.rgba.len())
        || reference.rgba.is_empty()
    {
        return false;
    }
    let mut error = 0u64;
    for (a, b) in reference
        .rgba
        .chunks_exact(4)
        .zip(actual.rgba.chunks_exact(4))
    {
        if a[3] != b[3] {
            return false;
        }
        for k in 0..3 {
            let diff = a[k].abs_diff(b[k]);
            if diff > 2 {
                return false;
            }
            error += u64::from(diff);
        }
    }
    error * 100 <= (reference.rgba.len() / 4 * 3) as u64
}

fn prepare(
    graphics: &Graphics,
    pipeline: &Pipeline,
    raw: &Arc<DecodedRaw>,
    scale: usize,
    req: &Request,
) -> Result<Option<Resident>, String> {
    let mut recipe = req.settings.clone();
    recipe.edge_demosaic = false;
    let cpu = CpuRenderer::default();
    let params = RenderParams {
        downsample: scale,
        region: None,
    };
    let cancel = Some(req.cancel.as_ref());
    let Some(head) = cpu.working_image_for_settings(raw, &params, &recipe, cancel) else {
        return Ok(None);
    };
    let Some(data) = ExposurePreview::prepare(&cpu, &head, raw, &recipe, cancel) else {
        return Ok(None);
    };
    let Some(reference) = cpu.render_working(&head, raw, &recipe, cancel) else {
        return Ok(None);
    };
    if req.cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let mut resident = Resident {
        sweep: Sweep::new(&graphics.device, &graphics.queue, pipeline, &data)?,
        gain: data.into_gain(),
        key: Key {
            source: Arc::downgrade(raw),
            scale,
            recipe,
        },
        width: head.width,
        height: head.height,
    };
    if req.cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let actual = resident.draw(graphics, pipeline, raw, req.settings.exposure)?;
    if !agrees(&reference, &actual) {
        return Err("Exposure preview failed the CPU comparison".into());
    }
    Ok(Some(resident))
}

#[derive(Default)]
pub(super) struct Preview {
    pending: Option<usize>,
    pub(super) comparison: bool,
    building: Option<thread::JoinHandle<Result<Option<Resident>, String>>>,
    resident: Option<Resident>,
}

impl Preview {
    pub(super) fn schedule(&mut self, proxy: usize) {
        self.pending = Some(proxy);
    }

    fn failed(&mut self, ctx: &Context, error: &str) {
        self.resident = None;
        crate::logging::log_line(format!("Falling back to CPU previews: {error}"));
        graphics::report_preview(ctx, PreviewStatus::Failed);
    }

    // Only join a completed task. In particular, never leave a new drag or
    // release waiting behind shader compilation or a validation readback.
    fn collect(&mut self, ctx: &Context) {
        if !self
            .building
            .as_ref()
            .is_some_and(thread::JoinHandle::is_finished)
        {
            return;
        }
        let job = self.building.take().unwrap();
        match job.join() {
            Ok(Ok(result)) => self.resident = result,
            Ok(Err(error)) => self.failed(ctx, &error),
            Err(_) => self.failed(ctx, "GPU preparation stopped"),
        }
    }

    pub(super) fn idle(
        &mut self,
        ctx: &Context,
        req: &Request,
        decoded: &Option<(AssetId, PathBuf, Arc<DecodedRaw>)>,
    ) {
        self.collect(ctx);
        if self.comparison || self.building.is_some() {
            return;
        }
        let Some(proxy) = self.pending.take() else {
            return;
        };
        let Some((_, _, raw)) = decoded else { return };
        if req.motion == motion::Phase::Drag || req.cancel.load(Ordering::Relaxed) || !eligible(req)
        {
            self.resident = None;
            return;
        }
        let Some(shared) = ctx.data(|d| d.get_temp::<Arc<Graphics>>(slot())) else {
            return;
        };
        if !graphics::preview_enabled(ctx) {
            // A switch from CPU to Auto can happen without a new photo edit.
            self.pending = Some(proxy);
            self.resident = None;
            return;
        }
        let scale = motion::drag_scale(raw, proxy);
        if self
            .resident
            .as_ref()
            .is_some_and(|r| r.key.matches(raw, scale, &req.settings))
        {
            return;
        }
        self.resident = None;
        let raw = Arc::clone(raw);
        let req = req.clone();
        let task = thread::Builder::new()
            .name("preview preparation".into())
            .spawn(move || {
                let pipeline = shared
                    .pipeline
                    .get_or_init(|| Pipeline::new(&shared.device))
                    .as_ref()
                    .map_err(Clone::clone)?;
                if req.cancel.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let prepared = prepare(&shared, pipeline, &raw, scale, &req);
                if req.cancel.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                #[cfg(test)]
                shared
                    .verified
                    .store(matches!(prepared, Ok(Some(_))), Ordering::Release);
                prepared
            });
        match task {
            Ok(job) => self.building = Some(job),
            Err(error) => self.failed(ctx, &error.to_string()),
        }
    }
    pub(super) fn drag(
        &mut self,
        ctx: &Context,
        req: &Request,
        raw: &Arc<DecodedRaw>,
        scale: usize,
    ) -> Option<RenderedImage> {
        if req.motion != motion::Phase::Drag
            || req.cancel.load(Ordering::Relaxed)
            || !graphics::preview_enabled(ctx)
        {
            return None;
        }
        self.collect(ctx);
        let Some(resident) = self
            .resident
            .as_mut()
            .filter(|r| eligible(req) && r.key.matches(raw, scale, &req.settings))
        else {
            graphics::report_preview(ctx, PreviewStatus::Cpu);
            return None;
        };
        let shared = ctx.data(|d| d.get_temp::<Arc<Graphics>>(slot()))?;
        let pipeline = shared.pipeline.get()?.as_ref().ok()?;
        match resident.draw(&shared, pipeline, raw, req.settings.exposure) {
            Ok(image) if !req.cancel.load(Ordering::Relaxed) => {
                #[cfg(test)]
                shared.draws.fetch_add(1, Ordering::Relaxed);
                graphics::report_preview(ctx, PreviewStatus::Gpu);
                Some(image)
            }
            Ok(_) => None,
            Err(error) => {
                self.failed(ctx, &error);
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "develop_preview_gpu_tests.rs"]
pub(in crate::develop_preview) mod tests;
