//! Frame-relative Highlights and Shadows (#492). Measure the full sensor ROI
//! once per cached head, even for regions. Only the slider weights need to
//! change when the user edits a photo.

use super::{
    is_cancelled, smoothstep, AtomicBool, CpuRenderer, DecodedRaw, DevelopSettings, Frame,
    RenderedImage, WorkingImage,
};

#[path = "scene_tone_local.rs"]
pub(super) mod local;

// Maximum fractional reduction of the two ramps when they overlap.
const JOINT_EASING: f32 = 0.2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Anchors {
    wb: [f32; 3],
    low: f32,
    high: f32,
    contrast: f32,
}

impl Anchors {
    pub(super) fn sample(
        frame: &Frame<'_>,
        (x0, y0, w, h): (usize, usize, usize, usize),
        coeffs: [f32; 4],
        distributed: bool,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        // Sample a complete CFA period even on X-Trans. Stratify in two
        // dimensions so narrow frames and periodic row strides don't bias
        // the percentiles. Only this temporary vector scales with grid size.
        let block = frame.cfa_period().max(4).min(w).min(h).max(1);
        // At most 144 KiB of samples for a new edit, once per head.
        let limit = if distributed { 192 } else { 128 };
        let count = |size: usize| (size / block).clamp(1, limit);
        let (nx, ny) = (count(w), count(h));
        // Keep earlier edits and axes sampled at the native block stride
        // unchanged. On larger axes, stratify all legal block starts. A
        // block may cross a stratum boundary, never the sensor ROI edge.
        let offset = |i: usize, n: usize, size: usize, fraction: u32| {
            if !distributed || size / block <= limit {
                return i * size / n + (size / n).saturating_sub(block) / 2;
            }
            let starts = size - block + 1;
            let first = i * starts / n;
            let span = (i + 1) * starts / n - first;
            first + ((span as u64 * u64::from(fraction)) >> 32) as usize
        };
        let wb = [coeffs[0], coeffs[1], coeffs[2]].map(|gain| {
            if gain.is_finite() && gain > 0. {
                gain
            } else {
                1.
            }
        });
        let mut samples = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            if is_cancelled(cancel) {
                return None;
            }
            for i in 0..nx {
                // R2 low-discrepancy sequence in fixed-point turns. Vary
                // both coordinates so stripes cannot line up with every
                // sample in a row or column. No resolution or crop seed.
                let k = (j * nx + i + 1) as u32;
                let phase = |step| 0x8000_0000u32.wrapping_add(k.wrapping_mul(step));
                let x = x0 + offset(i, nx, w, phase(0xc13f_a9a9));
                let y = y0 + offset(j, ny, h, phase(0x91e1_0da5));
                samples.push(stops(frame.demosaic_block(x, y, block), wb));
            }
        }
        (!is_cancelled(cancel)).then(|| Self::fit(samples, wb))
    }

    fn fit(mut stops: Vec<f32>, wb: [f32; 3]) -> Self {
        stops.sort_unstable_by(f32::total_cmp);
        let last = stops.len() - 1;
        let low = stops[last / 10];
        let high = stops[last * 9 / 10];
        // Limit the adjustment on low-contrast scenes. Keep both transition
        // widths wide enough that even combined recovery is monotone.
        let span = (high - low).clamp(0., 7.);
        // Avoid treating a midtone as a deep shadow in a narrow histogram.
        // A floor likewise stops mostly black frames anchoring in read noise.
        let contrast = smoothstep(2., 6., span);
        // Separate the ramps as their slopes grow so combined recovery
        // cannot invert the response on dark, high-contrast frames.
        let low = low.clamp(-7.5, -5.75).min(high - 4. * contrast);
        Self {
            wb,
            low,
            high,
            contrast,
        }
    }

    fn shadow_stops(self) -> f32 {
        0.53 + 1.65 * self.contrast
    }

    fn highlight_stops(self) -> f32 {
        0.37 + 0.8 * self.contrast
    }

    pub(super) fn curve(self, highlights: f32, shadows: f32) -> Curve {
        let highlights = (highlights * 0.01).clamp(-1., 1.);
        let shadows = (shadows * 0.01).clamp(-1., 1.);
        Curve {
            anchors: self,
            joint: 0.,
            restore: 0.,
            toe_end: (self.low - 0.8).min(self.high - 2.7),
            toe_lift: shadows.clamp(0., 1.),
            highlight_cut: (-highlights).max(0.),
            lift: shadows * self.shadow_stops(),
            recover: highlights * self.highlight_stops(),
        }
    }
}

