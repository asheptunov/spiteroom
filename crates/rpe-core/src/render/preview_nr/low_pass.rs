use super::{smoothstep, Pixel};

// Aggregate differences from the center. Rejected neighbors leave their
// weight on the center. Use the same edge weight for both chroma components,
// including cases where two colors have equal brightness.
pub(super) fn low_pass(
    source: &[Pixel],
    width: usize,
    x: usize,
    y: usize,
    step: usize,
    noise_scale: f32,
    edge_variance: f32,
) -> Pixel {
    let height = source.len() / width;
    let [l, r, b] = source[y * width + x];
    // Use brighter-pixel headroom and a wider range for sparse R/B samples.
    // Fade out each tap from one to two thresholds without per-tap division.
    let y_scale = ((0.015 + 0.05 * l) * noise_scale).powi(2).recip();
    let c_scale = (((0.045 + 0.25 * l) * noise_scale).powi(2) * edge_variance).recip();
    let mut sum = [0.0; 3];
    let columns = [x.saturating_sub(step), x, (x + step).min(width - 1)];
    let rows = [y.saturating_sub(step), y, (y + step).min(height - 1)];
    for (j, row) in rows.into_iter().enumerate() {
        for (i, col) in columns.into_iter().enumerate() {
            if (i, j) == (1, 1) {
                continue;
            }
            let [yy, rr, bb] = source[row * width + col];
            let (dy, dr, db) = (yy - l, rr - r, bb - b);
            let spatial = if i == 1 || j == 1 { 0.125 } else { 0.0625 };
            let wy = spatial * (1.0 - smoothstep(1.0, 4.0, y_scale * dy * dy));
            let wc = wy * (1.0 - smoothstep(1.0, 4.0, c_scale * (dr * dr + db * db)));
            sum[0] += wy * dy;
            sum[1] += wc * dr;
            sum[2] += wc * db;
        }
    }
    sum
}
