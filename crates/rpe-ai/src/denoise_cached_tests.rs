use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

struct Deterministic;
impl Backend for Deterministic {
    fn infer(&mut self, mut tile: Vec<f32>) -> Result<Vec<f32>, AiError> {
        for value in &mut tile {
            *value = (*value * 0.97 + 0.008).clamp(0.0, 1.0);
        }
        Ok(tile)
    }
}

#[test]
fn cached_strips_preserve_reference_pixels_padding_and_tile_progress() {
    // Include a photo wider than one cache group, partial tiles, and one-pixel axes.
    for (width, height) in [(900, 517), (1421, 1001), (1, 901), (12001, 3), (7, 1)] {
        let input: Vec<_> = (0..width * height)
            .map(|i| {
                [
                    ((i * 17) % 901) as f32 / 900.0,
                    ((i * 7) % 991) as f32 / 990.0,
                    0.4,
                ]
            })
            .collect();
        let encode = |p: [f32; 3]| p.map(|v| v * 0.75);
        let decode = |s: [f32; 3], p: [f32; 3]| {
            std::array::from_fn(|c| {
                ((s[c] + p[c] - encode(s)[c]).clamp(0.0, 1.0) * 65535.0).round() as u16
            })
        };
        let mut expected_progress = Vec::new();
        let expected = super::super::run(
            &mut Deterministic,
            &input,
            (width, height),
            encode,
            decode,
            || false,
            |p| expected_progress.push(p),
        )
        .unwrap();
        let mut actual_progress = Vec::new();
        let actual = run(
            &mut Deterministic,
            &input,
            (width, height),
            |p| [encode(p), p],
            |s, _, p| decode(s, p),
            || false,
            |p| actual_progress.push(p),
        )
        .unwrap();
        assert_eq!(actual, expected, "{width}x{height}");
        assert_eq!(actual_progress, expected_progress);
    }
}

#[test]
fn cancellation_after_inference_never_delivers_partial_output() {
    struct Cancel<'a>(&'a AtomicBool);
    impl Backend for Cancel<'_> {
        fn infer(&mut self, tile: Vec<f32>) -> Result<Vec<f32>, AiError> {
            self.0.store(true, Ordering::Relaxed);
            Ok(tile)
        }
    }
    let cancel = AtomicBool::new(false);
    let mut reports = Vec::new();
    let result = run(
        &mut Cancel(&cancel),
        &vec![[0.4; 3]; 900],
        (900, 1),
        |p| [p, p],
        |_, _, _| [0; 3],
        || cancel.load(Ordering::Relaxed),
        |p| reports.push(p),
    );
    assert!(result.unwrap_err().to_string().contains("canceled"));
    assert_eq!(
        reports,
        vec![Progress {
            completed: 0,
            total: 2
        }]
    );
}

#[test]
fn malformed_model_output_and_bad_dimensions_fail_without_a_plate() {
    struct Invalid(bool);
    impl Backend for Invalid {
        fn infer(&mut self, mut tile: Vec<f32>) -> Result<Vec<f32>, AiError> {
            if self.0 {
                tile[0] = f32::NAN;
            } else {
                tile.pop();
            }
            Ok(tile)
        }
    }
    for nan in [false, true] {
        assert!(run(
            &mut Invalid(nan),
            &[[0.4; 3]],
            (1, 1),
            |p| [p, p],
            |_, _, _| [0; 3],
            || false,
            |_| {}
        )
        .is_err());
    }
    for dims in [(0, 1), (usize::MAX, 2), (129_000_000, 1), (2, 2)] {
        assert!(run(
            &mut Deterministic,
            &[[0.4; 3]],
            dims,
            |p| [p, p],
            |_, _, _| [0; 3],
            || false,
            |_| {}
        )
        .is_err());
    }
    assert!(run(
        &mut Deterministic,
        &[[0.4; 3]],
        (1, 1),
        |p| [p, p],
        |_, _, _| [0; 3],
        || true,
        |_| {}
    )
    .is_err());
}
