//! Subject segmentation via ONNX Runtime: ISNet (DIS) pre/post-processing
//! around an [`ort::session::Session`].
//!
//! The pipeline mirrors the reference implementation (rembg's ISNet session):
//! bilinear-resize the RGB input to the model's square side, scale to
//! `[0,1]`, shift by mean 0.5 (std 1.0), run NCHW, then min-max normalize the
//! first output back to `[0,1]`. Verified against the real model on the repo
//! fixture in the issue-176 spike.

use std::path::Path;

use ort::ep;
use ort::session::Session;
use ort::value::Tensor;

use crate::{AiError, Coverage, SubjectBackend};

/// The real ort-backed subject model. Construction is the expensive part
/// (session build was ~8 s for ISNet in the spike), so callers keep one
/// instance alive; [`SubjectModel::segment`] itself was ~0.6 s at 1024².
pub struct SubjectModel {
    session: Session,
    side: usize,
    input_name: String,
    output_name: String,
}

impl SubjectModel {
    /// Load the model at `path`, registering the CoreML execution provider
    /// ahead of the default CPU fallback. CoreML registration is a no-op off
    /// macOS; ONNX Runtime falls back per-node, so this never hard-fails on
    /// an unsupported platform.
    pub fn load(path: &Path, side: usize) -> Result<Self, AiError> {
        let err = |message: String| AiError::ModelLoad {
            path: path.to_path_buf(),
            message,
        };
        let mut builder = Session::builder().map_err(|e| err(e.to_string()))?;
        builder = builder
            .with_execution_providers([ep::CoreML::default().build()])
            .map_err(|e| err(e.to_string()))?;
        let session = builder
            .commit_from_file(path)
            .map_err(|e| err(e.to_string()))?;
        let input_name = session
            .inputs()
            .first()
            .ok_or_else(|| err("model has no inputs".into()))?
            .name()
            .to_string();
        let output_name = session
            .outputs()
            .first()
            .ok_or_else(|| err("model has no outputs".into()))?
            .name()
            .to_string();
        Ok(SubjectModel {
            session,
            side,
            input_name,
            output_name,
        })
    }
}

impl SubjectBackend for SubjectModel {
    fn segment(&mut self, rgb: &[u8], w: usize, h: usize) -> Result<Coverage, AiError> {
        let spec = crate::SUBJECT_MODEL;
        let chw = preprocess(rgb, w, h, self.side, spec.mean, spec.std)?;
        let side = self.side;
        let tensor = Tensor::from_array(([1usize, 3, side, side], chw))
            .map_err(|e| AiError::Inference(e.to_string()))?;
        let outputs = self
            .session
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|e| AiError::Inference(e.to_string()))?;
        let (shape, data) = outputs[self.output_name.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| AiError::Inference(e.to_string()))?;
        postprocess(shape.iter().product::<i64>(), data, side)
    }
}