/// A single positive gain per camera triple preserves channel ratios. The
/// anchor measurement and the pixel evaluation share the same as-shot WB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Curve {
    anchors: Anchors,
    joint: f32,
    restore: f32,
    toe_end: f32,
    toe_lift: f32,
    // Like toe_lift, keep the normalized control before joint easing.
    highlight_cut: f32,
    lift: f32,
    recover: f32,
}

impl Curve {
    pub(super) fn is_identity(self) -> bool {
        self.lift == 0. && self.recover == 0.
    }

    // When opposing controls compress both ends, avoid stacking their
    // full slopes in the middle. Keep the deep toe and isolated edits.
    pub(super) fn combined(mut self, raw: &DecodedRaw, settings: &DevelopSettings) -> Self {
        if self.lift > 0. && self.recover < 0. {
            let h = (-self.recover / self.anchors.highlight_stops()).min(1.);
            let s = (self.lift / self.anchors.shadow_stops()).min(1.);
            // The shoulder extends 1.2 stops beyond the high anchor.
            // Preserve the full response if the high anchor reaches white.
            // File compensation affects this estimate but is applied only
            // later, in the profile stage. Linear bypasses it entirely.
            let file_ev = match settings.profile {
                crate::Profile::Linear => 0.,
                _ => raw
                    .dng_baseline_ev
                    .filter(|ev| ev.exp2().is_normal())
                    .unwrap_or_default(),
            };
            let room = smoothstep(0., 1.2, -(self.anchors.high + file_ev));
            let full = self.lift;
            self.lift *= 1. - JOINT_EASING * h * room;
            self.restore = full - self.lift;
            self.recover *= 1. - JOINT_EASING * s * room;
            self.joint = h * s * room;
        }
        self
    }

    pub(super) fn with_controls(
        self,
        h: f32,
        s: f32,
        raw: &DecodedRaw,
        settings: &DevelopSettings,
    ) -> Self {
        self.anchors.curve(h, s).combined(raw, settings)
    }

    fn for_head(head: &WorkingImage, raw: &DecodedRaw, settings: &DevelopSettings) -> Option<Self> {
        if settings.highlights == 0. && settings.shadows == 0. {
            return None;
        }
        Some(
            head.highlight_cache
                .original
                .anchors(raw, settings.adaptive_tone_version, None)?
                .curve(settings.highlights, settings.shadows),
        )
    }

    /// Apply after noise reduction, before user white balance and exposure.
    #[inline]
    pub(super) fn apply(&self, camera: [f32; 3]) -> [f32; 3] {
        let gain = self.gain(stops(camera, self.anchors.wb));
        camera.map(|v| v * gain)
    }

    fn gain(&self, ev: f32) -> f32 {
        self.gain_at(ev, ev)
    }

    fn gain_at(&self, ev: f32, bright_ev: f32) -> f32 {
        self.log_gain(ev, bright_ev).exp2()
    }

    fn bright(&self, ev: f32) -> f32 {
        smoothstep(self.anchors.high - 2.7, self.anchors.high + 1.2, ev)
    }

    fn dark(&self, ev: f32) -> f32 {
        1. - smoothstep(self.anchors.low - 0.8, self.anchors.low + 3.8, ev)
    }

