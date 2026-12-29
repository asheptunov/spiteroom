//! Luminance noise reduction of V2.0. The block transform is shared.
use super::vst;
use crate::{
    denoise::v2_0::NoiseModel,
    render::{
        luma_candidate::dct::{
            basis, inverse_noise_scales, midband, residual, starts, Block, Spectrum, WINDOW,
        },
        manual::Luminance,
        smoothstep,
    },
};
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

// Ease in extra blending near zero. Reserve the upper half for outliers.
pub(in crate::render) fn blend_weight(amount: f32) -> f32 {
    amount + 0.35 * (1.0 - amount) * smoothstep(0.0, 0.25, amount)
}

/// One scalar delta per pixel.
pub(super) fn correction(
    y: &[f32],
    width: usize,
    origin: (usize, usize),
    controls: Luminance,
    spectrum: Spectrum,
    noise: Option<NoiseModel>,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    let height = y.len() / width;
    let forward = basis();
    let box_demosaic = spectrum == Spectrum::SixPixelBox;
    let vst_noise = if box_demosaic { None } else { noise };
    let strength = smoothstep(0.60, 1.0, controls.amount)
        * (1. - controls.contrast)
        * (1. - controls.detail.max(0.));
    let flat_strength = match spectrum {
        Spectrum::EdgeXTrans => (strength, strength),
        _ if spectrum.is_bayer() && controls.smooth_bayer_shadows => (0., strength),
        _ => (0., 0.),
    };
    let scales = inverse_noise_scales(&forward, box_demosaic);
    let amount = controls.amount;
    let blend = blend_weight(amount);
    let knee = if box_demosaic {
        3.5
    } else {
        3.5 + 1.2 * smoothstep(0.5, 1.0, amount)
    };
    // Contrast retains wavelengths of at least eight pixels, Detail the rest.
    // Neither affects the noise estimate or the input block mean.
    let knees: Block = std::array::from_fn(|j| {
        std::array::from_fn(|i| {
            let retention = if i * i + j * j <= 4 {
                controls.contrast
            } else {
                controls.detail
            };
            knee - (knee - 1.5) * retention
        })
    });
    let inverse = std::array::from_fn(|i| std::array::from_fn(|j| forward[j][i]));
    // One full-resolution Y plane and a bounded strip per worker. Neighboring
    // strips recompute shared blocks so no threads accumulate to the same pixel.
    const ROWS: usize = 64;
    let mut result = vec![0.; y.len()];
    result
        .par_chunks_mut(ROWS * width)
        .enumerate()
        .try_for_each(|(band, removed)| {
            let top = band * ROWS;
            let rows = removed.len() / width;
            for by in starts(origin.1 + top, rows) {
                if crate::render::is_cancelled(cancel) {
                    return None;
                }
                for bx in starts(origin.0, width) {
                    let input = std::array::from_fn(|j| {
                        let sy =
                            (top as isize + by + j as isize).clamp(0, height as isize - 1) as usize;
                        std::array::from_fn(|i| {
                            let sx = (bx + i as isize).clamp(0, width as isize - 1) as usize;
                            y[sy * width + sx]
                        })
                    });
                    let area = midband::Neighborhood {
                        y,
                        width,
                        left: bx,
                        top: top as isize + by,
                        enabled: controls.smooth_mottling,
                    };
                    let strength = flat_strength;
                    let delta = match vst_noise {
                        Some(noise) => vst::residual(
                            &input, &forward, &inverse, &scales, &knees, strength, noise, area,
                        ),
                        None => residual(
                            &input, &forward, &inverse, &scales, &knees, strength, None, area,
                        ),
                    };
                    for (j, line) in delta.iter().enumerate() {
                        let r = (by + j as isize) as usize;
                        if r >= rows {
                            continue;
                        }
                        for (i, value) in line.iter().enumerate() {
                            let col = (bx + i as isize) as usize;
                            if col < width {
                                removed[r * width + col] += value * WINDOW[i] * WINDOW[j];
                            }
                        }
                    }
                }
            }
            for delta in removed {
                *delta *= blend;
            }
            Some(())
        })?;
    Some(result)
}