/// Shared preprocessing: validate, bilinear-resize to `side`², scale to
/// `[0,1]`, apply `(v - mean) / std` per channel, NCHW. Split from
/// [`SubjectModel`] so the tensor recipe is unit-testable without weights, and
/// parameterized by mean/std so the ISNet and ADE20K models share one path
/// (ISNet is mean 0.5 / std 1.0, i.e. the original `v/255 - 0.5`).
pub(crate) fn preprocess(
    rgb: &[u8],
    w: usize,
    h: usize,
    side: usize,
    mean: [f32; 3],
    std: [f32; 3],
) -> Result<Vec<f32>, AiError> {
    if w == 0 || h == 0 || rgb.len() < w * h * 3 {
        return Err(AiError::BadInput(format!(
            "expected {w}x{h}x3 = {} bytes, got {}",
            w * h * 3,
            rgb.len()
        )));
    }
    let resized = resize_rgb(rgb, w, h, side, side);
    let mut chw = vec![0f32; 3 * side * side];
    for i in 0..side * side {
        for c in 0..3 {
            chw[c * side * side + i] = (resized[i * 3 + c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
    Ok(chw)
}

/// ISNet postprocessing: shape-check the model output, then min-max normalize
/// to `[0,1]` (the reference post-process). A constant map (hi == lo) means
/// "no subject found" and flattens to zero.
fn postprocess(elements: i64, data: &[f32], side: usize) -> Result<Coverage, AiError> {
    let n = side * side;
    if elements != n as i64 {
        return Err(AiError::Inference(format!(
            "unexpected output shape ({elements} elements), want {n}"
        )));
    }
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for &v in data {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    let scale = (hi - lo).max(1e-6);
    Ok(Coverage {
        width: side,
        height: side,
        data: data.iter().map(|v| (v - lo) / scale).collect(),
    })
}

/// Plain bilinear resize of interleaved 8-bit RGB. Quality-sufficient for a
/// segmentation input (the model itself is the low-pass filter); avoids an
/// `image`-crate dependency for one resample.
fn resize_rgb(rgb: &[u8], w: usize, h: usize, out_w: usize, out_h: usize) -> Vec<u8> {
    let mut out = vec![0u8; out_w * out_h * 3];
    for oy in 0..out_h {
        // Map output pixel centers into input space (texel-center convention).
        let sy = ((oy as f32 + 0.5) / out_h as f32 * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (y0, fy) = (sy as usize, sy - sy.floor());
        let y1 = (y0 + 1).min(h - 1);
        for ox in 0..out_w {
            let sx = ((ox as f32 + 0.5) / out_w as f32 * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
            let (x0, fx) = (sx as usize, sx - sx.floor());
            let x1 = (x0 + 1).min(w - 1);
            for c in 0..3 {
                let s = |x: usize, y: usize| rgb[(y * w + x) * 3 + c] as f32;
                let top = s(x0, y0) * (1.0 - fx) + s(x1, y0) * fx;
                let bot = s(x0, y1) * (1.0 - fx) + s(x1, y1) * fx;
                out[(oy * out_w + ox) * 3 + c] = (top * (1.0 - fy) + bot * fy).round() as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_preserves_flat_colors() {
        // A flat green image stays flat green at any output size.
        let (w, h) = (7, 5);
        let mut rgb = vec![0u8; w * h * 3];
        for px in rgb.chunks_mut(3) {
            px.copy_from_slice(&[10, 200, 30]);
        }
        let out = resize_rgb(&rgb, w, h, 16, 16);
        assert!(out.chunks(3).all(|p| p == [10, 200, 30]));
    }

    #[test]
    fn resize_identity_is_lossless() {
        // Same in/out dims: texel centers align exactly, so bytes round-trip.
        let (w, h) = (4, 3);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 251) as u8).collect();
        assert_eq!(resize_rgb(&rgb, w, h, w, h), rgb);
    }

    #[test]
    fn resize_downscale_averages_neighbors() {
        // 2x1 black/white → 1x1 mid-gray (bilinear at the shared center).
        let rgb = vec![0, 0, 0, 255, 255, 255];
        let out = resize_rgb(&rgb, 2, 1, 1, 1);
        for c in out {
            assert!((c as i32 - 128).abs() <= 1, "expected ~mid-gray, got {c}");
        }
    }

    /// ISNet's mean/std, spelled out so these tests read the same as before the
    /// preprocess generalization.
    const ISNET_MEAN: [f32; 3] = [0.5, 0.5, 0.5];
    const ISNET_STD: [f32; 3] = [1.0, 1.0, 1.0];

    #[test]
    fn preprocess_normalizes_and_lays_out_nchw() {
        // A 1x1 pure-red pixel at side 2: R plane = (255/255 - 0.5) = 0.5,
        // G/B planes = -0.5, planes contiguous in NCHW order.
        let chw = preprocess(&[255, 0, 0], 1, 1, 2, ISNET_MEAN, ISNET_STD).unwrap();
        assert_eq!(chw.len(), 3 * 2 * 2);
        assert!(chw[..4].iter().all(|&v| (v - 0.5).abs() < 1e-6), "R plane");
        assert!(
            chw[4..].iter().all(|&v| (v + 0.5).abs() < 1e-6),
            "G/B planes"
        );
    }

    #[test]
    fn preprocess_rejects_undersized_or_empty_input() {
        assert!(matches!(
            preprocess(&[0u8; 10], 4, 4, 2, ISNET_MEAN, ISNET_STD),
            Err(AiError::BadInput(_))
        ));
        assert!(matches!(
            preprocess(&[], 0, 4, 2, ISNET_MEAN, ISNET_STD),
            Err(AiError::BadInput(_))
        ));
    }

    #[test]
    fn preprocess_bit_identical_to_isnet_recipe() {
        // Select Subject and Select Background must be byte-for-byte unchanged
        // by the mean/std generalization (#236). Recompute the pre-change
        // formula (`v/255 - 0.5`) independently and require exact equality —
        // not approximate — on a non-trivial input.
        let (w, h, side) = (9usize, 5usize, 8usize);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i * 37 % 256) as u8).collect();

        let spec = crate::SUBJECT_MODEL;
        let got = preprocess(&rgb, w, h, side, spec.mean, spec.std).unwrap();

        let resized = resize_rgb(&rgb, w, h, side, side);
        let mut want = vec![0f32; 3 * side * side];
        for i in 0..side * side {
            for c in 0..3 {
                want[c * side * side + i] = resized[i * 3 + c] as f32 / 255.0 - 0.5;
            }
        }
        assert_eq!(got, want, "ISNet preprocessing must not have shifted");
    }

    #[test]
    fn preprocess_applies_per_channel_mean_and_std() {
        // ImageNet normalization: a mid-gray pixel maps to (0.5 - mean)/std,
        // which differs per channel — proving std actually divides.
        let spec = crate::SEMANTIC_MODEL;
        let chw = preprocess(&[128, 128, 128], 1, 1, 1, spec.mean, spec.std).unwrap();
        for (c, (&got, (&mean, &std))) in chw
            .iter()
            .zip(spec.mean.iter().zip(spec.std.iter()))
            .enumerate()
        {
            let want = (128.0 / 255.0 - mean) / std;
            assert!(
                (got - want).abs() < 1e-6,
                "channel {c}: got {got}, want {want}"
            );
        }
        // The three channels must not coincide, or the test would pass with std ignored.
        assert!((chw[0] - chw[1]).abs() > 1e-3);
    }

    #[test]
    fn postprocess_minmax_normalizes_and_checks_shape() {
        // A 2x2 ramp normalizes to [0, 1]; ordering is preserved.
        let cov = postprocess(4, &[1.0, 2.0, 3.0, 5.0], 2).unwrap();
        assert_eq!((cov.width, cov.height), (2, 2));
        assert_eq!(cov.data[0], 0.0);
        assert_eq!(cov.data[3], 1.0);
        assert!(cov.data[1] < cov.data[2]);

        // A constant map flattens to zero ("no subject found"), not NaN.
        let flat = postprocess(4, &[0.7; 4], 2).unwrap();
        assert!(flat.data.iter().all(|&v| v.abs() < 1e-3));

        // A wrong element count is an inference error.
        assert!(matches!(
            postprocess(5, &[0.0; 5], 2),
            Err(AiError::Inference(_))
        ));
    }

    #[test]
    fn load_surfaces_a_missing_model_as_model_load_error() {
        match SubjectModel::load(Path::new("/nonexistent/model.onnx"), 8) {
            Err(AiError::ModelLoad { path, .. }) => {
                assert_eq!(path, Path::new("/nonexistent/model.onnx"))
            }
            Err(other) => panic!("expected ModelLoad, got {other}"),
            Ok(_) => panic!("loading a nonexistent model must fail"),
        }
    }
}
