//! Full-frame linear luminance noise variance model `Var(y) = a * max(y, 0) + b`
//! shared across V2 DCT luminance NR, chroma luminance scaling, and Wiener
//! sharpening (#674).
//!
//! Estimated once on a sparse, full-ROI grid of raw same-color green pairs so
//! 1:1 cropped renders and whole-frame exports share the exact same parameters.

/// Linear-space sensor luminance noise variance model: `Var(y) = a * max(y, 0) + b`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NoiseModel {
    /// Shot-noise slope (`a` in `Var = a * y + b`).
    pub a: f32,
    /// Read-noise floor (`b` in `Var = a * y + b`).
    pub b: f32,
    /// True when calibrated from full-frame raw samples; false when falling back
    /// to the ISO-only prior (which uses a slightly looser cap multiplier).
    pub calibrated: bool,
}

impl Default for NoiseModel {
    fn default() -> Self {
        Self::from_iso(None)
    }
}

impl NoiseModel {
    /// Baseline ISO-only prior matching modern CMOS shot + read noise.
    pub(crate) fn from_iso(iso: Option<u32>) -> Self {
        let sens = (iso.unwrap_or(400) as f32 / 100.0).clamp(0.5, 512.0);
        let a = 3.8e-5 * sens;
        let b = 1.5e-7 * sens + 1.0e-9 * sens * sens;
        Self {
            a,
            b,
            calibrated: false,
        }
    }

    /// Estimate a single camera-specific scalar `q` from a sparse 32×24 full-ROI
    /// grid of raw same-color green pair differences, anchoring `a` and `b` to
    /// the sensor's real noise floor without depending on crop bounds.
    ///
    /// `sample_patch(mx, my)` returns `(mean_y, mad_sigma)` over a small local
    /// same-color green window at mosaic coordinates `(mx, my)`, or `None` when
    /// clipped/out of bounds.
    pub(crate) fn estimate(
        roi: (usize, usize, usize, usize),
        iso: Option<u32>,
        sample_patch: impl Fn(usize, usize) -> Option<(f32, f32)>,
    ) -> Self {
        let base = Self::from_iso(iso);
        let (x0, y0, rw, rh) = roi;
        if rw < 16 || rh < 16 {
            return base;
        }
        const GX: usize = 32;
        const GY: usize = 24;
        let mut ratios = Vec::with_capacity(GX * GY);
        for gy in 0..GY {
            let my = y0 + 4 + ((rh - 12) * gy) / GY.max(1);
            for gx in 0..GX {
                let mx = x0 + 4 + ((rw - 12) * gx) / GX.max(1);
                let Some((mean_y, meas_sig)) = sample_patch(mx, my) else {
                    continue;
                };
                if !(0.005..=0.85).contains(&mean_y) || !meas_sig.is_finite() {
                    continue;
                }
                let pred = base.sigma(mean_y);
                if pred > 1e-7 {
                    ratios.push(meas_sig / pred);
                }
            }
        }
        if ratios.len() < 16 {
            return base;
        }
        ratios.sort_by(f32::total_cmp);
        // 20th percentile rejects textured patches (which bias ratios upward)
        // while staying above isolated black-clipped or quantized flats.
        let q_raw = ratios[ratios.len() / 5];
        let q = q_raw.clamp(0.25, 4.0);
        let q2 = q * q;
        Self {
            a: base.a * q2,
            b: base.b * q2,
            calibrated: true,
        }
    }

