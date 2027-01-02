//! Sum private histograms so workers never contend on individual bins.
use super::{ClipSummary, RgbHistogram};
use rayon::prelude::*;

pub(super) fn displayed(rgba: &[u8], bins: usize) -> RgbHistogram {
    let bins = bins.max(1);
    // Keep unusual, potentially very large bin counts to one allocation.
    const BLOCK: usize = 4 * 16384;
    if rgba.len() <= BLOCK || bins > 256 {
        return count(rgba, bins);
    }
    rgba.par_chunks(BLOCK)
        .map(|chunk| count(chunk, bins))
        .reduce_with(|mut a, b| {
            for (dst, src) in [
                (&mut a.r, b.r),
                (&mut a.g, b.g),
                (&mut a.b, b.b),
                (&mut a.luma, b.luma),
            ] {
                for (total, part) in dst.iter_mut().zip(src) {
                    *total += part;
                }
            }
            a
        })
        .expect("at least one block")
}

fn count(rgba: &[u8], bins: usize) -> RgbHistogram {
    let mut h = RgbHistogram {
        r: vec![0; bins],
        g: vec![0; bins],
        b: vec![0; bins],
        luma: vec![0; bins],
    };
    let idx = |v: u8| (v as usize * bins / 256).min(bins - 1);
    for px in rgba.chunks_exact(4) {
        h.r[idx(px[0])] += 1;
        h.g[idx(px[1])] += 1;
        h.b[idx(px[2])] += 1;
        // Rec.709 luma on display values, matching the photo shown.
        let y = 0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32;
        h.luma[idx(y.round().clamp(0., 255.) as u8)] += 1;
    }
    h
}

impl RgbHistogram {
    /// Channels with samples in the first or last display bin.
    pub fn clip_summary(&self) -> ClipSummary {
        let mut summary = ClipSummary {
            high_channels: 0,
            low_channels: 0,
        };
        for (bins, bit) in [(&self.r, 4), (&self.g, 2), (&self.b, 1)] {
            if bins.first().is_some_and(|count| *count > 0) {
                summary.low_channels |= bit;
            }
            if bins.last().is_some_and(|count| *count > 0) {
                summary.high_channels |= bit;
            }
        }
        summary
    }

    /// Largest count across the R/G/B channels — the scale for channel curves.
    pub fn rgb_peak(&self) -> u32 {
        self.r
            .iter()
            .chain(&self.g)
            .chain(&self.b)
            .copied()
            .max()
            .unwrap_or(0)
    }

    /// Largest luma-channel count.
    pub fn luma_peak(&self) -> u32 {
        self.luma.iter().copied().max().unwrap_or(0)
    }
}

/// Sample display-referred luma density by horizontal image position.
/// Row zero represents white. Strengths are normalized for the sample count.
pub fn luma_waveform(
    width: usize,
    height: usize,
    rgba: &[u8],
    cols: usize,
    lines: usize,
) -> Vec<f32> {
    let mut counts = vec![0u16; cols * lines];
    let rows = height.min((lines * 2).clamp(128, 512));
    if width == 0 || rows == 0 || cols == 0 || lines == 0 || width > rgba.len() / 4 / height {
        return vec![0.0; counts.len()];
    }
    for row in 0..rows {
        let y = (2 * row + 1) * height / (2 * rows);
        for x in 0..cols {
            let col = (2 * x + 1) * width / (2 * cols);
            let offset = 4 * (y * width + col);
            let px = &rgba[offset..offset + 3];
            let luma = 0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32;
            let bin = (lines - 1) - (luma * (lines - 1) as f32 / 255.).round() as usize;
            counts[bin * cols + x] += 1;
        }
    }
    counts
        .into_iter()
        .map(|n| (n as f32 * 12. / rows as f32).sqrt().min(1.))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_preserves_horizontal_position_and_white_is_at_top() {
        let pixels = [0, 0, 0, 255, 255, 255, 255, 255];
        let wave = luma_waveform(2, 1, &pixels, 2, 3);
        assert_eq!(wave, vec![0.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
        assert_eq!(luma_waveform(2, 1, &pixels[..4], 2, 3), vec![0.0; 6]);
    }

    #[test]
    fn parallel_histogram_matches_one_pass_with_a_short_last_block() {
        let rgba: Vec<_> = (0..4 * 65539).map(|i| (i * 37 + i / 13) as u8).collect();
        for pixels in [&[][..], &rgba[..4], &rgba] {
            for bins in [0, 1, 17, 255, 256, 257] {
                assert_eq!(displayed(pixels, bins), count(pixels, bins.max(1)));
            }
        }
    }
}
