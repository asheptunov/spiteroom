//! Match the horizontal and vertical footprint of each color in a native
//! X-Trans denoise guide. A neutral edge must not become a color signal.
use super::{smoothstep, Frame};
use crate::denoise::{chroma_sensitivity, chroma_variance};

pub(super) struct Tile {
    bin: [usize; 36],
    sensitivity: f32,
}

impl Tile {
    // Only built for a validated X-Trans CFA, including shifted origins.
    pub(super) fn new(frame: &Frame<'_>, iso: Option<u32>) -> Self {
        let mut bin = [0; 36];
        for (src, dst) in frame.cfa_plane.chunks_exact(6).zip(bin.chunks_exact_mut(6)) {
            let sparse = src.iter().filter(|&&p| p == 1).count() == 2;
            for (&plane, slot) in src.iter().zip(dst) {
                *slot = if sparse && plane == 1 { 3 } else { plane };
            }
        }
        Self {
            bin,
            sensitivity: chroma_sensitivity(iso),
        }
    }

    #[inline]
    pub(super) fn sample(&self, frame: &Frame<'_>, x: usize, y: usize) -> [f32; 3] {
        let mut sum = [0.; 4];
        let mut energy = [0.; 4];
        for j in y..y + 6 {
            for i in x..x + 6 {
                let p = (j % 6) * 6 + i % 6;
                let v = (frame.samples[j * frame.width + i] as f32 - frame.black[p])
                    * frame.inv_range[p];
                let bin = self.bin[p];
                sum[bin] += v;
                energy[bin] += v * v;
            }
        }
        // Every row (and column) has either one red, four greens and one
        // blue or two of each color. The four isolated greens lie at the
        // intersections of the latter rows and columns. Weighting each by
        // 1/8 and each clustered green by 1/32 matches R and B on both axes.
        let [r, clustered, b, isolated] = sum;
        let balanced = clustered / 32. + isolated / 8.;
        // Equal weights minimize variance in smooth regions. Only trust the
        // spatial correction as green variation exceeds the sensor noise.
        // Keep the guide independent of the Color Detail slider.
        let g = (clustered + isolated) / 20.;
        let expected = chroma_variance(self.sensitivity, g);
        let variance = (energy[1] + energy[3]) / 20. - g * g;
        let amount = smoothstep(1.5 * expected, 4. * expected, variance);
        [r / 8., g + amount * (balanced - g), b / 8.]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::tests::{synth_raw, XTRANS};

    #[test]
    fn all_phases_mix_both_sides_in_the_same_proportion_for_each_channel() {
        let dark = [0.02, 0.04, 0.06];
        let bright = [0.9, 0.7, 0.4];
        for vertical in [false, true] {
            for edge in 1..6 {
                let mut raw = synth_raw(12, 12, 65535, [1.; 4], None, |_, _| 0);
                raw.metadata.cfa_pattern = XTRANS.into();
                raw.metadata.black_levels = (0..36).map(|p| 90. + p as f32).collect();
                for y in 0..6 {
                    for x in 0..6 {
                        // Repeating the edge every six cells puts every
                        // possible guide origin over the same two colors.
                        for (i, sample) in raw.samples.iter_mut().enumerate() {
                            let (col, row) = (i % 12, i / 12);
                            let p = row % 6 * 6 + col % 6;
                            let pos = if vertical { col + 6 - x } else { row + 6 - y };
                            let c = raw.metadata.cfa_color_at(row, col).plane();
                            let v = if pos % 6 < edge { dark[c] } else { bright[c] };
                            let black = raw.metadata.black_levels[p];
                            *sample = (black + (65535. - black) * v).round() as u16;
                        }
                        let frame = Frame::new(&raw);
                        let rgb = Tile::new(&frame, Some(100)).sample(&frame, x, y);
                        let weight = |c: usize| (rgb[c] - dark[c]) / (bright[c] - dark[c]);
                        assert!((weight(0) - weight(1)).abs() < 0.0001);
                        assert!((weight(2) - weight(1)).abs() < 0.0001);
                        assert!(weight(1) > 0. && weight(1) < 1.);
                    }
                }
            }
        }
    }

    #[test]
    fn small_green_differences_in_a_noisy_shadow_keep_equal_weights() {
        let mut raw = synth_raw(12, 12, 65535, [1.; 4], None, |x, _| {
            if x % 3 == 2 {
                1010
            } else {
                998
            }
        });
        raw.metadata.cfa_pattern = XTRANS.into();
        raw.metadata.black_levels = vec![1000.; 36];
        let frame = Frame::new(&raw);
        let g = Tile::new(&frame, Some(6400)).sample(&frame, 0, 0)[1];
        // Four samples at +10 and sixteen at -2. Preserve both signs.
        assert!((g - 0.4 / 64535.).abs() < 1e-8);
    }
}
