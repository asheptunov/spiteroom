//! What Highlights and Shadows need to know about the tones of one photo.
//! All brightness is in stops.
use super::stops::{exp2, log2, power};

/// Numbers fitted to Lightroom exports. `docs/scene-tone.md` explains them.
mod fit {
    pub(super) const PIVOT_SHIFT: f32 = 0.079;
    pub(super) const PIVOT_SKEW: f32 = 0.13;
    pub(super) const LEVEL: f32 = 0.0518;
    pub(super) const LEVEL_RANGE: f32 = 1.545;
    pub(super) const LEVEL_PEAKS: f32 = 0.7225;
    pub(super) const SHADOWS: f32 = 0.7275;
    pub(super) const SHADOWS_LIGHT: f32 = 0.408;
    pub(super) const SHADOWS_NEAR: f32 = -0.182;
    pub(super) const HIGHLIGHTS: f32 = 0.511;
    pub(super) const HIGHLIGHTS_NEAR: f32 = -0.205;
}

/// Above this a slider would turn brightness order around.
const MAX_STRENGTH: f32 = 0.95;
/// Steepest slope of `Tones::own`.
const MAX_OWN_SLOPE: f32 = 0.3;
/// A photo with hardly any range still gets a slope over this many stops.
const MIN_SIDE: f32 = 0.3;
const BINS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Tones {
    /// Shadows acts below this brightness and Highlights above it.
    pub(super) pivot: f32,
    /// How far lowering Highlights may reach below the pivot, in stops.
    pub(super) recovery: f32,
    /// The darkest and the brightest tone, without outliers.
    pub(super) low: f32,
    pub(super) high: f32,
    /// Change at the pivot, which both sliders share.
    pub(super) level: f32,
    /// Stops of change per stop of distance from the pivot.
    pub(super) shadows: f32,
    pub(super) highlights: f32,
}

/// The value below which `share` of a sorted list lies.
pub(super) fn quantile(sorted: &[f32], share: f32) -> f32 {
    sorted[((sorted.len() - 1) as f32 * share) as usize]
}

/// How much the tones cluster: 1 for an even spread, more with peaks.
fn peaks(sorted: &[f32], low: f32, range: f32) -> f32 {
    let mut bins = [0_u32; BINS];
    if range <= 0. {
        return 1.;
    }
    for v in sorted {
        let at = (v - low) / range * BINS as f32;
        if (0. ..=BINS as f32).contains(&at) {
            bins[(at as usize).min(BINS - 1)] += 1;
        }
    }
    let n = sorted.len() as f32;
    bins.map(|b| (b as f32 / n) * (b as f32 / n))
        .iter()
        .sum::<f32>()
        * BINS as f32
}

impl Tones {
    /// `sorted` holds the brightness of equally large parts of the photo.
    pub(super) fn measure(sorted: &[f32]) -> Self {
        // Sums run in f64, so the order of 65,536 cells barely matters.
        let n = sorted.len() as f64;
        let mean = |f: &dyn Fn(f32) -> f32| {
            (sorted.iter().map(|&v| f64::from(f(v))).sum::<f64>() / n) as f32
        };
        let middle = mean(&|v| v);
        let spread = mean(&|v| (v - middle) * (v - middle));
        let skew = mean(&|v| (v - middle) * (v - middle) * (v - middle));
        let skew = if spread > 1e-6 { skew / spread } else { 0. };
        // The average of the square root of brightness, then its square.
        let base = 2. * log2(mean(&|v| exp2(0.5 * v)));
        let pivot = base + fit::PIVOT_SHIFT + fit::PIVOT_SKEW * skew;
        // A few bright areas against a dark background can pull the pivot
        // several stops above most of the scene. Once standardized skewness
        // exceeds one, extend recovery by the excess in stops, at most to
        // the mean log brightness. Keep the pivot for the other controls.
        let recovery = (skew - spread.sqrt()).min(pivot - middle).max(0.);

        let (low, high) = (quantile(sorted, 0.002), quantile(sorted, 0.998));
        let range = high - low;
        let level = fit::LEVEL
            * power(range / 6., fit::LEVEL_RANGE)
            * power(peaks(sorted, low, range), fit::LEVEL_PEAKS);
        let light = mean(&|v| (v - pivot).max(0.)).max(0.05);
        let near = mean(&|v| f32::from((v - pivot).abs() < 0.5)).max(0.02) / 0.22;
        let side = (high - pivot).min(pivot - low).max(MIN_SIDE);
        Self {
            pivot,
            recovery,
            low,
            high,
            level: level.min(1.).min(MAX_OWN_SLOPE * side),
            shadows: (fit::SHADOWS
                * power(light, fit::SHADOWS_LIGHT)
                * power(near, fit::SHADOWS_NEAR))
            .min(MAX_STRENGTH),
            highlights: (fit::HIGHLIGHTS * power(near, fit::HIGHLIGHTS_NEAR)).min(MAX_STRENGTH),
        }
    }

    /// The steepest slope of `own`, up or down.
    pub(super) fn own_slope(&self) -> f32 {
        let side = (self.high - self.pivot).min(self.pivot - self.low);
        self.level / side.max(MIN_SIDE)
    }

    /// The part of the change that depends on a pixel's own brightness:
    /// full at the pivot, none at the darkest and the brightest tone.
    #[inline]
    pub(super) fn own(&self, ev: f32) -> f32 {
        let share = if ev > self.pivot {
            (self.high - ev) / (self.high - self.pivot).max(MIN_SIDE)
        } else {
            (ev - self.low) / (self.pivot - self.low).max(MIN_SIDE)
        };
        self.level * share.clamp(0., 1.)
    }
}
