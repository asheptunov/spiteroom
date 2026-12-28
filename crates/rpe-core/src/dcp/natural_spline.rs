//! The curve through the points of a creative look, as Lightroom draws it.

/// A cubic spline with a continuous second derivative that is zero at both ends.
/// A monotone spline through the same points left the tones between distant points
/// about one 8-bit level too light or too dark.
pub(crate) struct NaturalSpline {
    xs: Vec<f32>,
    ys: Vec<f32>,
    /// Second derivative at each point.
    bends: Vec<f32>,
}

impl NaturalSpline {
    /// At least two points, with strictly increasing `xs`.
    pub(crate) fn new(xs: &[f32], ys: &[f32]) -> Self {
        assert!(xs.len() == ys.len() && xs.len() >= 2, "need two points");
        assert!(
            xs.windows(2).all(|w| w[1] > w[0]),
            "points must be in order"
        );
        let n = xs.len();
        let slope = |i: usize| (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i]);
        // Solve the tridiagonal system: eliminate downwards, then substitute back.
        let mut upper = vec![0.; n];
        let mut bends = vec![0.; n];
        for i in 1..n - 1 {
            let (before, after) = (xs[i] - xs[i - 1], xs[i + 1] - xs[i]);
            let pivot = 2. * (before + after) - before * upper[i - 1];
            upper[i] = after / pivot;
            bends[i] = (6. * (slope(i) - slope(i - 1)) - before * bends[i - 1]) / pivot;
        }
        for i in (1..n - 1).rev() {
            bends[i] -= upper[i] * bends[i + 1];
        }
        Self {
            xs: xs.to_vec(),
            ys: ys.to_vec(),
            bends,
        }
    }

    /// Clamped to the first and last point.
    pub(crate) fn eval(&self, x: f32) -> f32 {
        let last = self.xs.len() - 1;
        if x <= self.xs[0] {
            return self.ys[0];
        }
        if x >= self.xs[last] {
            return self.ys[last];
        }
        let i = self.xs.partition_point(|&p| p <= x) - 1;
        let h = self.xs[i + 1] - self.xs[i];
        let b = (x - self.xs[i]) / h;
        let a = 1. - b;
        let bend = (a * a * a - a) * self.bends[i] + (b * b * b - b) * self.bends[i + 1];
        a * self.ys[i] + b * self.ys[i + 1] + bend * h * h / 6.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_passes_through_the_points_without_a_kink() {
        let xs = [0., 0.1, 0.2, 0.5, 0.9, 1.];
        let ys = [0., 0.07, 0.18, 0.5, 0.92, 1.];
        let curve = NaturalSpline::new(&xs, &ys);
        for (x, y) in xs.iter().zip(ys) {
            assert!((curve.eval(*x) - y).abs() < 1e-6);
        }
        assert_eq!(curve.eval(-1.), 0.);
        assert_eq!(curve.eval(2.), 1.);
        let slope = |x: f32| (curve.eval(x + 5e-3) - curve.eval(x - 5e-3)) / 1e-2;
        for x in &xs[1..5] {
            assert!((slope(x + 5e-3) - slope(x - 5e-3)).abs() < 0.2, "{x}");
        }
        let line = NaturalSpline::new(&[0., 1.], &[0.2, 0.6]);
        assert!((line.eval(0.25) - 0.3).abs() < 1e-6);
    }

    /// Reference values from SciPy's `CubicSpline(..., bc_type="natural")`.
    #[test]
    fn it_matches_an_independent_natural_spline() {
        let curve = NaturalSpline::new(&[0., 0.1, 0.4, 1.], &[0., 0.05, 0.45, 1.]);
        for (x, y) in [
            (0.05, 0.020486),
            (0.2, 0.154733),
            (0.3, 0.298971),
            (0.6, 0.690947),
            (0.9, 0.933539),
        ] {
            assert!((curve.eval(x) - y).abs() < 1e-5, "{x}");
        }
    }
}
