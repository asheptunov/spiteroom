//! One tile in flight, compact image accumulation, and real completed-tile progress.
use crate::{
    denoise::{Backend, SIDE},
    AiError,
};

#[path = "denoise_cached.rs"]
mod cached;
pub use cached::run as run_cached;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub completed: usize,
    pub total: usize,
}

pub fn run(
    backend: &mut impl Backend,
    input: &[[f32; 3]],
    dims: (usize, usize),
    encode: impl Fn([f32; 3]) -> [f32; 3],
    decode: impl Fn([f32; 3], [f32; 3]) -> [u16; 3],
    mut cancelled: impl FnMut() -> bool,
    mut progress: impl FnMut(Progress),
) -> Result<Vec<[u16; 3]>, AiError> {
    let (width, height) = dims;
    let n = width
        .checked_mul(height)
        .ok_or_else(|| AiError::BadInput("image is too large".into()))?;
    if n == 0 || n > 128_000_000 || n != input.len() {
        return Err(AiError::BadInput(
            "denoise supports nonempty images up to 128 megapixels".into(),
        ));
    }
    const OVERLAP: usize = 64;
    const STRIDE: usize = SIDE - OVERLAP;
    let origins = |length: usize| -> Vec<usize> {
        (0..length)
            .step_by(STRIDE)
            .take_while(|&p| p == 0 || p - STRIDE + SIDE < length)
            .collect()
    };
    let xs = origins(width);
    let ys = origins(height);
    let total = xs.len() * ys.len();
    let mut output = vec![[0u16; 3]; n];
    let mut weights = vec![0u16; n];
    progress(Progress {
        completed: 0,
        total,
    });
    let mut completed = 0;
    for &y0 in &ys {
        for &x0 in &xs {
            if cancelled() {
                return Err(AiError::Inference("denoise canceled".into()));
            }
            let mut tile = vec![0.0; 3 * SIDE * SIDE];
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let p =
                        encode(input[(y0 + y).min(height - 1) * width + (x0 + x).min(width - 1)]);
                    for c in 0..3 {
                        tile[c * SIDE * SIDE + y * SIDE + x] = p[c];
                    }
                }
            }
            let cleaned = backend.infer(tile)?;
            if cleaned.len() != 3 * SIDE * SIDE || cleaned.iter().any(|v| !v.is_finite()) {
                return Err(AiError::Inference("invalid denoise tile".into()));
            }
            if cancelled() {
                return Err(AiError::Inference("denoise canceled".into()));
            }
            for y in 0..SIDE.min(height - y0) {
                for x in 0..SIDE.min(width - x0) {
                    let i = (y0 + y) * width + x0 + x;
                    let t = y * SIDE + x;
                    let rgb = std::array::from_fn(|c| cleaned[c * SIDE * SIDE + t]);
                    let pixel = decode(input[i], rgb);
                    let edge = x.min(SIDE - 1 - x).min(y.min(SIDE - 1 - y));
                    let weight = ((edge.min(OVERLAP) * 255 / OVERLAP).max(1)) as u16;
                    let old = u32::from(weights[i]);
                    let added = u32::from(weight);
                    for (channel, &value) in pixel.iter().enumerate() {
                        output[i][channel] = ((u32::from(output[i][channel]) * old
                            + u32::from(value) * added
                            + (old + added) / 2)
                            / (old + added)) as u16;
                    }
                    weights[i] += weight;
                }
            }
            completed += 1;
            progress(Progress { completed, total });
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Identity;
    impl Backend for Identity {
        fn infer(&mut self, input: Vec<f32>) -> Result<Vec<f32>, AiError> {
            Ok(input)
        }
    }
    #[test]
    fn tiled_identity_preserves_edges_and_reports_actual_work() {
        let input = vec![[0.123, 0.456, 0.789]; 900 * 517];
        let mut reports = Vec::new();
        let output = run(
            &mut Identity,
            &input,
            (900, 517),
            |p| p,
            |_, p| p.map(|v| (v * 65535.0).round() as u16),
            || false,
            |p| reports.push(p),
        )
        .unwrap();
        assert!(output.iter().all(|p| *p == output[0]));
        assert_eq!(reports.first().unwrap().completed, 0);
        assert_eq!(
            reports.last().unwrap().completed,
            reports.last().unwrap().total
        );
        assert_eq!(reports.len(), reports.last().unwrap().total + 1);
    }
    #[test]
    fn cancellation_never_returns_a_partial_image() {
        assert!(run(
            &mut Identity,
            &[[0.5; 3]],
            (1, 1),
            |p| p,
            |_, _| [0; 3],
            || true,
            |_| {}
        )
        .is_err());
    }
}
