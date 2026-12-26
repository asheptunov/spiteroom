//! Choose between green interpolated across and green interpolated down (#715).
//!
//! Lines about two pixels apart, such as feather barbs, look the same to a
//! Bayer sensor whether they run up or sideways: samples of one color, two
//! pixels apart, barely differ along either axis. A wrong choice draws lines at
//! right angles to the real ones, and a mix of both draws a grid.
//!
//! Color settles it. Along the lines, red or blue minus green stays close to
//! the color of the surroundings. Across them, it swings at every site. Compare
//! both directions with the surrounding color, then compare again with the
//! surroundings taken from the first answer.

/// Sites of the same color on each side that give the surrounding color.
const AROUND: usize = 3;
/// Pixels on each side whose swings are added up.
const POOL: usize = 3;
const ROUNDS: usize = 2;
/// Pixels needed on each side.
pub(super) const REACH: usize = ROUNDS * (2 * AROUND + POOL);

/// Rows of sums that one output row needs at a time.
const COLOR_ROWS: usize = 4 * AROUND + 1;
const POOL_ROWS: usize = 2 * POOL + 1;

/// Green at red and blue sites, before a direction is chosen. Only those sites
/// are stored, so column `u` of the image is column `u / 2` here.
pub(super) struct Candidates {
    pitch: usize,
    /// Whether the first row starts with a green site.
    green_first: bool,
    /// Green from the row, and green from the column.
    across: Vec<f32>,
    down: Vec<f32>,
    /// The site's own sample at green's scale.
    sample: Vec<f32>,
    /// Variance of the sensor noise. Zero where there is nothing to choose.
    noise: Vec<f32>,
    /// Share of the column's value that brightness alone suggests, 0 to 1.
    guess: Vec<f32>,
}

/// The last `N` rows of sums. Rows that were never set are zero.
struct Rows<const N: usize> {
    width: usize,
    values: Vec<f32>,
}

impl<const N: usize> Rows<N> {
    fn new(width: usize) -> Self {
        let values = vec![0.; N * width];
        Self { width, values }
    }

    /// Row `y` becomes the sum of `from` over `columns` around each site.
    fn set(&mut self, y: usize, from: &[f32], columns: std::ops::RangeInclusive<isize>) {
        let out = &mut self.values[y % N * self.width..][..self.width];
        out.fill(0.);
        for by in columns {
            let distance = by.unsigned_abs().min(from.len());
            if by < 0 {
                add(&mut out[distance..], from);
            } else {
                add(out, &from[distance..]);
            }
        }
    }

    /// Add up rows. Callers count from `N` to stay above zero.
    fn sum(&self, out: &mut [f32], rows: impl Iterator<Item = usize>) {
        for y in rows {
            add(out, &self.values[y % N * self.width..][..self.width]);
        }
    }
}

fn add(out: &mut [f32], values: &[f32]) {
    for (o, v) in out.iter_mut().zip(values) {
        *o += v;
    }
}

impl Candidates {
    pub fn new(pitch: usize, rows: usize, green_first: bool) -> Self {
        let [across, down, sample, noise, guess] =
            std::array::from_fn(|_| vec![0.; pitch.div_ceil(2) * rows]);
        Self {
            pitch,
            green_first,
            across,
            down,
            sample,
            noise,
            guess,
        }
    }

    /// Store both `[across, down]` estimates for the red or blue site `i`.
    pub fn set(&mut self, i: usize, green: [f32; 2], sample: f32, noise: f32, guess: f32) {
        let at = i / self.pitch * self.pitch.div_ceil(2) + i % self.pitch / 2;
        [self.across[at], self.down[at]] = green;
        self.sample[at] = sample;
        self.noise[at] = noise;
        self.guess[at] = guess;
    }

    /// Fill `green` wherever both directions gave a value. Results within
    /// `REACH` of the border miss what lies beyond it.
    pub fn choose(&self, green: &mut [f32]) {
        let width = self.pitch.div_ceil(2);
        let mut share = self.guess.clone();
        for _ in 0..ROUNDS {
            self.compare(&mut share, width);
        }
        for (y, line) in green.chunks_exact_mut(self.pitch).enumerate() {
            let first = usize::from(self.green_first) ^ (y & 1);
            for (k, green) in line.iter_mut().skip(first).step_by(2).enumerate() {
                let i = y * width + k;
                if self.noise[i] > 0. {
                    *green = self.across[i] + share[i] * (self.down[i] - self.across[i]);
                }
            }
        }
    }

