//! Highlights and Shadows of V2.2. Each photo has one pivot brightness.
//! Shadows changes what lies below it, Highlights what lies above, both in
//! proportion to the distance. The distance is measured on a smoothed photo,
//! so texture keeps its contrast. `docs/scene-tone.md` explains the model.
use super::{
    color::WorkingSpace, denoise, haze::Cells, is_cancelled, roi, smoothstep, AtomicBool,
    DecodedRaw, WorkingImage,
};
pub(super) mod contrast;
mod stops;
mod tones;
use stops::{exp2, log2};
use tones::{quantile, Tones};

type Rgb = [f32; 3];

/// Darker values count as this many stops below sensor white.
const FLOOR: f32 = 1. / 8192.;
/// The smoothing window reaches this share of the longer side.
const REACH: usize = 15;
/// Brightness steps below about this many stops squared are smoothed away.
const EDGE: f32 = 1.;
/// Rounds the corner at the pivot, in stops.
const CORNER: f32 = 0.1;
/// Positive Shadows eases off towards black. At this multiple of the
/// distance to the darkest area, half of the lift is left.
const EASE: f32 = 1.28;

/// Detail within about this many stops of its surroundings counts as texture
/// and keeps its contrast.
const TEXTURE: f32 = 2.;
/// Between these differences in stops, neighboring cells go from texture to edge.
const EDGE_STEP: (f32, f32) = (0.5, 1.5);
/// Steepest that the change may run against brightness. At 1, dark and bright
/// tones would swap places.
const MAX_FALL: f32 = 0.98;

/// A mask acts this much stronger than the global slider.
pub(super) const MASK_GAIN: f64 = 1.2;

/// Luminance of a camera color, in stops.
#[inline]
fn brightness([r, g, b]: Rgb, weights: Rgb) -> f32 {
    let light = r * weights[0] + g * weights[1] + b * weights[2];
    // A NaN compares false and takes the floor too.
    log2(if light > FLOOR { light } else { FLOOR })
}

/// Weights that turn a camera color into luminance at the photo's own white
/// balance, so the White balance sliders don't move the pivot.
fn luminance_weights(raw: &DecodedRaw, wb: Rgb) -> Rgb {
    let space = WorkingSpace::LinearProPhoto;
    let camera = space.camera_matrix(&raw.metadata.color_matrix);
    let light = space.to_xyz_matrix()[1];
    std::array::from_fn(|c| wb[c] * (0..3).map(|row| light[row] * camera[row][c]).sum::<f32>())
}

/// At high ISO the sensor reads the same `offset` above black in all channels.
/// Next to a gray of that brightness, it has a color. Its brightness is zero.
fn offset_tint(offset: f32, weights: Rgb, wb: Rgb) -> Rgb {
    let light = |c: Rgb| c.iter().zip(weights).map(|(v, w)| v * w).sum::<f32>();
    let gray = wb.map(f32::recip);
    let level = light([offset; 3]) / light(gray);
    gray.map(|v| offset - level * v)
}

/// 1 where a cell and those around it are about equally bright. 0 next to a
/// strong edge: there the average of a cell mixes both sides, and following it
/// would put a light rim around dark leaves in front of the sky.
fn texture_share(light: &[f32], (width, height): (usize, usize), k: usize) -> f32 {
    let (x, y) = (k % width, k / width);
    let (mut low, mut high) = (light[k], light[k]);
    for j in y.saturating_sub(1)..(y + 2).min(height) {
        for v in &light[j * width..][x.saturating_sub(1)..(x + 2).min(width)] {
            (low, high) = (low.min(*v), high.max(*v));
        }
    }
    1. - smoothstep(EDGE_STEP.0, EDGE_STEP.1, high - low)
}

/// `max(t, 0)` with a rounded corner.
#[inline]
fn hinge(t: f32) -> f32 {
    0.5 * (t + (t * t + 4. * CORNER * CORNER).sqrt())
}

/// Everything that depends on the photo alone, not on the sliders.
#[derive(Debug)]
pub(super) struct Model {
    width: usize,
    height: usize,
    weights: Rgb,
    /// Color that the sensor adds everywhere, without its brightness.
    tint: Rgb,
    tones: Tones,
    /// For each cell: slope and offset of the smoothed brightness, its plain
    /// brightness, and how much of its contrast is texture.
    map: Vec<[f32; 4]>,
    /// Distance from the pivot at which the lift of Shadows is halved.
    ease: f32,
}

impl Model {
    pub(super) fn measure(
        head: &WorkingImage,
        raw: &DecodedRaw,
        wb: Rgb,
        cancel: Option<&AtomicBool>,
    ) -> Option<Self> {
        let cells = head.haze_cache.cells(raw, cancel)?;
        let weights = luminance_weights(raw, wb);
        let tint = offset_tint(crate::dcp::sensor_offset(raw.metadata.iso), weights, wb);
        Self::fit(&cells, weights, cancel).map(|model| Self { tint, ..model })
    }

