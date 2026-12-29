//! V2 sharpening on display RGB before quantization.
//! Local edits are ordered and feed the global pass, including its overlay.
use super::*;
use crate::develop::{uses_v2_0, Sharpen};

#[path = "float_sharpen_response.rs"]
mod response;

pub(super) const MIN_SIGMA: f32 = 0.5;
const ROWS: usize = 128;

pub(super) fn radius(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.5, 3.)
    } else {
        LOCAL_SHARPEN_RADIUS
    }
}

/// `scale` narrows the detail blur relative to the requested radius.
fn resolve(
    mut sh: Sharpen,
    scale: f32,
    calib: &Calibration,
    working: &WorkingImage,
) -> Option<SharpenPass> {
    sh.amount = sh.amount.clamp(0., 150.);
    sh.radius = radius(sh.radius);
    if !sh.detail.is_finite() {
        sh.detail = LOCAL_SHARPEN_DETAIL;
    }
    let mut pass = SharpenPass::resolve(&sh, calib, working)?;
    pass.sigma *= scale;
    // A sampled Gaussian rapidly becomes a point below half a preview
    // pixel. Instead blend with identity to scale its second moment with
    // the square of the requested radius, without a zoom-dependent cutoff.
    if pass.sigma < MIN_SIGMA {
        pass.gain *= (pass.sigma / MIN_SIGMA).powi(2);
        pass.sigma = MIN_SIGMA;
    }
    Some(pass)
}

fn sigma_scale(settings: &DevelopSettings) -> f32 {
    if uses_v2_0(settings) {
        1.
    } else {
        response::SIGMA
    }
}

fn global(
    settings: &DevelopSettings,
    calib: &Calibration,
    working: &WorkingImage,
) -> Option<SharpenPass> {
    resolve(settings.sharpen, sigma_scale(settings), calib, working)
}

/// Pack the two blur kernels and calibrated response for an unmasked
/// Precision preview. An absent global pass has zero gain.
pub(super) fn preview(
    settings: &DevelopSettings,
    raw: &DecodedRaw,
    calib: &Calibration,
    working: &WorkingImage,
) -> impl Iterator<Item = f32> {
    let camera = if raw.metadata.cfa_dims() == (6, 6) {
        response::XTRANS
    } else {
        1.
    };
    let (sigma, gain, detail) = global(settings, calib, working).map_or((MIN_SIGMA, 0., 0.), |p| {
        (p.sigma, p.gain * camera, p.detail)
    });
    let inner = blur::kernel(sigma);
    let outer = blur::kernel(sigma * response::AROUND);
    [(inner.len() / 2) as f32, (outer.len() / 2) as f32]
        .into_iter()
        .chain(response::parameters(gain, detail))
        .chain(inner)
        .chain(outer)
}

pub(super) fn local(
    settings: &DevelopSettings,
    amount: f32,
    calib: &Calibration,
    working: &WorkingImage,
) -> Option<SharpenPass> {
    resolve(
        Sharpen {
            amount: amount.clamp(0., 100.),
            radius: LOCAL_SHARPEN_RADIUS,
            detail: LOCAL_SHARPEN_DETAIL,
            masking: 0.,
        },
        sigma_scale(settings),
        calib,
        working,
    )
}

/// Neighbors that Precision needs on each side: first to find detail, then to
/// compare it with the detail around it. The edge mask needs fewer, because it
/// reads one blur at the full Radius and one more pixel.
fn detail_reach(sigma: f32) -> usize {
    gaussian_half_width(sigma) + gaussian_half_width(sigma * response::AROUND)
}

/// Each local pass reads the output of its predecessor. Region padding must
/// account for the complete chain, even when a mask ends just outside a tile.
pub(super) fn support(s: &DevelopSettings, downsample: usize) -> usize {
    if uses_v2_0(s) {
        return v2_0::sharpen::support(s, downsample);
    }
    let widest = |r: f32| (r / downsample.max(1) as f32).max(MIN_SIGMA / response::SIGMA);
    let reach = |r: f32| detail_reach(widest(r) * response::SIGMA);
    let global = if s.sharpen.amount > 0. {
        reach(radius(s.sharpen.radius))
    } else {
        0
    };
    let count = s
        .masks
        .iter()
        .filter(|m| m.opacity > 0. && m.adjustments.sharpness > 0.)
        .count();
    global + count * reach(LOCAL_SHARPEN_RADIUS)
}

