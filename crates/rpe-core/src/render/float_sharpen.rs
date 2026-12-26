//! V2 sharpening on display RGB before quantization.
//! Local edits are ordered and feed the global pass, including its overlay.
use super::*;
use crate::develop::Sharpen;

#[path = "float_sharpen_wiener.rs"]
mod wiener;

const MIN_SIGMA: f32 = 0.5;
const ROWS: usize = 128;

fn radius(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.5, 3.)
    } else {
        LOCAL_SHARPEN_RADIUS
    }
}

fn resolve(mut sh: Sharpen, calib: &Calibration, working: &WorkingImage) -> Option<SharpenPass> {
    sh.amount = sh.amount.clamp(0., 150.);
    sh.radius = radius(sh.radius);
    if !sh.detail.is_finite() {
        sh.detail = LOCAL_SHARPEN_DETAIL;
    }
    let mut pass = SharpenPass::resolve(&sh, calib, working)?;
    // A sampled Gaussian rapidly becomes a point below half a preview
    // pixel. Instead blend with identity to scale its second moment with
    // the square of the requested radius, without a zoom-dependent cutoff.
    if pass.sigma < MIN_SIGMA {
        pass.gain *= (pass.sigma / MIN_SIGMA).powi(2);
        pass.sigma = MIN_SIGMA;
    }
    Some(pass)
}

fn global(
    settings: &DevelopSettings,
    calib: &Calibration,
    working: &WorkingImage,
) -> Option<SharpenPass> {
    resolve(settings.sharpen, calib, working)
}

pub(super) fn local(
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
        calib,
        working,
    )
}

/// Each local pass reads the output of its predecessor. Region padding must
/// account for the complete chain, even when a mask ends just outside a tile.
pub(super) fn support(s: &DevelopSettings, downsample: usize) -> usize {
    let reach = |r: f32| gaussian_half_width((r / downsample.max(1) as f32).max(MIN_SIGMA));
    let prec_pad = 2 * usize::from(s.uses_float_sharpen());
    let global = if s.sharpen.amount > 0. {
        reach(radius(s.sharpen.radius)) + usize::from(s.sharpen.masking > 0.).max(prec_pad)
    } else {
        0
    };
    let count = s
        .masks
        .iter()
        .filter(|m| m.opacity > 0. && m.adjustments.sharpness > 0.)
        .count();
    global + count * (reach(LOCAL_SHARPEN_RADIUS) + prec_pad)
}

