use super::{falloff, TAPS};

/// One level of the filter. Works through a row tap by tap, so the compiler can
/// handle several cells at once.
pub(super) struct Pass<'a> {
    pub y: &'a [f32],
    pub color: &'a [[f32; 2]],
    /// How much each cell counts for the others.
    pub trust: &'a [f32],
    /// Half the inverse of each cell's squared brightness tolerance.
    pub by_brightness: &'a [f32],
    pub size: (usize, usize),
    pub step: usize,
}

/// Buffers for a row.
pub(super) struct Row {
    own: [Vec<f32>; 3],
    /// Another row with the border repeated: brightness, colors and trust.
    other: [Vec<f32>; 4],
    /// Half the inverse of each cell's squared color tolerance.
    pub by_color: Vec<f32>,
    /// Weighted color changes and the total weight.
    sums: [Vec<f32>; 3],
}

impl Row {
    pub fn new(width: usize) -> Self {
        let empty = || vec![0.; width];
        Self {
            own: std::array::from_fn(|_| empty()),
            other: Default::default(),
            by_color: empty(),
            sums: std::array::from_fn(|_| empty()),
        }
    }

    fn load(&mut self, pass: &Pass, line: usize) {
        let w = pass.size.0;
        let border = 2 * pass.step;
        let cells = line * w..(line + 1) * w;
        let [y, r, b, trust] = &mut self.other;
        let fill = |out: &mut Vec<f32>, values: &mut dyn Iterator<Item = f32>| {
            out.clear();
            out.resize(border, 0.);
            out.extend(values);
            let (first, last) = (out[border], out[border + w - 1]);
            out[..border].fill(first);
            out.resize(w + 2 * border, last);
        };
        fill(y, &mut pass.y[cells.clone()].iter().copied());
        fill(r, &mut pass.color[cells.clone()].iter().map(|c| c[0]));
        fill(b, &mut pass.color[cells.clone()].iter().map(|c| c[1]));
        fill(trust, &mut pass.trust[cells].iter().copied());
    }
}

impl Pass<'_> {
    /// Add `amount` of the change to each color of row `j`. Expects
    /// `row.by_color` for this row.
    pub fn run(&self, j: usize, amount: f32, row: &mut Row, out: &mut [[f32; 2]]) {
        let (w, h) = self.size;
        let border = 2 * self.step;
        row.load(self, j);
        for (own, other) in row.own.iter_mut().zip(&row.other) {
            own.copy_from_slice(&other[border..border + w]);
        }
        row.sums.iter_mut().for_each(|sum| sum.fill(0.));
        let by_brightness = &self.by_brightness[j * w..(j + 1) * w];
        for (t, a) in TAPS.into_iter().enumerate() {
            let line = (j + t * self.step).saturating_sub(border).min(h - 1);
            row.load(self, line);
            for (t, b) in TAPS.into_iter().enumerate() {
                row.tap(t * self.step, a * b, by_brightness);
            }
        }
        let [red, blue, total] = &row.sums;
        for (i, out) in out.iter_mut().enumerate() {
            let own = self.color[j * w + i];
            let part = amount / total[i];
            *out = [own[0] + part * red[i], own[1] + part * blue[i]];
        }
    }
}

impl Row {
    #[inline]
    fn tap(&mut self, offset: usize, spatial: f32, by_brightness: &[f32]) {
        let w = by_brightness.len();
        let [y, r, b, trust] = self.other.each_ref().map(|v| &v[offset..offset + w]);
        let [own_y, own_r, own_b] = self.own.each_ref().map(|v| &v[..w]);
        let [red, blue, total] = self.sums.each_mut().map(|v| &mut v[..w]);
        let by_color = &self.by_color[..w];
        for i in 0..w {
            let (dy, dr, db) = (y[i] - own_y[i], r[i] - own_r[i], b[i] - own_b[i]);
            let far = dy * dy * by_brightness[i] + (dr * dr + db * db) * by_color[i];
            let weight = spatial * falloff(far) * trust[i];
            total[i] += weight;
            red[i] += weight * dr;
            blue[i] += weight * db;
        }
    }
}
