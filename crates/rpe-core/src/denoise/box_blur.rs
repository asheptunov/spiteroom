//! Separable O(n) box blur for quarter-resolution denoise planes.
use super::is_cancelled;
use rayon::prelude::*;
use std::sync::atomic::AtomicBool;

/// Separable box mean with radius `r` (window `2r+1`, clamped at borders and
/// normalized by the actual window size). O(n) via running sums.
pub(crate) fn box_blur(
    src: &[f32],
    w: usize,
    h: usize,
    r: usize,
    cancel: Option<&AtomicBool>,
) -> Option<Vec<f32>> {
    if is_cancelled(cancel) {
        return None;
    }
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if is_cancelled(cancel) {
            return;
        }
        let src_row = &src[y * w..][..w];
        let mut acc = 0.0f32;
        let mut cnt = r.min(w);
        for v in &src_row[..cnt] {
            acc += v;
        }
        for x in 0..w {
            if x + r < w {
                acc += src_row[x + r];
                cnt += 1;
            }
            row[x] = acc / cnt as f32;
            if x >= r {
                acc -= src_row[x - r];
                cnt -= 1;
            }
        }
    });
    if is_cancelled(cancel) {
        return None;
    }
    let mut out = vec![0.0f32; w * h];
    let mut acc = vec![0.0f32; w];
    let mut cnt = 0usize;
    for y in 0..r.min(h) {
        for (a, v) in acc.iter_mut().zip(&tmp[y * w..][..w]) {
            *a += v;
        }
        cnt += 1;
    }
    for y in 0..h {
        if y % 16 == 0 && is_cancelled(cancel) {
            return None;
        }
        if y + r < h {
            for (a, v) in acc.iter_mut().zip(&tmp[(y + r) * w..][..w]) {
                *a += v;
            }
            cnt += 1;
        }
        let inv = 1.0 / cnt as f32;
        for (o, a) in out[y * w..][..w].iter_mut().zip(&acc) {
            *o = a * inv;
        }
        if y >= r {
            for (a, v) in acc.iter_mut().zip(&tmp[(y - r) * w..][..w]) {
                *a -= v;
            }
            cnt -= 1;
        }
    }
    if is_cancelled(cancel) {
        None
    } else {
        Some(out)
    }
}
