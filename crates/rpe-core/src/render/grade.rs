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
    fn new(wheel: GradeWheel, gain: f32, tint_gain: f32) -> Self {
        let mut tint = color::hsv_to_rgb(wheel.hue, 1.0, 1.0);
        let tint_luma = display_luma(tint);
        let strength = wheel.sat.clamp(0.0, 100.0) / 100.0 * tint_gain;
        for channel in &mut tint {
            *channel = (*channel - tint_luma) * strength;
        }
        PreparedGradeWheel {
            tint,
            luma: wheel.luma.clamp(-100.0, 100.0) / 100.0 * gain,
        }
    }
}

/// On a neutral ramp, opposite Global hues produce nearly equal and
/// opposite shifts in the square root of linear ProPhoto channels.
/// A display-space tint misses the stronger red response of cool hues.
#[derive(Clone, PartialEq)]
struct GlobalTint {
    from_srgb: [[f32; 3]; 3],
    direction: [f32; 3],
}

impl GlobalTint {
    fn new(wheel: GradeWheel) -> Self {
        let amount = wheel.sat.clamp(0., 100.) / 100.;
        let direction = color::hsv_to_rgb(wheel.hue, 1., 1.).map(|v| (2. * v - 1.) * amount);
        Self {
            from_srgb: color::invert3(&color::WorkingSpace::LinearProPhoto.to_linear_srgb_matrix())
                .expect("fixed ProPhoto primaries"),
            direction,
        }
    }