/// Standard keeps the existing gain, knee, preview cut-off and endpoint
/// protection. Precision has a noise-relative isotropic detail response and
/// local-extrema halo limit (#666).
enum Response {
    Standard,
    Precision { wiener: Box<wiener::WienerModel> },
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
    neutral_luma: impl Fn(f32) -> f32,
) -> Option<SharpenPlan> {
    let precision = settings.uses_float_sharpen();
    let standard = settings.bounded_sharpen && smooth_low_bit_edges(settings, raw);
    if !precision && !standard {
        return None;
    }
    let (global, response) = if precision {
        (
            global(settings, calib, working),
            Response::Precision {
                wiener: Box::new(wiener::WienerModel::build(
                    settings,
                    raw,
                    working,
                    neutral_luma,
                )),
            },
        )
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

struct Strip {
    width: usize,
    start: usize,
    pixels: Vec<Pixel>,
}

impl Strip {
    fn apply(
        &mut self,
        pass: &SharpenPass,
        response: &Response,
        local: Option<&LocalPass<'_>>,
        overlay: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<()> {
        let w = self.width;
        let h = self.pixels.len() / w;
        let luma: Vec<f32> = self
            .pixels
            .par_iter()
            .map(|&[r, g, b]| 0.2126 * r + 0.7152 * g + 0.0722 * b)
            .collect();
        let blurred = gaussian_blur(&luma, w, h, pass.sigma, cancel)?;
        let weights = match pass.mask_threshold {
            Some(t) => Some(pass.mask_weights(&blurred, w, h, t, cancel)?),
            None => None,
        };
        let (energy, hp_share) = match response {
            Response::Precision { wiener } if !overlay && wiener.has_noise() => (
                Some(wiener::pooled_hp_energy(&luma, &blurred, w, h)),
                wiener::hp_share(pass.sigma),
            ),
            _ => (None, 1.0),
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
                    let min = rgb.iter().copied().fold(1., f32::min);
                    let max = rgb.iter().copied().fold(0., f32::max);
                    let d = match response {
                        Response::Standard => {
                            // Sharpen the unrounded luma and mix the bounded
                            // result through the mask before quantizing once.
                            let soft = hp / (1. + hp.abs() / pass.knee);
                            let high = soft + (hp - soft) * pass.detail;
                            let delta = pass.gain * mask * high;
                            let lower = (1. / 255. - min).min(0.);
                            let upper = (254. / 255. - max).max(0.);
                            coverage * delta.max(lower).min(upper)
                        }
                        Response::Precision { wiener } => {
                            // Noise-relative isotropic sharpening bounded by the 3x3
                            // local extrema: preserves diagonal subpixel anti-aliasing
                            // (no shock plateauing) and smooth bokeh grain (#666, #676).
                            let gain = pass.gain * mask * coverage;
                            let ym = y.saturating_sub(1) * w;
                            let y0 = y * w;
                            let yp = (y + 1).min(h - 1) * w;
                            let xm = x.saturating_sub(1);
                            let xp = (x + 1).min(w - 1);
                            let (left, right, up, down) =
                                (luma[y0 + xm], luma[y0 + xp], luma[ym + x], luma[yp + x]);
                            let (ul, ur, dl, dr) =
                                (luma[ym + xm], luma[ym + xp], luma[yp + xm], luma[yp + xp]);
                            let c = luma[i];
                            let lap = c
                                - (4. * c + 2. * (left + right + up + down) + ul + ur + dl + dr)
                                    * (1. / 16.);
                            let n_min = left
                                .min(right)
                                .min(up.min(down))
                                .min(ul.min(ur).min(dl.min(dr)));
                            let n_max = left
                                .max(right)
                                .max(up.max(down))
                                .max(ul.max(ur).max(dl.max(dr)));
                            let p_h = (c - left.max(right)).max(0.);
                            let p_v = (c - up.max(down)).max(0.);
                            let p_d1 = (c - ul.max(dr)).max(0.);
                            let p_d2 = (c - ur.max(dl)).max(0.);
                            let ridge_peak =
                                p_h.max(p_v).max(p_d1).max(p_d2) - p_h.min(p_v).min(p_d1).min(p_d2);
                            let v_h = (left.min(right) - c).max(0.);
                            let v_v = (up.min(down) - c).max(0.);
                            let v_d1 = (ul.min(dr) - c).max(0.);
                            let v_d2 = (ur.min(dl) - c).max(0.);
                            let ridge_valley =
                                v_h.max(v_v).max(v_d1).max(v_d2) - v_h.min(v_v).min(v_d1).min(v_d2);
                            let ridge = ridge_peak.max(ridge_valley);
                            let sigma_d = wiener.sigma_at(blurred[i]);
                            let g = match &energy {
                                Some(buf) => wiener.gain(buf[i], sigma_d, hp_share),
                                None => 1.0,
                            };
                            let ridge_lo = (2.0 * sigma_d).max(0.008);
                            let micro_w = super::smoothstep(ridge_lo, 3.0 * ridge_lo, ridge);
                            let fine = (hp * (2.50 + 2.05 * pass.detail)
                                + lap * micro_w * (0.45 + 0.55 * pass.detail))
                                * g;
                            let delta = gain * fine / (1. + fine.abs() / (pass.knee * 4.20));
                            let margin = pass.knee * (0.08 + 0.25 * pass.detail) * gain.min(1.);
                            let ext_scale = (0.45 + 0.65 * pass.detail) * gain.min(1.5) * g;
                            let hi_ext = ridge_peak * micro_w * ext_scale;
                            let lo_ext = ridge_valley * micro_w * ext_scale;
                            let lo = n_min.min(c) - c - margin - lo_ext;
                            let hi = n_max.max(c) - c + margin + hi_ext;
                            delta.max(lo).min(hi).max(-min).min(1. - max)
                        }
                    };
                    for c in rgb {
                        *c += d;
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
    let prec_pad = 2 * usize::from(matches!(response, Response::Precision { .. }));
    let reach = |pass: &SharpenPass| {
        gaussian_half_width(pass.sigma) + usize::from(pass.mask_threshold.is_some()).max(prec_pad)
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
                .apply(pass, &response, Some(local), false, cancel)
                .is_none()
            {
                return Ok(None);
            }
        }
        if let Some(pass) = &global {
            if strip
                .apply(pass, &response, None, overlay, cancel)
                .is_none()
            {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_edge_halo_is_bounded_and_chroma_stays_constant_at_gamut_limits() {
        let pass = SharpenPass {
            gain: 1.5,
            sigma: 3.,
            detail: 1.,
            knee: 0.05,
            mask_threshold: None,
        };
        for (left, right) in [
            ([0.1, 0.2, 0.3], [0.8, 0.7, 0.9]),
            ([0., 0.1, 0.3], [1., 0.9, 0.7]),
        ] {
            let source = |x| if x < 16 { left } else { right };
            let mut strip = Strip {
                width: 32,
                start: 0,
                pixels: (0..32).map(source).collect(),
            };
            strip
                .apply(
                    &pass,
                    &Response::Precision {
                        wiener: Box::new(wiener::WienerModel::constant(0.003, wiener::FLOOR_L35)),
                    },
                    None,
                    false,
                    None,
                )
                .unwrap();
            for (x, after) in strip.pixels.iter().enumerate() {
                let before = source(x);
                let d = after[0] - before[0];
                assert!(d.abs() <= 0.02001);
                for c in 0..3 {
                    assert!((0.0..=1.0).contains(&after[c]));
                    assert!((after[c] - before[c] - d).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn default_precision_sharpen_lifts_fine_1d_ridges_without_amplifying_flat_grain() {
        let pass = SharpenPass {
            gain: 0.4,
            sigma: 1.0,
            detail: 0.25,
            knee: 0.05,
            mask_threshold: None,
        };
        // 2px vertical feather-barb grating (amplitude 0.03): should get crisp
        // micro-contrast lift (> 1.25x) at default Amount 40, Detail 25 (#634).
        let (w, h) = (64usize, 16usize);
        let source = |x: usize| 0.5 + 0.03 * ((x as f32) * std::f32::consts::FRAC_PI_2).sin();
        let mut strip = Strip {
            width: w,
            start: 0,
            pixels: (0..w * h).map(|i| [source(i % w); 3]).collect(),
        };
        strip
            .apply(
                &pass,
                &Response::Precision {
                    wiener: Box::new(wiener::WienerModel::constant(0.0, 1.0)),
                },
                None,
                false,
                None,
            )
            .unwrap();
        let (mut lo, mut hi) = (1.0f32, 0.0f32);
        for x in 8..w - 8 {
            let v = strip.pixels[8 * w + x][0];
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let lift = (hi - lo) / 0.06;
        assert!(lift > 1.25 && lift < 1.75, "ridge lift={lift}");
    }

    #[test]
    fn precision_deconvolves_soft_edges_and_rejects_isolated_noise_spikes() {
        let pass = SharpenPass {
            gain: 0.4,
            sigma: 1.0,
            detail: 0.25,
            knee: 0.05,
            mask_threshold: None,
        };
        let (w, h) = (32usize, 16usize);
        // 1. Soft optical edge (tanh width 1.6px): Precision should beat Standard slope
        //    without ringing past the local plateau.
        let edge_src = |x: usize| 0.5 + 0.25 * ((x as f32 - 15.5) / 1.6).tanh();
        let run = |resp: &Response, px: Vec<Pixel>| {
            let mut s = Strip {
                width: w,
                start: 0,
                pixels: px,
            };
            s.apply(&pass, resp, None, false, None).unwrap();
            s.pixels
        };
        let prec = Response::Precision {
            wiener: Box::new(wiener::WienerModel::constant(0.003, wiener::FLOOR_L35)),
        };
        let edge_px: Vec<Pixel> = (0..w * h).map(|i| [edge_src(i % w); 3]).collect();
        let std_out = run(&Response::Standard, edge_px.clone());
        let prec_out = run(&prec, edge_px);
        let slope = |p: &[Pixel]| p[8 * w + 17][0] - p[8 * w + 14][0];
        assert!(
            slope(&prec_out) > slope(&std_out) * 1.07,
            "prec={} std={}",
            slope(&prec_out),
            slope(&std_out)
        );
        // Must not overshoot the edge plateaus into a bright/dark halo.
        let (lo_plat, hi_plat) = (edge_src(0), edge_src(w - 1));
        for x in 4..w - 4 {
            let v = prec_out[8 * w + x][0];
            assert!(
                v >= lo_plat - 0.005 && v <= hi_plat + 0.005,
                "halo overshoot at x={x}: {v} outside [{lo_plat}, {hi_plat}]"
            );
        }
        // 2. Coherent 1D diagonal ridge gets more lift than an isolated 1px spike of equal height.
        let mut spike_px = vec![[0.5; 3]; w * h];
        spike_px[8 * w + 16] = [0.56; 3];
        let mut diag_px = vec![[0.5; 3]; w * h];
        for k in 4..12 {
            diag_px[k * w + (k + 8)] = [0.56; 3];
        }
        let spike_lift = run(&prec, spike_px)[8 * w + 16][0] - 0.56;
        let diag_lift = run(&prec, diag_px)[8 * w + 16][0] - 0.56;
        assert!(
            diag_lift > spike_lift + 0.005,
            "diag_lift={diag_lift} spike_lift={spike_lift}"
        );
        // 3. High post-NR noise_sigma damps flat-bokeh grain smoothly via Wiener gain (#666).
        let mut grain_px = vec![[0.5; 3]; w * h];
        for y in 0..h {
            for x in 0..w {
                let s = if ((x * 7 + y * 13) & 1) == 0 {
                    0.012
                } else {
                    -0.012
                };
                grain_px[y * w + x] = [0.5 + s; 3];
            }
        }
        let low_iso = run(
            &Response::Precision {
                wiener: Box::new(wiener::WienerModel::constant(0.002, wiener::FLOOR_L35)),
            },
            grain_px.clone(),
        );
        let high_iso = run(
            &Response::Precision {
                wiener: Box::new(wiener::WienerModel::constant(0.025, wiener::FLOOR_L35)),
            },
            grain_px,
        );
        let rms = |p: &[Pixel]| {
            let mut sum = 0.0f32;
            let mut n = 0.0f32;
            for y in 4..h - 4 {
                for x in 4..w - 4 {
                    sum += (p[y * w + x][0] - 0.5).powi(2);
                    n += 1.0;
                }
            }
            (sum / n).sqrt()
        };
        assert!(
            rms(&high_iso) < rms(&low_iso) * 0.80,
            "high_iso={} low_iso={}",
            rms(&high_iso),
            rms(&low_iso)
        );
    }
}
