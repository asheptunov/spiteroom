//! The optical correction already follows local transmission. Scale the
//! remaining display contrast by the shadow floor of the whole scene.
use super::{bounded_gain, smoothstep};

#[derive(Clone, Copy)]
pub(super) struct Removal {
    key: f32,
    depth: f32,
    contrast: f32,
    color: f32,
}

impl Removal {
    pub(super) fn fit(dark: f32, middle: f32, bright: f32) -> Self {
        // A flat wall offers little evidence of a veil. A low percentile
        // band resists isolated black pixels, while a small contribution
        // from the median reduces sensitivity to dark objects.
        let confidence = smoothstep(0.06, 0.24, bright - dark);
        let floor = ((0.9 * dark + 0.1 * middle) * confidence).clamp(0.025, 0.20);
        Self {
            key: floor * (1. + 0.5 * smoothstep(0.08, 0.18, floor)),
            depth: 0.75 + 0.25 * smoothstep(0.05, 0.16, floor),
            contrast: 0.12 + 0.82 * smoothstep(0.025, 0.20, floor),
            color: 0.15 + 0.6 * smoothstep(0.12, 0.4, floor / bright.clamp(0.25, 1.)),
        }
    }

    #[inline]
    pub(super) fn adjust(
        self,
        rgb: [f32; 3],
        y: f32,
        strength: f32,
        prior: f32,
        gain: f32,
    ) -> (f32, f32) {
        const SHADOW: f32 = 0.02;
        const ROOM: f32 = 0.002; // just over half a display code
        if y <= SHADOW || y >= 1. - ROOM {
            return (prior, gain);
        }

        // Blend the original midtone shape with a saturating reduction
        // that vanishes at both ends. Its rising slope is at most one.
        let mid = y * (1. - y) * (0.44 + 0.6 * y) * self.contrast;
        let shadow = self.depth * self.key * y / (y + self.key) * (1. - y * y);
        let endpoint = y - 0.5 * (mid + shadow);
        let full_gain = bounded_gain(rgb, y, endpoint, 1. + self.color + 0.3 * y);
        let weight = 0.9 * strength * (1.5 - 0.5 * strength);
        let mix = (1. - SHADOW / y) * (1. - ROOM / (1. - y));
        let target = prior + mix * (y + weight * (endpoint - y) - prior);
        let mut corrected = gain + mix * (1. + weight * (full_gain - 1.) - gain);

        // Reserve rounding room without forcing an already clipped channel
        // back into range. A common gain preserves the direction of chroma.
        for value in rgb {
            let d = value - y;
            let previous = prior + d * gain;
            let lo = previous.min(ROOM);
            let hi = previous.max(1. - ROOM);
            if d * corrected > hi - target {
                corrected = (hi - target) / d;
            } else if d * corrected < lo - target {
                corrected = (lo - target) / d;
            }
        }
        (target, corrected)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{display_response, Mist};

    #[test]
    fn clearing_tracks_the_shadow_floor_and_preserves_flat_neutrals() {
        let scene = |dark| {
            Mist::fit(
                (0..256).map(|i| if i < 64 { dark } else { 0.72 }).collect(),
                true,
            )
        };
        let clear = scene(0.01);
        let hazy = scene(0.21);
        let pixel = [0.44; 3];
        let prior = display_response(pixel, 0.5, None)[0];
        let a = display_response(pixel, 0.5, Some(clear))[0];
        let b = display_response(pixel, 0.5, Some(hazy))[0];
        assert!(b + 0.04 < a && a > prior && a < pixel[0]);

        for m in [clear, hazy, Mist::fit(vec![0.6; 128], true)] {
            let mut previous = vec![1.; 4097];
            for amount in 0..=100 {
                let strength = amount as f32 / 100.;
                let mut last = 0.;
                for (i, prev) in previous.iter_mut().enumerate() {
                    let rgb = [i as f32 / 4096.; 3];
                    let out = display_response(rgb, strength, Some(m));
                    assert!(
                        out[0] >= last - 1e-6 && out[0] <= *prev + 1e-6,
                        "{i} {amount} {} {last} {prev}",
                        out[0]
                    );
                    assert!(out.iter().all(|c| (*c - out[0]).abs() < 1e-6));
                    if i == 0 || i == 4096 || amount == 0 {
                        assert_eq!(rgb, out);
                    }
                    *prev = out[0];
                    last = out[0];
                }
            }
        }
    }

    #[test]
    fn removing_haze_avoids_new_endpoint_clips_and_hue_reversals() {
        let m = Mist::fit((0..128).map(|i| 0.13 + i as f32 / 200.).collect(), true);
        let code = |x: f32| (255. * x + 0.5) as u8;
        for strength in [0.001, 0.25, 0.50, 0.98, 1.] {
            for i in 0..=32 {
                for j in 0..=32 {
                    for k in 0..=32 {
                        let rgb = [i, j, k].map(|v| v as f32 / 32.);
                        let old = display_response(rgb, strength, None);
                        let next = display_response(rgb, strength, Some(m));
                        for c in 0..3 {
                            assert!((0.0..=1.0).contains(&next[c]));
                            if matches!(code(next[c]), 0 | 255) {
                                assert_eq!(code(next[c]), code(old[c]));
                            }
                            let n = (c + 1) % 3;
                            assert!((rgb[c] - rgb[n]) * (next[c] - next[n]) >= -1e-6);
                        }
                        // A single gain scales both opponent directions.
                        let cross = (next[0] - next[1]) * (rgb[1] - rgb[2])
                            - (next[1] - next[2]) * (rgb[0] - rgb[1]);
                        assert!(cross.abs() < 1e-6);
                    }
                }
            }
        }
    }
}
