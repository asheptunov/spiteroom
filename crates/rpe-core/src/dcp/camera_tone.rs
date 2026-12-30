//! Camera tone in scene light (#715): a black point for each photo, then one
//! fitted curve in linear ProPhoto RGB.
//!
//! The earlier Camera tone runs its curve after conversion to sRGB and rolls
//! highlights off first. This one follows Lightroom more closely. It keeps
//! scene values above white up to the curve, sets black from the darkest part of
//! the photo, and clips to sRGB last.
mod levels;
use super::{HsvTable, PreparedProfile};
use crate::calibration::MonotoneSpline;
use crate::color::{srgb_gamma, srgb_linearize, WorkingSpace};

/// Scene light in stops from white, and the curve's sRGB-encoded output. Fitted to
/// Lightroom's Adobe Standard and Adobe Color renderings of 12 photos and checked
/// on 10 others.
const STOPS: [f32; 14] = [
    -11., -9., -7.5, -6., -5., -4., -3., -2.2, -1.5, -0.8, 0., 0.8, 1.6, 2.6,
];
const OUTPUT: [f32; 14] = [
    -0.01858, 0.00178, 0.02052, 0.07037, 0.13446, 0.24073, 0.38786, 0.53176, 0.67482, 0.80659,
    0.90868, 0.96845, 0.98102, 1.02730,
];
/// The same for V2.2, with [`super::NaturalSpline`] for the look's curve and black
/// from [`sensor_black`]. The earlier fit left most dark tones about one unit of
/// lightness too bright. Fitted to 20 photos, and each was also predicted from the
/// others. Three files whose exposure differs from Lightroom's were left out.
const OUTPUT_V2_2: [f32; 14] = [
    -0.01858, 0.00982, 0.02793, 0.07233, 0.13280, 0.23357, 0.37647, 0.53381, 0.67937, 0.80599,
    0.90990, 0.96654, 1.00351, 1.02730,
];

/// Which fitted curve an edit uses. A saved edit keeps that of its version.
#[derive(Clone, Copy)]
pub(crate) enum ToneFit {
    V2_1,
    V2_2,
}

impl ToneFit {
    fn output(self) -> &'static [f32; 14] {
        match self {
            Self::V2_1 => &OUTPUT,
            Self::V2_2 => &OUTPUT_V2_2,
        }
    }

    /// How far below scene brightness `light` the camera profile's look table and
    /// the creative look's table are read.
    ///
    /// Until V2.1 the profile's table was read at scene brightness, which made
    /// middle tones too colorful. Both were fitted together to 12 photos and
    /// checked on photos left out of the fit.
    fn table_scales(self, light: f32) -> [f32; 2] {
        match self {
            Self::V2_1 => [1., look_scale(light)],
            Self::V2_2 => {
                let stops = light.max(1e-5).log2();
                let ease = |dark: f32, bright: f32, middle: f32| {
                    dark + (bright - dark) / (1. + ((middle - stops) / 0.35).exp())
                };
                [ease(0.604, 0.995, -0.848), ease(0.823, 0.479, -0.679)]
            }
        }
    }
}

/// How the channel between the lightest and darkest is placed: 0 keeps its
/// position in linear light, 1 in encoded light. By encoded brightness.
const LEVELS: [f32; 7] = [0., 0.15, 0.3, 0.5, 0.7, 0.85, 1.];
const ENCODED: [f32; 7] = [
    0.11700, 0.12462, 0.17422, 0.26575, 0.72229, 0.90240, 0.88571,
];

/// Lightroom reads creative look tables below scene brightness, and in bright
/// areas further below, as if highlights were rolled off first. One factor for
/// all light turned bright oranges yellow. Fitted to its Adobe Color renderings
/// of 13 photos and checked on photos left out of the fit.
fn look_scale(light: f32) -> f32 {
    0.521 + (0.793 - 0.521) / (1. + (light / 0.44).powi(4))
}

/// Entries by the fourth root of scene light, which spends them on shadows.
const SIZE: usize = 2048;
/// Fourth root of 2^2.6, the brightest scene light on the curve.
const TOP: f32 = 1.569_168;

