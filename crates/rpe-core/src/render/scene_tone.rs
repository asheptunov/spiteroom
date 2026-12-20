//! Offline whole-frame preview candidate for #492. This path does not read
//! or write a new process version. It is deliberately unavailable to catalog,
//! mask, export and region callers until shared frame statistics are defined.

use super::{
    effective_wb, smoothstep, CpuRenderer, DecodedRaw, DevelopSettings, RenderedImage, WorkingImage,
};

/// Relative log-energy anchors. A single positive gain per camera triple
/// preserves channel ratios and operates before display clipping.
struct Curve {
    low: f32,
    high: f32,
    lift: f32,
    recover: f32,
}

impl Curve {
    fn fit(mut stops: Vec<f32>, highlights: f32, shadows: f32) -> Option<Self> {
        if stops.is_empty() {
            return None;
        }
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
        Some(Self {
            low,
            high,
            lift: (shadows * 0.01).clamp(-1., 1.) * (0.53 + 1.65 * contrast),
            recover: (highlights * 0.01).clamp(-1., 1.) * (0.37 + 0.8 * contrast),
        })
    }

    fn gain(&self, ev: f32) -> f32 {
        let bright = smoothstep(self.high - 2.7, self.high + 1.2, ev);
        let dark = 1. - smoothstep(self.low - 0.8, self.low + 3.8, ev);
        (bright * self.recover + dark * self.lift).exp2()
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
    if settings.highlights == 0. && settings.shadows == 0. {
        return cpu.render_working(head, raw, settings, None);
    }
    let wb = effective_wb(raw, settings, &cpu.calibration);
    let samples = head
        .cam
        .iter()
        .step_by(head.cam.len().div_ceil(65536).max(1))
        .map(|&rgb| stops(rgb, wb))
        .collect();
    let curve = Curve::fit(samples, settings.highlights, settings.shadows)?;
    let mut adjusted = head.clone();
    for rgb in &mut adjusted.cam {
        let k = curve.gain(stops(*rgb, wb));
        *rgb = rgb.map(|x| x * k);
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
    use super::*;

    #[test]
    fn all_signs_monotone_and_bounded() {
        for top in [-9., -5., -2., 0., 3.] {
            for span in 0..=16 {
                let stops: Vec<_> = (0..101)
                    .map(|i| top + (i as f32 / 100. - 1.) * span as f32)
                    .collect();
                for h in [-100., 0., 100.] {
                    for s in [-100., 0., 100.] {
                        let curve = Curve::fit(stops.clone(), h, s).unwrap();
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
        let hi = Curve::fit(frame.clone(), -100., 0.).unwrap();
        let sh = Curve::fit(frame.clone(), 0., 100.).unwrap();
        assert_eq!(hi.gain(-6.), 1.);
        assert!(hi.gain(-2.) < 1.);
        assert_eq!(sh.gain(-2.), 1.);
        assert!(sh.gain(-6.) > 1.);
        let shifted = Curve::fit(frame.iter().map(|v| v + 2.).collect(), -100., 0.).unwrap();
        assert!((hi.gain(-2.) - shifted.gain(0.)).abs() < 1e-6);
        assert!(hi.gain(stops([0.; 3], [1.; 3])).is_finite());
    }
}
