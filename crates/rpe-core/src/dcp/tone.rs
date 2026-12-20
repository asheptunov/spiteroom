//! Natural cubic spline for arbitrary DCP knot spacing, with a logarithmic
//! lookup even for profiles with thousands of samples.
use super::{validate_curve, Result};

pub(super) struct Tone<'a> {
    knots: &'a [[f32; 2]],
    second: Vec<f64>,
}

impl<'a> Tone<'a> {
    pub(super) fn new(knots: &'a [[f32; 2]]) -> Result<Self> {
        validate_curve(knots)?;
        // Solve the tridiagonal system for second derivatives. Natural boundary
        // conditions leave both endpoint derivatives of order two at zero.
        // Promote before division so even adjacent subnormal f32 knots work.
        let n = knots.len();
        let mut second = vec![0.; n];
        let mut upper = vec![0.; n];
        for i in 1..n - 1 {
            let [x0, y0] = knots[i - 1].map(f64::from);
            let [x, y] = knots[i].map(f64::from);
            let [x1, y1] = knots[i + 1].map(f64::from);
            let left = x - x0;
            let right = x1 - x;
            let rhs = 6. * ((y1 - y) / right - (y - y0) / left);
            let diag = 2. * (left + right) - left * upper[i - 1];
            second[i] = (rhs - left * second[i - 1]) / diag;
            upper[i] = right / diag;
        }
        for i in (1..n - 1).rev() {
            second[i] -= upper[i] * second[i + 1];
        }
        Ok(Self { knots, second })
    }

    fn sample(&self, value: f32) -> f32 {
        if value <= 0. || value >= 1. {
            return value;
        }
        let j = self.knots.partition_point(|p| p[0] < value);
        let [x0, y0] = self.knots[j - 1].map(f64::from);
        let [x1, y1] = self.knots[j].map(f64::from);
        let h = x1 - x0;
        let b = (value as f64 - x0) / h;
        let a = 1. - b;
        let curvature = (a * a * a - a) * self.second[j - 1] + (b * b * b - b) * self.second[j];
        (a * y0 + b * y1 + h * h * curvature / 6.).clamp(0., 1.) as f32
    }

    pub(super) fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        if !rgb.iter().all(|v| v.is_finite()) {
            return [0.; 3];
        }
        let rgb = rgb.map(|v| v.clamp(0., 1.));
        let [r, g, b] = rgb;
        let low = r.min(g).min(b);
        let high = r.max(g).max(b);
        let from = self.sample(low);
        if high == low {
            return [from; 3];
        }
        let to = self.sample(high);
        rgb.map(|v| from + (v - low) / (high - low) * (to - from))
    }
}