/// Black level per channel for the darkest 1% of a photo, in scene units.
/// `dark` is the luminance there and `iso` adds the red and blue that high
/// sensitivities leave in shadows.
pub(crate) fn black(dark: f32, iso: Option<u32>) -> [f32; 3] {
    // A clean dark photo lifts black slightly. A hazy one sets it higher, up to
    // a limit so low-contrast scenes are not stretched.
    let level = (0.1416 * dark - 0.000_527).min(0.006_452);
    // Fitted at ISO 5000 to 12800, and close to nothing below 1000.
    let tint = 7.8e-8 * iso.unwrap_or(0).min(25_600) as f32;
    [level + tint, level, level + tint]
}

/// How far above its stated black the sensor reads, as a share of its range.
/// Three steps of a 14-bit sensor at ISO 12800.
pub(crate) fn sensor_offset(iso: Option<u32>) -> f32 {
    1.3635e-8 * iso.unwrap_or(0).min(25_600) as f32
}

/// Black level per channel since V2.2, in the scene units of `dark`, which was
/// measured at a gain of `exposure`.
///
/// At high ISO the sensor reads slightly above its stated black, by the same
/// amount in every channel. White balance and the file's own exposure turn that
/// into a color, so it differs between photos taken at the same ISO.
pub(crate) fn sensor_black(
    dark: f32,
    iso: Option<u32>,
    transform: &super::CameraTransform<'_>,
    exposure: f32,
) -> [f32; 3] {
    let level = (0.2755 * dark + 0.000_207).min(0.006_782);
    let offset = sensor_offset(iso);
    // The light it adds to a dark gray.
    let gray = transform.neutral.map(|v| v * 0.003);
    let base = transform.exposed(gray, exposure);
    let lifted = transform.exposed(gray.map(|v| v + offset), exposure);
    std::array::from_fn(|i| level + (lifted[i] - base[i]))
}

/// Bring clipped channels back to the selected white, as Lightroom always does.
/// Without it a clipped green leaves clouds pink. One clipped channel next to
/// dark ones is a real color and stays.
#[inline]
pub(super) fn unclip(camera: [f32; 3], neutral: [f32; 3]) -> [f32; 3] {
    crate::render::highlight_recovery::recover_neutral(camera, neutral.map(f32::recip), camera)
}

pub(crate) struct CameraTone {
    levels: levels::Levels,
    /// At an exposure gain of 1.
    black: [f32; 3],
    /// Encoded and linear output for each entry.
    curve: Vec<[f32; 2]>,
    /// [`ToneFit::table_scales`] for each entry of the curve.
    table_scales: Vec<[f32; 2]>,
    encoded: [f32; 256],
}

/// The entry below `light`, and the distance to the next one.
#[inline]
fn position(light: f32) -> (usize, f32) {
    let at = light.max(0.).sqrt().sqrt() * ((SIZE - 1) as f32 / TOP);
    let i = (at as usize).min(SIZE - 2);
    (i, (at - i as f32).min(1.))
}

impl CameraTone {
    /// `black` is the level at an exposure gain of 1.
    /// `finish` is the creative look's own curve, applied to encoded output.
    pub(crate) fn new(fit: ToneFit, black: [f32; 3], finish: impl Fn(f32) -> f32) -> Self {
        let base = MonotoneSpline::new(&STOPS, fit.output());
        let share = MonotoneSpline::new(&LEVELS, &ENCODED);
        let light = |i: usize| (TOP * i as f32 / (SIZE - 1) as f32).powi(4);
        let curve = (0..SIZE).map(|i| {
            let light = light(i);
            let encoded = finish(base.eval(light.max(1e-6).log2()).clamp(0., 1.)).clamp(0., 1.);
            [encoded, srgb_linearize(encoded)]
        });
        Self {
            black,
            levels: levels::Levels::default(),
            curve: curve.collect(),
            table_scales: (0..SIZE).map(|i| fit.table_scales(light(i))).collect(),
            encoded: std::array::from_fn(|i| share.eval(i as f32 / 255.).clamp(0., 1.)),
        }
    }

    pub(crate) fn with_levels(
        mut self,
        whites: f32,
        blacks: f32,
        bright: f32,
        spread: f32,
    ) -> Self {
        self.levels = levels::Levels::new(whites, blacks, bright, spread);
        self
    }