    #[inline]
    fn apply(&self, display: [f32; 3]) -> [f32; 3] {
        if display == [0.; 3] || display == [1.; 3] {
            return display;
        }
        let wide = color::mat3_apply(&self.from_srgb, display.map(color::srgb_linearize));
        let tinted = std::array::from_fn(|i| {
            let v = wide[i].clamp(0., 1.).sqrt();
            // Fit to neutral steps at 25, 60 and 100 saturation. Taper
            // at both endpoints, with a little more reach above midgray.
            let shifted = v + self.direction[i] * v * (1. - v) * (0.32 + 0.16 * v);
            shifted * shifted
        });
        color::WorkingSpace::LinearProPhoto
            .to_linear_srgb(tinted)
            .map(color::srgb_gamma)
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
    global_tint: Option<GlobalTint>,
    edges: [f32; 4],
    tint_edges: Option<[f32; 4]>,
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
        // Shadow and highlight tints overlap through the middle of the
        // range. Their luminance controls keep the narrower bands above.
        let tint_gain = if calibrated {
            0.35 + 0.30 * (blending - 0.5).max(0.)
        } else {
            GRADE_TINT_GAIN
        };
        let tint_edges = (calibrated && (grade.shadows.sat > 0. || grade.highlights.sat > 0.))
            .then(|| {
                // Use the same Balance travel as the luminance bands.
                // At default Blending the warm/cool ramp crosses over
                // from 0 to 0.8 for shadows and 0.2 to 1 for highlights.
                let shift = 0.25 * balance;
                let center = 0.3 + 0.4 * blending * blending;
                let width = 0.25 + 0.3 * blending;
                [
                    center - shift - width,
                    center - shift + width,
                    1. - center - shift - width,
                    1. - center - shift + width,
                ]
            });
        let global_tint =
            (calibrated && grade.global.sat > 0.).then(|| GlobalTint::new(grade.global));
        let mut global = PreparedGradeWheel::new(grade.global, broad_gain, GRADE_TINT_GAIN);
        if global_tint.is_some() {
            global.tint = [0.; 3];
        }
        Some(GradePass {
            tint_edges,
            shadows: PreparedGradeWheel::new(grade.shadows, GRADE_LUMA_GAIN, tint_gain),
            midtones: PreparedGradeWheel::new(grade.midtones, broad_gain, GRADE_TINT_GAIN),
            highlights: PreparedGradeWheel::new(grade.highlights, GRADE_LUMA_GAIN, tint_gain),
            global,
            global_tint,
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

        let (shadow_tint, highlight_tint) = match self.tint_edges {
            Some([a, b, c, d]) => {
                // Limit the extra tint on colors already near the gamut boundary.
                let [red, green, blue] = display;
                let span = (red.max(green).max(blue) - red.min(green).min(blue)).min(1.);
                let chroma_guard = 1. - span * span;
                (
                    (1. - smoothstep(a, b, y)) * chroma_guard,
                    smoothstep(c, d, y) * chroma_guard,
                )
            }
            None => (shadow_weight, highlight_weight),
        };
        // Keep the band and luminance weights tied to the original pixel.
        let base = self
            .global_tint
            .as_ref()
            .map_or(display, |tint| tint.apply(display));
        let mut out = std::array::from_fn(|channel| {
            base[channel]
                + (self.shadows.tint[channel] * shadow_tint
                    + self.midtones.tint[channel] * midtone_weight
                    + self.highlights.tint[channel] * highlight_tint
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

    fn split_tint(grade: &ColorGrade, gray: f32) -> [f32; 3] {
        let settings = DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: V2Minor::V2_2,
            ..Default::default()
        };
        GradePass::prepare(grade, &settings)
            .unwrap()
            .apply([gray; 3])
    }

    #[test]
    fn global_tint_tracks_opposite_hues_on_the_adobe_gray_ramp() {
        for (hue, expected) in [(30., [177., 138., 123.]), (210., [99., 146., 161.])] {
            let grade = ColorGrade {
                global: GradeWheel {
                    hue,
                    sat: 60.,
                    luma: 0.,
                },
                ..Default::default()
            };
            let mid = split_tint(&grade, 142. / 255.);
            for (v, reference) in mid.into_iter().zip(expected) {
                assert!((v * 255. - reference).abs() < 6., "{mid:?}");
            }
            assert_eq!(split_tint(&grade, 0.), [0.; 3]);
            assert_eq!(split_tint(&grade, 1.), [1.; 3]);
            for (version, minor) in [
                (ProcessVersion::V1, V2Minor::V2_2),
                (ProcessVersion::V2, V2Minor::V2_0),
                (ProcessVersion::V2, V2Minor::V2_1),
            ] {
                let settings = DevelopSettings {
                    process_version: version,
                    v2_minor: minor,
                    ..Default::default()
                };
                assert!(GradePass::prepare(&grade, &settings) == GradePass::from_grade(&grade));
            }
        }
    }

    #[test]
    fn v2_2_shadow_and_highlight_tints_reach_across_middle_gray() {
        let warm = GradeWheel {
            hue: 30.,
            sat: 60.,
            luma: 0.,
        };
        let shadows = ColorGrade {
            shadows: warm,
            ..Default::default()
        };
        let highlights = ColorGrade {
            highlights: warm,
            ..Default::default()
        };
        for grade in [shadows, highlights] {
            let mid = split_tint(&grade, 0.5);
            // The neutral Adobe ramp has about 15 levels of warm tint here.
            assert!((0.04..0.09).contains(&(mid[0] - mid[2])));
            assert!((display_luma(mid) - 0.5).abs() < 1e-6);
            assert_eq!(split_tint(&grade, 0.), [0.; 3]);
            assert_eq!(split_tint(&grade, 1.), [1.; 3]);
            for (version, minor) in [
                (ProcessVersion::V1, V2Minor::V2_2),
                (ProcessVersion::V2, V2Minor::V2_0),
                (ProcessVersion::V2, V2Minor::V2_1),
            ] {
                let settings = DevelopSettings {
                    process_version: version,
                    v2_minor: minor,
                    ..Default::default()
                };
                let old = GradePass::prepare(&grade, &settings).unwrap();
                assert_eq!(old.apply([0.5; 3]), [0.5; 3]);
            }
        }
    }

    #[test]
    fn balance_favors_one_tint_and_blending_widens_the_overlap() {
        let mut grade = ColorGrade {
            highlights: GradeWheel {
                hue: 30.,
                sat: 60.,
                luma: 0.,
            },
            shadows: GradeWheel {
                hue: 210.,
                sat: 60.,
                luma: 0.,
            },
            balance: 50.,
            ..Default::default()
        };
        let warm = split_tint(&grade, 0.5);
        grade.balance = -50.;
        let cool = split_tint(&grade, 0.5);
        assert!(warm[0] > warm[2] && cool[0] < cool[2]);
        grade.balance = 0.;
        grade.shadows.sat = 0.;
        let mut previous = 0.;
        for blending in [0., 25., 50., 75., 100.] {
            grade.blending = blending;
            let mid = split_tint(&grade, 0.5);
            let tint = mid[0] - mid[2];
            assert!(tint > previous);
            previous = tint;
        }
    }

    #[test]
    fn fully_saturated_colors_resist_split_tints() {
        let settings = DevelopSettings {
            process_version: ProcessVersion::V2,
            v2_minor: V2Minor::V2_2,
            ..Default::default()
        };
        let wheel = GradeWheel {
            hue: 210.,
            sat: 100.,
            luma: 0.,
        };
        let grade = ColorGrade {
            shadows: wheel,
            highlights: wheel,
            ..Default::default()
        };
        let pass = GradePass::prepare(&grade, &settings).unwrap();
        let red = [1., 0., 0.];
        assert_eq!(pass.apply(red), red);
        let muted = [0.8, 0.2, 0.2];
        assert!(pass.apply(muted)[0] < muted[0]);
    }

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