/// Standard keeps the existing gain, knee, preview cut-off and endpoint
/// protection. Precision follows Lightroom's measured response (#715).
#[derive(Clone, Copy, PartialEq)]
enum Response {
    Standard,
    /// `camera` is the sensor's strength.
    Precision {
        camera: f32,
    },
    /// Precision of V2.0, limited by the noise expected after reduction.
    V2_0 {
        noise: f32,
    },
}

pub(super) struct SharpenPlan {
    global: Option<SharpenPass>,
    overlay: bool,
    response: Response,
}

pub(super) fn plan(
    settings: &DevelopSettings,
    raw: &DecodedRaw,
    calib: &Calibration,
    working: &WorkingImage,
    locals: &[LocalPass<'_>],
    overlay: bool,
) -> Option<SharpenPlan> {
    let precision = settings.uses_float_sharpen();
    let standard = settings.bounded_sharpen && smooth_low_bit_edges(settings, raw);
    if !precision && !standard {
        return None;
    }
    let (global, response) = if precision {
        let xtrans = raw.metadata.cfa_dims() == (6, 6);
        let camera = if xtrans { response::XTRANS } else { 1. };
        let response = if uses_v2_0(settings) {
            let noise = v2_0::sharpen::post_nr_noise_sigma(settings, raw, working);
            Response::V2_0 { noise }
        } else {
            Response::Precision { camera }
        };
        (global(settings, calib, working), response)
    } else if overlay {
        (
            SharpenPass::for_mask(settings, calib, working),
            Response::Standard,
        )
    } else {
        (
            SharpenPass::for_render(settings, calib, working),
            Response::Standard,
        )
    };
    (overlay || global.is_some() || locals.iter().any(|p| p.sharpen.is_some())).then_some(
        SharpenPlan {
            global,
            overlay,
            response,
        },
    )
}

type Pixel = [f32; 3];

pub(super) struct Strip {
    pub(super) width: usize,
    pub(super) start: usize,
    pub(super) pixels: Vec<Pixel>,
}

impl Strip {
    fn apply(
        &mut self,
        pass: &SharpenPass,
        response: Response,
        local: Option<&LocalPass<'_>>,
        overlay: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        if let Response::V2_0 { noise } = response {
            return v2_0::sharpen::apply(self, pass, noise, local, overlay, cancel);
        }
        let w = self.width;
        let h = self.pixels.len() / w;
        let luma: Vec<f32> = self
            .pixels
            .par_iter()
            .map(|&[r, g, b]| 0.2126 * r + 0.7152 * g + 0.0722 * b)
            .collect();
        let blurred = gaussian_blur(&luma, w, h, pass.sigma, cancel)?;
        let weights = match (pass.mask_threshold, response) {
            // Find edges at the full Radius. The narrower detail blur would
            // take noise for edges.
            (Some(t), Response::Precision { .. }) => {
                let edges = gaussian_blur(&luma, w, h, pass.sigma / response::SIGMA, cancel)?;
                Some(pass.mask_weights(&edges, w, h, t, cancel)?)
            }
            (Some(t), _) => Some(pass.mask_weights(&blurred, w, h, t, cancel)?),
            (None, _) => None,
        };
        // The mean square of the detail around each pixel.
        let around = if overlay || response == Response::Standard {
            Vec::new()
        } else {
            let square: Vec<f32> = luma
                .par_iter()
                .zip(&blurred)
                .map(|(l, b)| (l - b) * (l - b))
                .collect();
            gaussian_blur(&square, w, h, pass.sigma * response::AROUND, cancel)?
        };
        self.pixels
            .par_chunks_mut(w)
            .enumerate()
            .try_for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (x, rgb) in row.iter_mut().enumerate() {
                    let i = y * w + x;
                    let mask = weights.as_ref().map_or(1., |m| m[i]);
                    if overlay {
                        *rgb = [mask; 3];
                        continue;
                    }
                    let coverage = local.map_or(1., |p| p.coverage[self.start * w + i] * p.opacity);
                    let hp = luma[i] - blurred[i];
                    if mask <= 0. || coverage <= 0. || hp.abs() < 1e-6 {
                        continue;
                    }
                    match response {
                        Response::V2_0 { .. } => {}
                        Response::Standard => {
                            // Sharpen the unrounded luma and mix the bounded
                            // result through the mask before quantizing once.
                            let min = rgb.iter().copied().fold(1., f32::min);
                            let max = rgb.iter().copied().fold(0., f32::max);
                            let soft = hp / (1. + hp.abs() / pass.knee);
                            let high = soft + (hp - soft) * pass.detail;
                            let delta = pass.gain * mask * high;
                            let lower = (1. / 255. - min).min(0.);
                            let upper = (254. / 255. - max).max(0.);
                            let d = coverage * delta.max(lower).min(upper);
                            *rgb = rgb.map(|c| c + d);
                        }
                        Response::Precision { camera } => {
                            let gain = pass.gain * mask * coverage * camera;
                            let d = response::delta(hp, around[i], blurred[i], gain, pass.detail);
                            *rgb = response::apply(*rgb, luma[i], d);
                        }
                    }
                }
                Some(())
            })
    }
}