    fn toe(&self, ev: f32) -> f32 {
        // A bounded extra stop below both ramps lets dark detail survive
        // the base look's toe. Its slope never overlaps either ramp. No
        // additive lift, so a zero sample stays zero and hue is unchanged.
        1. - smoothstep(self.toe_end - 5., self.toe_end, ev)
    }

    fn log_gain(&self, ev: f32, bright_ev: f32) -> f32 {
        let gain = self.bright(bright_ev) * self.recover
            + self.dark(ev) * self.lift
            + self.toe(ev) * self.toe_lift;
        if self.restore > 0. {
            // Preserve the full lift in the bottom half of the toe.
            // Its added slope is at most 0.436 * 1.5 / 2.5, clear of
            // both main ramps. True black still receives zero signal.
            let deep = 1. - smoothstep(self.toe_end - 2.5, self.toe_end, ev);
            gain + deep * self.restore
        } else {
            gain
        }
    }
}

fn stops(camera: [f32; 3], wb: [f32; 3]) -> f32 {
    // Positive camera-domain proxy, not colorimetric Y. Keep signed color
    // channels intact when scaling and avoid log(0) in deep shadows.
    let energy = camera[0] * wb[0] * 0.25 + camera[1] * wb[1] * 0.5 + camera[2] * wb[2] * 0.25;
    energy.max(1. / 65536.).log2()
}

/// Compare a frame-relative mapping to the V1 preview using the same cached
/// head. Returns None on unsupported inputs. Designed for offline measurement,
/// so the scratch copy never mutates the caller's cache or saved settings.
pub fn preview(
    cpu: &CpuRenderer,
    head: &WorkingImage,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
) -> Option<RenderedImage> {
    if head.downsample == 1
        || head.full_dims != (head.width, head.height)
        || head.ai_plate.is_some()
        || settings.ai_denoise.enabled
        || !settings.masks.is_empty()
    {
        return None;
    }
    let Some(curve) = Curve::for_head(head, raw, settings) else {
        return cpu.render_working(head, raw, settings, None);
    };
    let mut adjusted = head.clone();
    for rgb in &mut adjusted.cam {
        *rgb = curve.apply(*rgb);
    }
    let base = DevelopSettings {
        highlights: 0.,
        shadows: 0.,
        ..settings.clone()
    };
    cpu.render_working(&adjusted, raw, &base, None)
}

#[cfg(test)]
mod tests {
    use super::super::{
        tests::{synth_raw, XTRANS},
        RenderParams,
    };
    use super::*;

    #[test]
    fn anchors_match_across_regions_scales_and_exposure_drags() {
        // The black surround lies outside the active area. The small
        // region has only dark pixels but must use the bright half too.
        let mut raw = synth_raw(
            240,
            160,
            4096,
            [2., 1., 1.5, 1.],
            Some([60, 32, 120, 96]),
            |x, y| {
                if !(60..180).contains(&x) || !(32..128).contains(&y) {
                    0
                } else if x < 120 {
                    32
                } else {
                    2048
                }
            },
        );
        let cpu = CpuRenderer::default();
        let mut settings = DevelopSettings {
            highlights: -100.,
            shadows: 100.,
            ..Default::default()
        };
        for pattern in ["RGGB", XTRANS] {
            raw.metadata.cfa_pattern = pattern.into();
            let full = cpu
                .working_image(&raw, &RenderParams::full(), None)
                .unwrap();
            let reference = Curve::for_head(&full, &raw, &settings).unwrap();
            assert_eq!(reference.anchors.high, stops([0.5; 3], [2., 1., 1.5]));
            assert!(reference.apply([0.5; 3])[0] < 0.5);
            assert!(reference.apply([1. / 128.; 3])[0] > 1. / 128.);
            assert!(Curve::for_head(&full, &raw, &DevelopSettings::default()).is_none());
            for downsample in [1, 2, 3, 7] {
                for region in [None, Some((6, 12, 36, 48))] {
                    let params = RenderParams { downsample, region };
                    let head = cpu.working_image(&raw, &params, None).unwrap();
                    for ev in [-3., 0., 3.] {
                        settings.exposure = ev;
                        assert_eq!(Curve::for_head(&head, &raw, &settings), Some(reference));
                    }
                }
            }
        }
    }