    /// Black belongs to the scene, so it scales with `exposure` like the light
    /// itself. Darkening a photo then cuts off no extra shadow.
    #[inline]
    fn subtract_black(&self, rgb: [f32; 3], exposure: f32) -> [f32; 3] {
        std::array::from_fn(|c| (rgb[c] - self.black[c] * exposure).max(0.))
    }

    /// Subtract black, then apply the profile's look and the creative look.
    pub(super) fn look(
        &self,
        profile: &PreparedProfile<'_>,
        creative: Option<&HsvTable>,
        exposed: [f32; 3],
        exposure: f32,
    ) -> [f32; 3] {
        let rgb = self.levels.apply(self.subtract_black(exposed, exposure));
        // Exact for a scale of 1, so earlier versions keep every bit.
        let scale = self.table_scale(rgb)[0];
        let look = profile
            .extended_look(rgb.map(|v| v * scale))
            .map(|v| v / scale);
        creative.map_or(look, |table| {
            let scale = self.table_scale(look)[1];
            table
                .apply_extended(look.map(|v| v * scale))
                .map(|v| v / scale)
        })
    }

    #[inline]
    fn table_scale(&self, rgb: [f32; 3]) -> [f32; 2] {
        let (i, t) = position(rgb.into_iter().fold(0., f32::max));
        let (a, b) = (self.table_scales[i], self.table_scales[i + 1]);
        std::array::from_fn(|k| a[k] + t * (b[k] - a[k]))
    }

