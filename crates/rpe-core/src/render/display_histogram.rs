//! Sum private histograms so workers never contend on individual bins.
use super::RgbHistogram;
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

#[cfg(test)]
mod tests {
    use super::*;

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