    #[test]
    fn tiny_frames_allow_cancellation_and_preserve_signed_color_ratios() {
        // The bright surround must not affect an ROI smaller than a block.
        let raw = synth_raw(4, 4, 4096, [1.; 4], None, |x, y| {
            if x < 2 && y < 2 {
                128
            } else {
                4096
            }
        });
        let frame = Frame::new(&raw);
        let sample = |cancel| Anchors::sample(&frame, (0, 0, 2, 2), [1.; 4], true, cancel);
        let flag = AtomicBool::new(true);
        assert!(sample(Some(&flag)).is_none());
        let curve = sample(None).unwrap().curve(-100., 100.);
        assert_eq!(curve.anchors.high, -5.);
        let [r, g, b] = curve.apply([0.25, 0.125, -0.0625]);
        assert!(0. < r && r < 0.25);
        assert_eq!(r, 2. * g);
        assert_eq!(r, -4. * b);
        assert_eq!(curve.apply([0.; 3]), [0.; 3]);
    }

    #[test]
    fn lifting_deep_shadows_preserves_zero_and_signed_color_ratios() {
        let anchors = Anchors::fit(vec![-6., -6., -1., -1.], [1.; 3]);
        let lift = anchors.curve(0., 100.);
        assert_eq!(lift.apply([0.; 3]), [0.; 3]);
        assert!(lift.gain(-14.) > lift.gain(-7.));
        assert_eq!(anchors.curve(-100., 0.).gain(-14.), 1.);
        let [r, g, b] = lift.apply([0.0004, 0.0002, -0.0001]);
        assert!(r > 0.0004);
        assert_eq!(r, 2. * g);
        assert_eq!(r, -4. * b);
    }

    #[test]
    fn all_signs_monotone_and_bounded() {
        for top in [-9., -5., -2., 0., 3.] {
            for span in 0..=16 {
                let stops: Vec<_> = (0..101)
                    .map(|i| top + (i as f32 / 100. - 1.) * span as f32)
                    .collect();
                for h in [-100., 0., 100.] {
                    for s in [-100., 0., 100.] {
                        let curve = Anchors::fit(stops.clone(), [1.; 3]).curve(h, s);
                        let mut prev = 0.;
                        for i in -1600..=400 {
                            let ev = i as f32 / 100.;
                            let output = ev.exp2() * curve.gain(ev);
                            assert!(output > prev && output.is_finite());
                            prev = output;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn anchors_track_the_scene_and_resist_outliers() {
        let mut frame = vec![-6.; 50];
        frame.extend([-2.; 50]);
        frame.extend([-16., 5.]);
        let anchors = Anchors::fit(frame.clone(), [1.; 3]);
        let hi = anchors.curve(-100., 0.);
        let sh = anchors.curve(0., 100.);
        assert_eq!(hi.gain(-6.), 1.);
        assert!(hi.gain(-2.) < 1.);
        assert_eq!(sh.gain(-2.), 1.);
        assert!(sh.gain(-6.) > 1.);
        let shifted =
            Anchors::fit(frame.iter().map(|v| v + 2.).collect(), [1.; 3]).curve(-100., 0.);
        assert!((hi.gain(-2.) - shifted.gain(0.)).abs() < 1e-6);
        assert!(hi.gain(stops([0.; 3], [1.; 3])).is_finite());
    }
}

#[cfg(test)]
#[path = "scene_tone_joint_tests.rs"]
mod joint_tests;
