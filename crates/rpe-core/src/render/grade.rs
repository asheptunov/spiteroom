use super::{color, display_luma, smoothstep, DevelopSettings, ProcessVersion};
use crate::{ColorGrade, GradeWheel, V2Minor};

/// By-eye display-space chroma push at saturation 100 and full band weight.
const GRADE_TINT_GAIN: f32 = 0.20;
/// By-eye lightness shift at luminance ±100 and full band weight.
const GRADE_LUMA_GAIN: f32 = 0.25;

#[derive(Clone, Copy, PartialEq)]
struct PreparedGradeWheel {
    tint: [f32; 3],
    luma: f32,
}

impl PreparedGradeWheel {
    fn new(wheel: GradeWheel, gain: f32) -> Self {
        let mut tint = color::hsv_to_rgb(wheel.hue, 1.0, 1.0);
        let tint_luma = display_luma(tint);
        let strength = wheel.sat.clamp(0.0, 100.0) / 100.0 * GRADE_TINT_GAIN;
        for channel in &mut tint {
            *channel = (*channel - tint_luma) * strength;
        }
        PreparedGradeWheel {
            tint,
            luma: wheel.luma.clamp(-100.0, 100.0) / 100.0 * gain,
        }
    }
}

/// Display-referred Color Grading compiled into per-wheel tint vectors,
/// luminance shifts, and tonal crossover edges.
#[derive(Clone, PartialEq)]
pub(super) struct GradePass {
    shadows: PreparedGradeWheel,
    midtones: PreparedGradeWheel,
    highlights: PreparedGradeWheel,
    global: PreparedGradeWheel,
    edges: [f32; 4],
}

impl GradePass {
    pub(super) fn prepare(grade: &ColorGrade, settings: &DevelopSettings) -> Option<Self> {
        let calibrated =
            settings.process_version == ProcessVersion::V2 && settings.v2_minor == V2Minor::V2_2;
        Self::compile(grade, calibrated)
    }

    #[cfg(test)]
    pub(super) fn from_grade(grade: &ColorGrade) -> Option<Self> {
        Self::compile(grade, false)
    }

    fn compile(grade: &ColorGrade, calibrated: bool) -> Option<Self> {
        if grade.is_identity() {
            return None;
        }
        let balance = grade.balance.clamp(-100.0, 100.0) / 100.0;
        let blending = grade.blending.clamp(0.0, 100.0) / 100.0;
        let low_center = 0.25 - 0.25 * balance;
        let high_center = 0.75 - 0.25 * balance;
        let half_width = 0.05 + 0.30 * blending;
        // On the eight reference photos, the Global and Midtones wheels
        // at ±50 need about 30% of the original display shift. Shadows
        // and Highlights have different responses and keep their gain.
        let broad_gain = if calibrated { 0.075 } else { GRADE_LUMA_GAIN };
        Some(GradePass {
            shadows: PreparedGradeWheel::new(grade.shadows, GRADE_LUMA_GAIN),
            midtones: PreparedGradeWheel::new(grade.midtones, broad_gain),
            highlights: PreparedGradeWheel::new(grade.highlights, GRADE_LUMA_GAIN),
            global: PreparedGradeWheel::new(grade.global, broad_gain),
            edges: [
                low_center - half_width,
                low_center + half_width,
                high_center - half_width,
                high_center + half_width,
            ],
        })
    }

    #[inline]
    pub(super) fn apply(&self, display: [f32; 3]) -> [f32; 3] {
        let y = display_luma(display);
        let shadow_weight = 1.0 - smoothstep(self.edges[0], self.edges[1], y);
        let highlight_weight = smoothstep(self.edges[2], self.edges[3], y);
        let midtone_weight = (1.0 - shadow_weight - highlight_weight).max(0.0);
        let guard = (4.0 * y * (1.0 - y)).clamp(0.0, 1.0);

        let mut out = std::array::from_fn(|channel| {
            display[channel]
                + (self.shadows.tint[channel] * shadow_weight
                    + self.midtones.tint[channel] * midtone_weight
                    + self.highlights.tint[channel] * highlight_weight
                    + self.global.tint[channel])
                    * guard
        });
        let delta_luma = (self.shadows.luma * shadow_weight
            + self.midtones.luma * midtone_weight
            + self.highlights.luma * highlight_weight
            + self.global.luma)
            * guard;
        if delta_luma != 0.0 {
            let scale = (y + delta_luma).max(0.0) / y.max(1e-4);
            out = out.map(|channel| channel * scale);
        }
        out.map(|channel| channel.clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broad_wheels_keep_legacy_strength_before_v2_2() {
        for (version, minor, gain) in [
            (ProcessVersion::V1, V2Minor::V2_2, 0.25),
            (ProcessVersion::V2, V2Minor::V2_0, 0.25),
            (ProcessVersion::V2, V2Minor::V2_1, 0.25),
            (ProcessVersion::V2, V2Minor::V2_2, 0.075),
        ] {
            let settings = DevelopSettings {
                process_version: version,
                v2_minor: minor,
                ..Default::default()
            };
            for amount in [-50., 50.] {
                let wheel = GradeWheel {
                    luma: amount,
                    ..Default::default()
                };
                for grade in [
                    ColorGrade {
                        global: wheel,
                        ..Default::default()
                    },
                    ColorGrade {
                        midtones: wheel,
                        ..Default::default()
                    },
                ] {
                    let pass = GradePass::prepare(&grade, &settings).unwrap();
                    let expected = 0.5 + gain * amount / 100.;
                    assert_eq!(pass.apply([0.5; 3]), [expected; 3]);
                    assert_eq!(pass.apply([0.; 3]), [0.; 3]);
                    assert_eq!(pass.apply([1.; 3]), [1.; 3]);
                }
                let grade = ColorGrade {
                    shadows: wheel,
                    highlights: wheel,
                    ..Default::default()
                };
                assert!(GradePass::prepare(&grade, &settings) == GradePass::from_grade(&grade));
            }
        }
    }
}
