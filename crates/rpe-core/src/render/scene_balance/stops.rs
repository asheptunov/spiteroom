//! Logarithm and power of two from basic arithmetic only. The library
//! functions round differently on Windows and Linux, which would change
//! saved edits.

/// `log2(x)` for a positive, normal `x`.
#[inline]
pub(super) fn log2(x: f32) -> f32 {
    const HALF_ROOT: u32 = 0x3f35_04f3; // sqrt(0.5)
    let bits = x.to_bits().wrapping_sub(HALF_ROOT);
    let exponent = (bits as i32) >> 23;
    // The mantissa in sqrt(0.5)..sqrt(2) keeps the series below short.
    let m = f32::from_bits((bits & 0x007f_ffff) + HALF_ROOT);
    let t = (m - 1.) / (m + 1.);
    let q = t * t;
    let series = 1. + q * (1. / 3. + q * (1. / 5. + q * (1. / 7. + q * (1. / 9.))));
    exponent as f32 + t * series * (2. * std::f32::consts::LOG2_E)
}

/// `2^x`, limited to 30 stops in either direction.
#[inline]
pub(super) fn exp2(x: f32) -> f32 {
    let x = x.clamp(-30., 30.);
    let whole = (x + 0.5).floor();
    let t = (x - whole) * std::f32::consts::LN_2;
    let series = 1.
        + t * (1.
            + t * (1. / 2. + t * (1. / 6. + t * (1. / 24. + t * (1. / 120. + t * (1. / 720.))))));
    series * f32::from_bits(((whole as i32 + 127) as u32) << 23)
}

/// `x^p`. Zero and negative values count as a very small `x`.
pub(super) fn power(x: f32, p: f32) -> f32 {
    exp2(p * log2(x.max(1e-6)))
}

#[cfg(test)]
mod tests {
    use super::{exp2, log2, power};

    #[test]
    fn matches_the_library_functions() {
        for i in -1500..=1500 {
            let x = i as f32 * 0.01;
            assert!((exp2(x) / x.exp2() - 1.).abs() < 1e-6, "2^{x}");
            assert!((log2(x.exp2()) - x).abs() < 2e-6, "{x}");
        }
        assert_eq!((log2(1.), exp2(0.)), (0., 1.));
        assert!((power(3., 1.5) - 3_f32.powf(1.5)).abs() < 1e-5);
        assert!(power(0., 0.5) < 0.002);
    }
}
