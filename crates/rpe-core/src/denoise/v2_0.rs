//! Color noise reduction of V2.0, exactly as released in Spiteroom 0.6.0.
//!
//! Frozen. Edits saved in 0.6.0 render through this module, so never change
//! what it computes. Read `docs/V2_VERSIONS.md` first. That also applies to the
//! helpers it shares with newer versions: the guide planes, the guided filter
//! and its spread limit, the target radius, the moiré estimate and the X-Trans
//! sampling grid. Copy a helper into this module before changing it.
use super::{is_cancelled, stronger, AtomicBool, DenoisePlanes, SCALE};
use crate::{calibration::Calibration, DevelopSettings};

mod cells;
mod chroma;
mod chroma_pyramid;
mod moire;
mod noise_model;
mod upsample;
mod xtrans;
pub(crate) use noise_model::NoiseModel;

/// Once-per-render color targets borrowed from a settings-free head.
pub(crate) struct DenoiseApplyV2_0<'a> {
    planes: &'a DenoisePlanes,
    edge_guard: Option<chroma::EdgeGuardV2_0>,
    negative_weight: f32,
    color_amount: f32,
    color_strength: f32,
    stronger: Option<stronger::Pair>,
    retain_stronger: bool,
    target_rows: usize,
}

impl<'a> DenoiseApplyV2_0<'a> {
    /// `local` is the strength of a mask, which has neutral color controls.
    pub(crate) fn prepare(
        planes: &'a DenoisePlanes,
        settings: &DevelopSettings,
        local: Option<f32>,
        iso: Option<u32>,
        calib: &Calibration,
        scope: stronger::Scope,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        if is_cancelled(cancel) {
            return None;
        }
        let tuning = chroma::Tuning::new(settings, local);
        let filter = tuning.filter;
        let color_amount = super::effective_color_amount(local.unwrap_or(settings.color_nr));
        let base = calib.chroma_nr_strength.clamp(0.0, 1.0);

        let stronger = if !(filter.smooth && filter.levels) && color_amount > 25.0 && base > 0.0 {
            let scale = color_amount / 25.0;
            let radius = filter.reach(calib.chroma_nr_radius, scale);
            let gain = filter.spread_gain(calib.chroma_nr_radius, radius);
            let eps = (calib.chroma_nr_epsilon * scale).max(1e-8);
            Some(planes.stronger_target(radius, eps, scope, gain, cancel)?)
        } else {
            None
        };
        if is_cancelled(cancel) {
            return None;
        }
        Self {
            planes,
            edge_guard: None,
            negative_weight: 0.,
            color_amount,
            color_strength: if color_amount <= 25.0 {
                base * (color_amount / 25.0)
            } else {
                base
            },
            stronger,
            retain_stronger: scope.retain,
            target_rows: scope.rows,
        }
        .tune_color(iso, tuning, calib, cancel)
    }

    /// With full Color correction, blend a negative sample p from black
    /// toward the denoised endpoint. Subtracting the weighted DCT delta
    /// b*D later gives max(0, b*p - b*D) = b*max(0, p-D). As Color tends
    /// to zero, retain the original signed sample for the Luma-only path.
    pub(crate) fn blend_signed_color(&mut self, blend: f32) {
        self.negative_weight = 1. - self.color_strength * (1. - blend);
    }

    #[inline]
    fn color_planes(&self) -> [&[f32]; 2] {
        match self.stronger.as_deref() {
            Some(t) => [&t.chroma[0], &t.chroma[1]],
            None => [&self.planes.default_cr, &self.planes.default_cb],
        }
    }

    /// `x` and `y` are relative to the active image.
    #[inline]
    pub(crate) fn apply_relative(&self, x: usize, y: usize, mut cam: [f32; 3]) -> [f32; 3] {
        let p = self.planes;
        let (x, y) = (p.x0 + x, p.y0 + y);
        if self.color_amount > 0.0 && self.color_strength > 0.0 {
            let [cr_plane, cb_plane] = self.color_planes();
            let [cr, cb] = p.sample_planes([cr_plane, cb_plane], x, y);

            let (rn, bn) = (cam[0] * p.wb[0], cam[2] * p.wb[1]);
            let y_pix = (rn + 2.0 * cam[1] + bn) / 4.0;
            let [cr, cb] = match &self.edge_guard {
                Some(g) => upsample::apply_guard(
                    p,
                    g,
                    (x, y),
                    [y_pix, rn - y_pix, bn - y_pix],
                    [cr_plane, cb_plane],
                    [cr, cb],
                ),
                None => [cr, cb],
            };
            let smoothed = [
                (y_pix + cr) / p.wb[0],
                y_pix - (cr + cb) / 2.0,
                (y_pix + cb) / p.wb[1],
            ];
            let s = self.color_strength;
            cam = std::array::from_fn(|i| cam[i] + (smoothed[i] - cam[i]) * s);
            if self.negative_weight == 0. {
                cam = cam.map(|v| v.max(0.));
            } else if self.negative_weight < 1. {
                cam = cam.map(|v| if v < 0. { v * self.negative_weight } else { v });
            }
        }
        cam
    }
}
