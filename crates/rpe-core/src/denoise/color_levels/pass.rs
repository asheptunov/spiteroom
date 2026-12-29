use super::{falloff, TAPS};

/// One level of the filter. Works through a row tap by tap, so the compiler can
/// handle several cells at once.
pub(super) struct Pass<'a> {
    pub y: &'a [f32],
    pub color: &'a [[f32; 2]],
    /// Average color of the area around each cell.
    pub areas: &'a [[f32; 2]],
    /// How much each cell counts for the others.
    pub trust: &'a [f32],
    /// Half the inverse of each cell's squared brightness tolerance.
    pub by_brightness: &'a [f32],
    pub size: (usize, usize),
    pub step: usize,
}

/// Buffers for a row.
pub(super) struct Row {
    own: [Vec<f32>; 5],
    /// Another row with the border repeated: brightness, colors, colors of the
    /// areas and trust.
    other: [Vec<f32>; 6],
    /// Half the inverse of each cell's squared tolerance for colors and for those
    /// of the areas. Zero, the default, accepts any.
    pub limits: Vec<[f32; 2]>,
    /// Weighted color changes and the total weight.
    sums: [Vec<f32>; 3],
}

impl Row {
    pub fn new(width: usize) -> Self {
        let empty = || vec![0.; width];
        Self {
            own: std::array::from_fn(|_| empty()),
            other: Default::default(),
            limits: vec![[0.; 2]; width],
            sums: std::array::from_fn(|_| empty()),
        }
    }

    fn load(&mut self, pass: &Pass, line: usize) {
        let w = pass.size.0;
        let border = 2 * pass.step;
        let cells = line * w..(line + 1) * w;
        let [y, colors @ .., trust] = &mut self.other;
        let fill = |out: &mut Vec<f32>, values: &mut dyn Iterator<Item = f32>| {
            out.clear();
            out.resize(border, 0.);
            out.extend(values);
            let (first, last) = (out[border], out[border + w - 1]);
            out[..border].fill(first);
            out.resize(w + 2 * border, last);
        };
        fill(y, &mut pass.y[cells.clone()].iter().copied());
        let planes = [pass.color, pass.areas].map(|plane| &plane[cells.clone()]);
        for (n, out) in colors.iter_mut().enumerate() {
            fill(out, &mut planes[n / 2].iter().map(|c| c[n % 2]));
        }
        fill(trust, &mut pass.trust[cells].iter().copied());
    }
}

impl Pass<'_> {
    /// Add `amount` of the change to each color of row `j`. Expects
    /// `row.limits` for this row.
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
        let [y, r, b, area_r, area_b, trust] =
            self.other.each_ref().map(|v| &v[offset..offset + w]);
        let [own_y, own_r, own_b, own_area_r, own_area_b] = self.own.each_ref().map(|v| &v[..w]);
        let [red, blue, total] = self.sums.each_mut().map(|v| &mut v[..w]);
        let limits = &self.limits[..w];
        for i in 0..w {
            let (dy, dr, db) = (y[i] - own_y[i], r[i] - own_r[i], b[i] - own_b[i]);
            let (ar, ab) = (area_r[i] - own_area_r[i], area_b[i] - own_area_b[i]);
            let far = dy * dy * by_brightness[i]
                + (dr * dr + db * db) * limits[i][0]
                + (ar * ar + ab * ab) * limits[i][1];
            let weight = spatial * falloff(far) * trust[i];
            total[i] += weight;
            red[i] += weight * dr;
            blue[i] += weight * db;
        }
    }
}