/// Use overlapping strips to bound temporary RGB, luma, blur and mask
/// storage on high-resolution exports. The pixel closure uses whole-head
/// coordinates, including for NR, range masks and the extra rows.
pub(super) fn render(
    working: &WorkingImage,
    locals: &[LocalPass<'_>],
    plan: SharpenPlan,
    pixel: impl Fn(usize, usize) -> Pixel + Sync,
    mut output: output::Target<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    let SharpenPlan {
        global,
        overlay,
        response,
    } = plan;
    let (width, height) = (working.width, working.height);
    if is_cancelled(cancel) {
        return Ok(None);
    }
    if overlay && global.as_ref().is_none_or(|s| s.mask_threshold.is_none()) {
        let value = if global.is_some() { 255 } else { 0 };
        return Ok(Some(RenderedImage {
            width,
            height,
            rgba: [value, value, value, 255].repeat(width * height),
        }));
    }
    let local_passes: Vec<_> = locals
        .iter()
        .filter_map(|l| l.sharpen.as_ref().map(|s| (l, s)))
        .collect();
    let reach = |pass: &SharpenPass| match response {
        Response::Standard => {
            gaussian_half_width(pass.sigma) + usize::from(pass.mask_threshold.is_some())
        }
        Response::Precision { .. } => detail_reach(pass.sigma),
        Response::V2_0 { .. } => v2_0::sharpen::reach(pass.sigma),
    };
    let pad = global.as_ref().map_or(0, reach)
        + local_passes.iter().map(|(_, p)| reach(p)).sum::<usize>();
    let mut rgba = vec![0; 4 * width * height];
    for top in (0..height).step_by(ROWS) {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        let bottom = (top + ROWS).min(height);
        let start = top.saturating_sub(pad);
        let end = (bottom + pad).min(height);
        let mut strip = Strip {
            width,
            start,
            pixels: vec![[0.; 3]; (end - start) * width],
        };
        let filled = strip
            .pixels
            .par_chunks_mut(width)
            .enumerate()
            .try_for_each(|(y, row)| {
                if is_cancelled(cancel) {
                    return None;
                }
                for (x, p) in row.iter_mut().enumerate() {
                    *p = pixel(x, start + y);
                }
                Some(())
            });
        if filled.is_none() {
            return Ok(None);
        }
        for &(local, pass) in &local_passes {
            if strip
                .apply(pass, response, Some(local), false, cancel)
                .is_none()
            {
                return Ok(None);
            }
        }
        if let Some(pass) = &global {
            if strip.apply(pass, response, None, overlay, cancel).is_none() {
                return Ok(None);
            }
        }
        // Only final rows reach the transform. The halo rows overlap
        // adjacent strips and exist exclusively for sharpening support.
        let final_pixels = &strip.pixels[(top - start) * width..(bottom - start) * width];
        let convert = output.convert;
        output
            .rows(&mut rgba[4 * width * top..4 * width * bottom], width, top)
            .zip(final_pixels.par_chunks(width))
            .try_for_each_init(
                || output::Row::new(convert, width),
                |color_row, ((row, original), pixels)| {
                    if is_cancelled(cancel) {
                        return Ok(());
                    }
                    for (x, (px, &rgb)) in row.chunks_exact_mut(4).zip(pixels).enumerate() {
                        color_row.push(x, rgb, px);
                    }
                    color_row.finish(row, original)
                },
            )?;
    }
    Ok((!is_cancelled(cancel)).then_some(RenderedImage {
        width,
        height,
        rgba,
    }))
}