    /// Update `share` from the colors around each site. A row is replaced only
    /// after every row that needs its old value.
    fn compare(&self, share: &mut [f32], width: usize) {
        let rows = share.len() / width;
        let mut colors = [(); 2].map(|()| Rows::<COLOR_ROWS>::new(width));
        // Every other row has its sites one pixel to the side. Sums for output
        // rows of the same kind are in `level`, those for the other in `offset`.
        let mut level = [(); 3].map(|()| Rows::<POOL_ROWS>::new(width));
        let mut offset = [(); 3].map(|()| Rows::<POOL_ROWS>::new(width));
        let mut lines = [(); 3].map(|()| vec![0.0f32; width]);
        for y in 0..rows + 2 * AROUND + POOL {
            lines.iter_mut().for_each(|line| line.fill(0.));
            if y < rows {
                self.color(y, share, &mut lines);
            }
            let near = AROUND as isize;
            for (rows, line) in colors.iter_mut().zip(&lines) {
                rows.set(y, line, -near..=near);
            }

            let Some(y) = y.checked_sub(2 * AROUND) else {
                continue;
            };
            lines.iter_mut().for_each(|line| line.fill(0.));
            if y < rows {
                let first = y + COLOR_ROWS - 2 * AROUND;
                for (rows, line) in colors.iter().zip(&mut lines) {
                    rows.sum(line, (first..=first + 4 * AROUND).step_by(2));
                }
                self.swings(y, &mut lines);
            }
            let near = POOL as isize / 2;
            let green_first = self.green_first ^ (y % 2 == 1);
            let side = isize::from(!green_first);
            for ((level, offset), line) in level.iter_mut().zip(&mut offset).zip(&lines) {
                level.set(y, line, -near..=near);
                offset.set(y, line, -near - 1 + side..=near + side);
            }

            let Some(y) = y.checked_sub(POOL) else {
                continue;
            };
            let first = y + POOL_ROWS - POOL;
            for ((level, offset), line) in level.iter().zip(&offset).zip(&mut lines) {
                line.fill(0.);
                level.sum(line, (first + 1..first + 2 * POOL).step_by(2));
                offset.sum(line, (first..=first + 2 * POOL).step_by(2));
            }
            let at = y * width..(y + 1) * width;
            let [across, down, noise] = &lines;
            let swings = across.iter().zip(down).zip(noise);
            let shares = share[at.clone()].iter_mut().zip(&self.guess[at]);
            for (((across, down), noise), (share, guess)) in swings.zip(shares) {
                let doubt = noise + 1e-7;
                let across_odds = ((1. - guess).max(1e-4) * (down + doubt)).powi(2);
                let down_odds = (guess.max(1e-4) * (across + doubt)).powi(2);
                *share = down_odds / (down_odds + across_odds);
            }
        }
    }

