//! Decide how far one red or blue sample may correct the green beside it (#715).
//!
//! Each red or blue site has two estimates of green. One follows edges and
//! averages several samples, so it is smooth but can miss the finest detail. The
//! other comes from the site's own sample, so it is sharp but turns that sample's
//! noise, and any fine color change, into light and dark dots.
//!
//! Red and blue sites are separate witnesses. Real brightness detail opens the
//! same gap between the two estimates at both. Noise and color do not. Use a
//! site's own sample as far as its neighbors of the other color agree. They sit
//! on two diagonals. Fine lines can cancel out along one of them, so the
//! diagonal that agrees better counts.

/// Neighbors needed on each side: a 7x7 window, and one more for its corners.
pub(super) const REACH: usize = 4;
/// Squared correlation between red and blue gaps where the correction starts and
/// where it is complete. Real brightness detail agrees almost fully. Lower values
/// let fine color changes through as dots and jagged edges in real photos.
/// Higher ones lose fine detail that has the same shape in every channel.
const AGREEMENT: [f32; 2] = [0.6, 0.9];
/// How many times the expected noise the gaps must exceed.
const DOUBT: f32 = 1.5;

/// Own gap squared and its noise, its products with the mean gap on the falling
/// and on the rising diagonal, those two squared, and their product.
type Terms = [f32; 7];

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
    // Only seven consecutive rows contribute. Read gap and noise ahead of
    // the correction, which writes only color. Re-sum in sensor order to
    // keep crops and full frames bit-identical across ring wraps.
    const ROWS: usize = 2 * REACH - 1;
    let mut terms = vec![Terms::default(); ROWS * width];
    let mut columns = vec![Terms::default(); width];
    for y in 1..height - 1 {
        let line = &mut terms[y % ROWS * width..][..width];
        for (x, term) in line.iter_mut().enumerate().take(width - 1).skip(1) {
            let i = y * width + x;
            let p = &pixels[i];
            if p.own != 1 {
                let pair = |a: usize, b: usize| 0.5 * (pixels[a].gap + pixels[b].gap);
                let falling = pair(i - width - 1, i + width + 1);
                let rising = pair(i - width + 1, i + width - 1);
                *term = [
                    p.gap * p.gap,
                    p.noise,
                    p.gap * falling,
                    p.gap * rising,
                    falling * falling,
                    rising * rising,
                    falling * rising,
                ];
            } else {
                *term = Terms::default();
            }
        }
        if y < ROWS {
            continue;
        }
        columns.fill(Terms::default());
        for row in y + 1 - ROWS..=y {
            let line = &terms[row % ROWS * width..][..width];
            for (sum, t) in columns.iter_mut().zip(line) {
                for (s, v) in sum.iter_mut().zip(t) {
                    *s += v;
                }
            }
        }
        let y = y + 1 - REACH;
        for x in REACH..width - REACH {
            let p = &mut pixels[y * width + x];
            if p.own == 1 {
                continue;
            }
            let mut sums = Terms::default();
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
fn detail_share([own, noise, falling, rising, falling2, rising2, both]: Terms) -> f32 {
    if own <= 0. {
        return 0.;
    }
    let agreement = |product: f32, other: f32| {
        if other > 0. {
            product * product / (own * other)
        } else {
            0.
        }
    };
    // All four neighbors together have the least noise.
    let all = agreement(falling + rising, falling2 + rising2 + 2. * both);
    let agreement = agreement(falling, falling2)
        .max(agreement(rising, rising2))
        .max(all);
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
    fn lines_that_cancel_out_on_one_diagonal_are_restored() {
        // Lines along the falling diagonal, four pixels apart on the rising one.
        let lines = |x: usize, y: usize, _| {
            0.05 * (std::f32::consts::FRAC_PI_4 * (x as f32 - y as f32) + 0.4).sin()
        };
        let share = kept(lines, 1e-6);
        assert!(share > 0.95, "kept {share}");
    }

    #[test]
    fn partly_agreeing_color_texture_is_not_copied_into_green() {
        // Half of what blue sees is its own, as in orange lichen.
        let mixed = |x: usize, y: usize, own| {
            let blue = 0.05 * (0.5 * x as f32 - 2.1 * y as f32).sin();
            if own == 0 {
                wave(x, y)
            } else {
                0.7 * (wave(x, y) + blue)
            }
        };
        let share = kept(mixed, 1e-6);
        assert!(share < 0.1, "kept {share}");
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
