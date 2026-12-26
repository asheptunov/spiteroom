//! Decide how far one red or blue sample may correct the green beside it (#715).
//!
//! Each red or blue site has two estimates of green. One follows edges and
//! averages several samples, so it is smooth but can miss the finest detail. The
//! other comes from the site's own sample, so it is sharp but turns that sample's
//! noise, and any fine color change, into light and dark dots.
//!
//! Red and blue sites are separate witnesses. Real brightness detail opens the
//! same gap between the two estimates at both. Noise and color do not. Use a
//! site's own sample as far as its neighbors of the other color agree.

/// Neighbors needed on each side: a 7x7 window, and one more for its corners.
pub(super) const REACH: usize = 4;
/// Squared correlation between red and blue gaps where the correction starts and
/// where it is complete. Lower values bring jagged edges back in real photos.
/// Higher ones lose fine detail that has the same shape in every channel.
const AGREEMENT: [f32; 2] = [0.2, 0.5];
/// How many times the expected noise the gaps must exceed.
const DOUBT: f32 = 1.5;

/// A reconstructed pixel before the last two filters.
#[derive(Clone, Copy, Default)]
pub(super) struct Pixel {
    pub color: [f32; 3],
    /// Lowest value each channel may take.
    pub floor: [f32; 3],
    /// Own-sample green minus edge-directed green. Zero where green was measured.
    pub gap: f32,
    /// Variance of `gap` from sensor noise alone.
    pub noise: f32,
    /// The channel measured here.
    pub own: usize,
}

/// Correct green, and the color rebuilt from it, by the detail in each gap.
/// The outer `REACH` pixels of `pixels` only serve as neighbors.
pub(super) fn restore(pixels: &mut [Pixel], width: usize, gains: [f32; 3]) {
    let height = pixels.len() / width;
    // Own gap squared, its product with the other color's, theirs squared, noise.
    let mut terms = vec![[0.0f32; 4]; pixels.len()];
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let i = y * width + x;
            let p = &pixels[i];
            if p.own != 1 {
                let other = 0.25
                    * (pixels[i - width - 1].gap
                        + pixels[i - width + 1].gap
                        + pixels[i + width - 1].gap
                        + pixels[i + width + 1].gap);
                terms[i] = [p.gap * p.gap, p.gap * other, other * other, p.noise];
            }
        }
    }
    let mut columns = vec![[0.0f32; 4]; width];
    for y in REACH..height - REACH {
        columns.fill([0.; 4]);
        for line in terms[(y + 1 - REACH) * width..(y + REACH) * width].chunks(width) {
            for (sum, t) in columns.iter_mut().zip(line) {
                for (s, v) in sum.iter_mut().zip(t) {
                    *s += v;
                }
            }
        }
        for x in REACH..width - REACH {
            let p = &mut pixels[y * width + x];
            if p.own == 1 {
                continue;
            }
            let mut sums = [0.0f32; 4];
            for c in &columns[x + 1 - REACH..x + REACH] {
                for (s, v) in sums.iter_mut().zip(c) {
                    *s += v;
                }
            }
            let shift = p.gap * detail_share(sums);
            for (c, gain) in gains.iter().enumerate() {
                // The site's own sample is measured. Only the other two follow.
                if c != p.own {
                    p.color[c] = (p.color[c] + shift / gain).max(p.floor[c]);
                }
            }
        }
    }
}

/// The part of a gap to trust, 0 to 1.
fn detail_share([own, both, other, noise]: [f32; 4]) -> f32 {
    if own <= 0. || other <= 0. {
        return 0.;
    }
    let agreement = both * both / (own * other);
    let [from, full] = AGREEMENT;
    let clear = (1. - DOUBT * noise / own).max(0.);
    ((agreement - from) / (full - from)).clamp(0., 1.) * clear
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 48;

    /// Correct flat gray whose gaps are `gap(x, y, own)`, and return the share of
    /// all gap energy that reached green.
    fn kept(gap: impl Fn(usize, usize, usize) -> f32, noise: f32) -> f32 {
        let mut pixels: Vec<Pixel> = (0..W * W)
            .map(|i| {
                let (x, y) = (i % W, i / W);
                let own = [0, 1, 1, 2][y % 2 * 2 + x % 2];
                let measured = own == 1;
                Pixel {
                    color: [0.5; 3],
                    gap: if measured { 0. } else { gap(x, y, own) },
                    noise: if measured { 0. } else { noise },
                    own,
                    ..Default::default()
                }
            })
            .collect();
        restore(&mut pixels, W, [1.; 3]);
        let inner = |i: &usize| {
            (REACH..W - REACH).contains(&(i % W)) && (REACH..W - REACH).contains(&(i / W))
        };
        let (mut moved, mut all) = (0., 0.);
        for i in (0..W * W).filter(inner) {
            let p = &pixels[i];
            assert_eq!(p.color[p.own], 0.5, "a measured sample moved");
            moved += (p.color[1] - 0.5).powi(2);
            all += p.gap * p.gap;
        }
        moved / all
    }

    fn wave(x: usize, y: usize) -> f32 {
        0.05 * (2.2 * x as f32 + 0.4 * y as f32).sin()
    }

    #[test]
    fn detail_that_red_and_blue_both_see_is_restored() {
        assert!(kept(|x, y, _| wave(x, y), 1e-6) > 0.95);
    }

    #[test]
    fn color_detail_and_noise_are_not_copied_into_green() {
        // Fine detail in red alone is a color change.
        let red = kept(|x, y, own| if own == 0 { wave(x, y) } else { 0. }, 1e-6);
        assert!(red < 0.01, "red detail kept {red}");
        let speckle = |x: usize, y: usize, _| {
            let v = (x as f32 * 12.9898 + y as f32 * 78.233).sin() * 43758.547;
            0.1 * (v - v.floor() - 0.5)
        };
        let noise = kept(speckle, 0.01 / 12.);
        assert!(noise < 0.01, "noise kept {noise}");
        // The same detail counts for nothing below the expected noise.
        assert!(kept(|x, y, _| wave(x, y), 0.01) == 0.);
    }
}