    fn fit(cells: &Cells, weights: Rgb, cancel: Option<&AtomicBool>) -> Option<Self> {
        let light: Vec<_> = cells
            .camera
            .iter()
            .map(|&c| brightness(c, weights))
            .collect();
        let mut sorted = light.clone();
        sorted.sort_unstable_by(f32::total_cmp);
        let tones = Tones::measure(&sorted);

        // `smoothed` rises up to 1.25 times as fast as `slope` says.
        let steepest =
            (MAX_FALL - tones.own_slope()) / (1.25 * tones.shadows.max(tones.highlights));

        // A guided filter with the brightness as its own guide.
        let (width, height) = (cells.width, cells.height);
        let radius = (width.max(height) / REACH).max(1);
        let blur = |plane: &[f32]| denoise::box_blur(plane, width, height, radius, cancel);
        let mean = blur(&light)?;
        let squares: Vec<_> = light.iter().map(|v| v * v).collect();
        let slope: Vec<_> = blur(&squares)?
            .iter()
            .zip(&mean)
            .map(|(square, m)| {
                let variance = (square - m * m).max(0.);
                (variance / (variance + EDGE)).min(steepest)
            })
            .collect();
        let offset: Vec<_> = slope.iter().zip(&mean).map(|(a, m)| m * (1. - a)).collect();
        let map: Vec<_> = blur(&slope)?
            .into_iter()
            .zip(blur(&offset)?)
            .zip(&light)
            .enumerate()
            .map(|(k, ((a, b), v))| [a, b, *v, texture_share(&light, (width, height), k)])
            .collect();
        let mut smooth: Vec<_> = map.iter().map(|[a, b, v, _]| a * v + b).collect();
        smooth.sort_unstable_by(f32::total_cmp);
        let depth = (tones.pivot - quantile(&smooth, 0.002)).max(0.5);
        (!is_cancelled(cancel)).then_some(Self {
            width,
            height,
            weights,
            tint: [0.; 3],
            tones,
            map,
            ease: EASE * depth,
        })
    }

    #[inline]
    fn smoothed(&self, [u, v]: [f32; 2], ev: f32) -> f32 {
        let axis = |s: f32, n: usize| {
            let t = (s * n as f32 - 0.5).clamp(0., (n - 1) as f32);
            let i = t as usize;
            (i, (i + 1).min(n - 1), t - i as f32)
        };
        let (x0, x1, tx) = axis(u, self.width);
        let (y0, y1, ty) = axis(v, self.height);
        let mix = |a: [f32; 4], b: [f32; 4], t: f32| -> [f32; 4] {
            std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
        };
        let row = |y: usize| {
            let row = &self.map[y * self.width..][..self.width];
            mix(row[x0], row[x1], tx)
        };
        let [slope, offset, cell, texture] = mix(row(y0), row(y1), ty);
        // Close to its surroundings a pixel takes their brightness, so texture
        // moves as one. Far from them it keeps its own.
        let away = cell - ev;
        let q = 1. + away * away / (TEXTURE * TEXTURE);
        slope * (ev + texture * away / (q * q)) + offset
    }

    /// Change in stops for a pixel. The amounts run from -1 to 1.
    #[inline]
    fn change(&self, uv: [f32; 2], ev: f32, [highlights, shadows]: [f32; 2]) -> f32 {
        let t = &self.tones;
        let distance = self.smoothed(uv, ev) - t.pivot;
        let mut below = t.shadows * hinge(-distance);
        if shadows > 0. {
            let r = hinge(-distance) / self.ease;
            below /= 1. + r * r * r;
        }
        let mut reach = hinge(distance);
        if highlights < 0. && t.recovery > 0. {
            // The lower threshold overlaps the lift of Shadows. Blend in
            // at most 1 - shadows of the new response so their combined
            // slope stays within MAX_FALL. Ease out as the lift grows.
            let free = 1. - shadows.max(0.);
            reach += free * free * (hinge(distance + t.recovery) - reach);
        }
        let above = t.highlights * reach;
        (highlights + shadows).clamp(-1., 1.) * t.own(ev) + shadows * below + highlights * above
    }
}

/// The model at the coordinates of one working image, for one edit.
#[derive(Clone, Copy)]
pub(super) struct Balance<'a> {
    model: &'a Model,
    origin: (f32, f32),
    scale: [f32; 2],
    amounts: [f32; 2],
}

impl<'a> Balance<'a> {
    pub(super) fn new(model: &'a Model, head: &WorkingImage, raw: &DecodedRaw) -> Self {
        let (_, _, w, h) = roi(raw);
        Self {
            model,
            origin: head.origin,
            scale: [w, h].map(|size| head.downsample as f32 / size as f32),
            amounts: [0.; 2],
        }
    }

    /// Slider values from -100 to 100. Masks can add up to more.
    pub(super) fn with_amounts(self, highlights: f32, shadows: f32) -> Self {
        Self {
            amounts: [highlights, shadows].map(|v| (v * 0.01).clamp(-1., 1.)),
            ..self
        }
    }

    /// One gain for all channels keeps the color of a pixel. The tint of the
    /// sensor's own offset stays as it is, because Camera tone removes it later.
    /// Lifted 30 times it would turn black fur purple.
    #[inline]
    pub(super) fn apply(&self, x: usize, y: usize, camera: Rgb) -> Rgb {
        if self.amounts == [0.; 2] {
            return camera;
        }
        let uv = [
            (self.origin.0 + x as f32 + 0.5) * self.scale[0],
            (self.origin.1 + y as f32 + 0.5) * self.scale[1],
        ];
        let ev = brightness(camera, self.model.weights);
        let gain = exp2(self.model.change(uv, ev, self.amounts));
        std::array::from_fn(|c| {
            let tint = self.model.tint[c];
            (camera[c] - tint) * gain + tint
        })
    }
}

#[cfg(test)]
#[path = "scene_balance/tests.rs"]
mod tests;