    #[inline]
    fn sample(&self, light: f32) -> [f32; 2] {
        let (i, t) = position(light);
        let (a, b) = (self.curve[i], self.curve[i + 1]);
        [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
    }

    /// Linear ProPhoto scene light to encoded sRGB.
    #[inline]
    pub(super) fn encode(&self, rgb: [f32; 3]) -> [f32; 3] {
        if !rgb.iter().all(|v| v.is_finite()) {
            return [0.; 3];
        }
        let low = rgb[0].min(rgb[1]).min(rgb[2]);
        let high = rgb[0].max(rgb[1]).max(rgb[2]);
        let (from, to) = (self.sample(low), self.sample(high));
        let share = self.encoded[(to[0] * 255. + 0.5) as usize];
        let toned = rgb.map(|v| {
            if v == low {
                from[1]
            } else if v == high {
                to[1]
            } else {
                let at = (v - low) / (high - low);
                let linear = from[1] + at * (to[1] - from[1]);
                let encoded = srgb_linearize(from[0] + at * (to[0] - from[0]));
                linear + share * (encoded - linear)
            }
        });
        // Lightroom clips each channel here. Pulling colors towards gray
        // instead dulls oranges and reds.
        WorkingSpace::LinearProPhoto
            .to_linear_srgb(toned)
            .map(|v| srgb_gamma(v.clamp(0., 1.)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn black_follows_the_darkest_light_up_to_a_limit() {
        // No true black: lift slightly. Haze: lower, but never without end.
        assert!(black(0., None)[1] < 0.);
        assert!(black(0.02, None)[1] > black(0.01, None)[1]);
        assert_eq!(black(0.05, None), black(0.5, None));
        assert_eq!(black(0.01, None), [black(0.01, None)[1]; 3]);
        let [r, g, b] = black(0.01, Some(12_800));
        assert!(r == b && r - g > 0.0009 && r - g < 0.0011);
        assert_eq!(black(0.01, Some(25_600)), black(0.01, Some(409_600)));
    }

    /// The same sensor offset is a different color in every photo.
    #[test]
    fn sensor_black_follows_white_balance_and_the_exposure_of_the_file() {
        use super::super::*;
        let profile = CameraProfile {
            unique_camera_model: "Test".into(),
            name: "Test".into(),
            copyright: None,
            calibration_signature: None,
            embed_policy: None,
            primary: Calibration {
                illuminant: 17,
                color_matrix: crate::metadata::IDENTITY_COLOR_MATRIX,
                forward_matrix: Some(WorkingSpace::LinearProPhoto.to_xyz_matrix()),
                hue_sat_map: None,
            },
            secondary: None,
            baseline_exposure_offset: None,
            look_table: None,
            tone_curve: None,
        };
        let at = |iso, ev, exposure| {
            let mut input = CameraInput::new("Test".into(), CameraWhite::Neutral([0.5, 1., 0.25]));
            input.baseline_exposure = Some(ev);
            sensor_black(0.01, iso, &profile.transform(&input).unwrap(), exposure)
        };
        let [r, g, b] = at(None, 0., 1.);
        assert!(r == g && g == b);
        // Blue is amplified four times here, red twice.
        let high = at(Some(12_800), 0., 1.);
        let add = high.map(|v| v - g);
        assert!((add[0] / add[1] - 2.).abs() < 0.01 && (add[2] / add[1] - 4.).abs() < 0.01);
        // Two stops of file exposure amplify the offset, not the measured level.
        let bright = at(Some(12_800), 2., 1.).map(|v| v - g);
        assert!((bright[2] / add[2] - 4.).abs() < 0.01);
        assert_eq!(bright[2], at(Some(12_800), 0., 4.)[2] - g);
        assert_eq!(at(Some(25_600), 0., 1.), at(Some(409_600), 0., 1.));
    }

    #[test]
    fn darkening_a_photo_scales_black_with_the_light() {
        let tone = CameraTone::new(ToneFit::V2_2, [0.004; 3], |v| v);
        let whole = tone.subtract_black([0.01, 0.02, 0.003], 1.);
        let half = tone.subtract_black([0.005, 0.01, 0.0015], 0.5);
        for (a, b) in whole.iter().zip(half) {
            assert!((a * 0.5 - b).abs() < 1e-7);
        }
        assert_eq!(whole[2], 0.);
    }

    #[test]
    fn the_curve_is_ordered_smooth_and_keeps_the_channel_order() {
        for fit in [ToneFit::V2_1, ToneFit::V2_2] {
            check_curve(CameraTone::new(fit, [0.; 3], |v| v));
        }
    }

    fn check_curve(tone: CameraTone) {
        assert_eq!(tone.encode([0.; 3]), [0.; 3]);
        assert_eq!(tone.encode([f32::NAN, 1., 1.]), [0.; 3]);
        assert!(tone.encode([100.; 3]).iter().all(|v| *v > 0.999));
        let mut last = 0.;
        for i in 0..4000 {
            let v = tone.encode([(i as f32 / 1000.).powi(4) / 40.; 3])[1];
            assert!(v >= last - 1e-6 && v - last < 0.004, "{i}: {last} -> {v}");
            last = v;
        }
        // Warm gray, so no primary leaves sRGB.
        for level in [0.002, 0.02, 0.2, 0.8] {
            let [r, g, b] = tone.encode([level, level * 0.95, level * 0.9]);
            assert!(r > g && g > b, "{level}: {r} {g} {b}");
        }
    }

    #[test]
    fn look_tables_see_highlights_rolled_off() {
        // One factor in shadows, a lower one in highlights.
        assert!((look_scale(0.01) - look_scale(0.1)).abs() < 0.001);
        assert!(look_scale(1.) < 0.7 * look_scale(0.1));
        let [dark, bright] = [0.01, 2.].map(|light| ToneFit::V2_2.table_scales(light));
        assert!(dark[0] < 0.61 && bright[0] > 0.98);
        assert!(dark[1] > 0.81 && bright[1] < 0.49);
        // Brighter light must never read a darker entry.
        for fit in [ToneFit::V2_1, ToneFit::V2_2] {
            let mut last = [0.; 2];
            for i in 1..4000 {
                let light = (i as f32 / 1000.).powi(4) / 40.;
                let seen = fit.table_scales(light).map(|scale| light * scale);
                assert!(
                    seen[0] > last[0] && seen[1] > last[1],
                    "{light}: {last:?} -> {seen:?}"
                );
                last = seen;
            }
        }
    }

    #[test]
    fn the_look_curve_applies_after_the_base_curve() {
        let plain = CameraTone::new(ToneFit::V2_2, [0.; 3], |v| v).encode([0.2; 3]);
        let half = CameraTone::new(ToneFit::V2_2, [0.; 3], |v| v * 0.5).encode([0.2; 3]);
        assert!((half[1] - plain[1] * 0.5).abs() < 0.002);
    }
}