    /// Estimate from raw green same-color differences on a sparse 32×24 grid
    /// across `roi`. `step` is 2 for Bayer (same-phase G_r/G_b) and 1 for
    /// X-Trans (adjacent green pairs).
    pub(crate) fn estimate_mosaic(
        roi: (usize, usize, usize, usize),
        iso: Option<u32>,
        bayer: bool,
        plane_at: impl Fn(usize, usize) -> usize,
        signed_at: impl Fn(usize, usize) -> f32,
    ) -> Self {
        let step = if bayer { 2usize } else { 1usize };
        let (x0, y0, rw, rh) = roi;
        let (rx_end, ry_end) = (x0 + rw, y0 + rh);
        Self::estimate(roi, iso, |mx, my| {
            if mx + 6 + step >= rx_end || my + 6 + step >= ry_end {
                return None;
            }
            let mut diffs = [0.0f32; 48];
            let mut nd = 0usize;
            let mut sum = 0.0f32;
            let mut cnt = 0usize;
            for dy in 0..6 {
                let y = my + dy;
                for dx in 0..6 {
                    let x = mx + dx;
                    if plane_at(x, y) != 1 {
                        continue;
                    }
                    let g0 = signed_at(x, y);
                    sum += g0;
                    cnt += 1;
                    if nd < diffs.len() && plane_at(x + step, y) == 1 {
                        diffs[nd] = (g0 - signed_at(x + step, y)).abs();
                        nd += 1;
                    }
                    if nd < diffs.len() && plane_at(x, y + step) == 1 {
                        diffs[nd] = (g0 - signed_at(x, y + step)).abs();
                        nd += 1;
                    }
                }
            }
            if nd < 8 || cnt == 0 {
                return None;
            }
            let slice = &mut diffs[..nd];
            slice.sort_by(f32::total_cmp);
            // MAD of pair differences -> per-sample green sigma -> demosaiced Y (~0.8x).
            // The 1.15 factor corrects the ~15% downward bias of taking the 20th
            // percentile across 24-sample patch MADs on flat frames (#684).
            let mad = slice[nd / 2];
            let sig_y = mad * 1.4826 * std::f32::consts::FRAC_1_SQRT_2 * 0.80 * 1.15;
            Some((sum / cnt as f32, sig_y))
        })
    }

    /// Limit the estimate to the ISO prior, for filters that must not mistake
    /// detail for noise. A frame with texture everywhere can read as several
    /// times its real noise. Of 37 raw files checked for #715, one read above
    /// the prior.
    pub(crate) fn at_most_prior(self, iso: Option<u32>) -> Self {
        let prior = Self::from_iso(iso);
        if self.a > prior.a {
            prior
        } else {
            self
        }
    }

    #[inline]
    pub(crate) fn variance(self, y: f32) -> f32 {
        (self.a * y.max(0.0) + self.b).max(1e-12)
    }

    #[inline]
    pub(crate) fn sigma(self, y: f32) -> f32 {
        self.variance(y).sqrt()
    }

    /// Read-to-shot ratio `c = b / a` for the generalized square-root VST
    /// `f(y) = sqrt(y + c) - sqrt(c)`.
    #[inline]
    pub(crate) fn vst_c(self) -> f32 {
        (self.b / self.a.max(1e-12)).clamp(1e-4, 0.25)
    }

    /// Constant noise standard deviation in `sqrt(y + c)` VST space (`0.5 * sqrt(a)`).
    #[inline]
    pub(crate) fn vst_sigma(self) -> f32 {
        0.5 * self.a.max(1e-12).sqrt()
    }

    /// Recommended upper-bound multiplier `k` for capping per-block MAD sigma:
    /// tight (`1.25`) when calibrated from the full frame (#684), conservative
    /// (`2.5`) on ISO-only fallback.
    #[inline]
    pub(crate) fn cap_multiplier(self) -> f32 {
        if self.calibrated {
            1.25
        } else {
            2.5
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_recovers_camera_scale_ignoring_textured_patches() {
        // 75% flat patches at 0.7x prior noise, 25% heavily textured patches at 12x.
        let iso = Some(1600);
        let prior = NoiseModel::from_iso(iso);
        let model = NoiseModel::estimate((0, 0, 512, 512), iso, |mx, my| {
            let y = 0.10;
            let textured = (mx / 16 + my / 16) % 4 == 0;
            let sig = prior.sigma(y) * if textured { 12.0 } else { 0.70 };
            Some((y, sig))
        });
        assert!(model.calibrated);
        let ratio = model.sigma(0.10) / prior.sigma(0.10);
        assert!(
            (ratio - 0.70).abs() < 0.05,
            "expected ~0.70 calibrated scale, got {ratio:.3}"
        );
    }

    #[test]
    fn estimate_falls_back_cleanly_on_tiny_or_clipped_frames() {
        let model = NoiseModel::estimate((0, 0, 8, 8), Some(800), |_, _| Some((0.2, 0.01)));
        assert!(!model.calibrated);
        assert_eq!(model.cap_multiplier(), 2.5);
    }
}