    /// Row `y` of both estimates, the samples and their noise.
    fn sites(&self, y: usize, width: usize) -> impl Iterator<Item = [f32; 4]> + '_ {
        let at = y * width..(y + 1) * width;
        let green = self.across[at.clone()].iter().zip(&self.down[at.clone()]);
        let rest = self.sample[at.clone()].iter().zip(&self.noise[at]);
        green.zip(rest).map(|((a, d), (s, n))| [*a, *d, *s, *n])
    }

    /// Each site's color for the current choice, and 1 if it has one.
    fn color(&self, y: usize, share: &[f32], [color, count, _]: &mut [Vec<f32>; 3]) {
        let width = color.len();
        let out = color.iter_mut().zip(count).zip(&share[y * width..]);
        for ([across, down, sample, noise], ((color, count), share)) in
            self.sites(y, width).zip(out)
        {
            let known = f32::from(u8::from(noise > 0.));
            *color = known * (sample - across - share * (down - across));
            *count = known;
        }
    }

    /// Turn the summed colors and counts around each site into the squared
    /// distance of both estimates from their average, and the noise.
    fn swings(&self, y: usize, [first, second, third]: &mut [Vec<f32>; 3]) {
        let width = first.len();
        let out = first.iter_mut().zip(second).zip(third);
        for ([across, down, sample, noise], ((first, second), third)) in
            self.sites(y, width).zip(out)
        {
            let known = f32::from(u8::from(noise > 0.));
            let expected = sample - *first / second.max(1.);
            *first = known * (expected - across).powi(2);
            *second = known * (expected - down).powi(2);
            *third = noise;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PITCH: usize = 72;

    /// Red and blue sites of a gray scene with fine lines, where the wrong
    /// direction gives the brightness one pixel to the side.
    fn lines(upright: bool, green_first: bool, guess: f32) -> f32 {
        let light = |at: f32| 0.4 + 0.1 * (std::f32::consts::TAU * at / 2.2).sin();
        let len = PITCH * PITCH;
        let mut c = Candidates::new(PITCH, PITCH, green_first);
        let mut truth = vec![0.; len];
        for (i, truth) in truth.iter_mut().enumerate() {
            let (x, y) = (i % PITCH, i / PITCH);
            let at = if upright { x } else { y } as f32;
            *truth = light(at);
            if (x + y) % 2 == usize::from(green_first) {
                let wrong = 0.5 * (light(at - 1.) + light(at + 1.));
                let green = if upright {
                    [wrong, *truth]
                } else {
                    [*truth, wrong]
                };
                // Red sites are redder than gray, blue sites are less blue.
                let sample = *truth + if y % 2 == 0 { 0.05 } else { -0.05 };
                c.set(i, green, sample, 1e-6, guess);
            }
        }
        let mut green = truth.clone();
        c.choose(&mut green);
        let inner = REACH..PITCH - REACH;
        (0..len)
            .filter(|i| inner.contains(&(i % PITCH)) && inner.contains(&(i / PITCH)))
            .map(|i| (green[i] - truth[i]).abs())
            .fold(0., f32::max)
    }

    #[test]
    fn color_corrects_a_misleading_guess_about_fine_lines() {
        for upright in [true, false] {
            for (green_first, guess) in [(true, 0.35), (true, 0.65), (false, 0.35), (false, 0.65)] {
                let error = lines(upright, green_first, guess);
                assert!(error < 0.01, "upright {upright}, guess {guess}: {error}");
            }
        }
    }

    #[test]
    fn only_sites_within_reach_change_a_choice() {
        let len = PITCH * PITCH;
        let middle = (PITCH / 2, PITCH / 2);
        let run = |odd: Option<usize>| {
            let mut c = Candidates::new(PITCH, PITCH, false);
            for i in (0..len).filter(|i| (i % PITCH + i / PITCH).is_multiple_of(2)) {
                let sample = if odd == Some(i) { 0.9 } else { 0.4 };
                c.set(i, [0.3, 0.45], sample, 1e-4, 0.5);
            }
            let mut green = vec![0.; len];
            c.choose(&mut green);
            green[middle.1 * PITCH + middle.0]
        };
        let calm = run(None);
        for (x, y) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            let at = |distance: isize| {
                let u = middle.0.wrapping_add_signed(x * distance);
                middle.1.wrapping_add_signed(y * distance) * PITCH + u
            };
            assert_ne!(run(Some(at(2))), calm);
            // The outermost sites of the same parity as the middle.
            assert_eq!(run(Some(at(REACH as isize + 2))), calm);
        }
    }

    #[test]
    fn equal_evidence_keeps_the_guess() {
        let len = PITCH * PITCH;
        let mut c = Candidates::new(PITCH, PITCH, true);
        for i in (0..len).filter(|i| (i % PITCH + i / PITCH) % 2 == 1) {
            c.set(i, [0.3, 0.5], 0.4, 1e-4, 0.5);
        }
        let mut green = vec![0.; len];
        c.choose(&mut green);
        let middle = green[len / 2 + PITCH / 2 + 1];
        assert!((middle - 0.4).abs() < 1e-3, "{middle}");
    }

    #[test]
    fn a_direction_is_only_chosen_where_there_are_two() {
        let c = Candidates::new(PITCH, PITCH, false);
        let mut green = vec![0.7; PITCH * PITCH];
        c.choose(&mut green);
        assert!(green.iter().all(|g| *g == 0.7));
    }
}
