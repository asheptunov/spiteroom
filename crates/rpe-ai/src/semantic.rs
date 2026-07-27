//! ADE20K semantic segmentation via ONNX Runtime (#236): the same
//! session/preprocess shape as [`crate::SubjectModel`], but the graph emits one
//! probability plane per class instead of a single coverage map.
//!
//! A "target" (Sky, Vegetation, …) is a set of ADE20K class indices, and its
//! coverage is the **sum of those planes' probabilities**. Summing rather than
//! taking `argmax` is what keeps edges soft: a boundary pixel that is 60% sky
//! contributes 0.6, so clouds and foliage feather instead of aliasing into a
//! hard stair-step. Because the classes in a target are disjoint, the sum is a
//! genuine probability and cannot exceed 1.

use std::path::Path;

use ort::ep;
use ort::session::Session;
use ort::value::Tensor;

use crate::{AiError, Coverage, SemanticBackend, ADE20K_CLASSES};

/// The real ort-backed ADE20K model. As with [`crate::SubjectModel`],
/// construction is the expensive part, so callers keep one instance alive.
pub struct SemanticModel {
    session: Session,
    side: usize,
    mean: [f32; 3],
    std: [f32; 3],
    input_name: String,
    output_name: String,
}

impl SemanticModel {
    /// Load the model at `path`, registering the CoreML execution provider
    /// ahead of the default CPU fallback (a no-op off macOS, per-node fallback
    /// everywhere) — identical to [`crate::SubjectModel::load`].
    pub fn load(path: &Path, side: usize, mean: [f32; 3], std: [f32; 3]) -> Result<Self, AiError> {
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
        Ok(SemanticModel {
            session,
            side,
            mean,
            std,
            input_name,
            output_name,
        })
    }
}

impl SemanticBackend for SemanticModel {
    fn segment_classes(
        &mut self,
        rgb: &[u8],
        w: usize,
        h: usize,
        classes: &[u16],
    ) -> Result<Coverage, AiError> {
        let chw = crate::subject::preprocess(rgb, w, h, self.side, self.mean, self.std)?;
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
        // Trust the graph's own spatial dims rather than assuming `side`: the
        // decoder interpolates to its configured output grid, which need not
        // match the input side if the export ever changes.
        let (h_out, w_out) = output_dims(shape)?;
        class_coverage(data, ADE20K_CLASSES, h_out, w_out, classes)
    }
}

/// Extract `(h, w)` from a `[1, C, H, W]` output shape. Split from
/// [`SemanticModel::segment_classes`] so the shape-validation logic is
/// unit-testable without the 187 MB weights or a live `ort::Session`.
pub(crate) fn output_dims(shape: &[i64]) -> Result<(usize, usize), AiError> {
    let dims: Vec<usize> = shape.iter().map(|&d| d as usize).collect();
    match dims.as_slice() {
        [_, _, h, w] => Ok((*h, *w)),
        other => Err(AiError::Inference(format!(
            "expected a 4-D [1,C,H,W] output, got {other:?}"
        ))),
    }
}

/// Sum the probability planes of `classes` from a `[1, num_classes, h, w]`
/// output. Split from [`SemanticModel`] so the class arithmetic is unit-testable
/// without the 187 MB weights.
///
/// The exported graph already softmaxes (the reference decoder's
/// `use_softmax=True` path), so this sums probabilities directly and only
/// clamps for float slop.
pub(crate) fn class_coverage(
    planes: &[f32],
    num_classes: usize,
    h: usize,
    w: usize,
    classes: &[u16],
) -> Result<Coverage, AiError> {
    let plane = h * w;
    if planes.len() != num_classes * plane {
        return Err(AiError::Inference(format!(
            "expected {} elements for {num_classes}x{h}x{w}, got {}",
            num_classes * plane,
            planes.len()
        )));
    }
    if classes.is_empty() {
        return Err(AiError::Inference("no classes requested".into()));
    }
    if let Some(bad) = classes.iter().find(|&&c| c as usize >= num_classes) {
        return Err(AiError::Inference(format!(
            "class index {bad} out of range for {num_classes} classes"
        )));
    }

    let mut data = vec![0f32; plane];
    for &c in classes {
        let base = c as usize * plane;
        for (out, &p) in data.iter_mut().zip(&planes[base..base + plane]) {
            *out += p;
        }
    }
    for v in &mut data {
        *v = v.clamp(0.0, 1.0);
    }
    Ok(Coverage {
        width: w,
        height: h,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SemanticTarget;

    /// Build a [1, C, 2, 2] plane buffer from per-class constant values.
    fn planes(vals: &[f32]) -> Vec<f32> {
        vals.iter().flat_map(|&v| [v; 4]).collect()
    }

    #[test]
    fn single_class_coverage_is_that_planes_probability() {
        let p = planes(&[0.1, 0.7, 0.2]);
        let cov = class_coverage(&p, 3, 2, 2, &[1]).unwrap();
        assert_eq!((cov.width, cov.height), (2, 2));
        assert!(cov.data.iter().all(|&v| (v - 0.7).abs() < 1e-6));
    }

    #[test]
    fn multi_class_coverage_sums_the_group() {
        // Vegetation-style group: three planes that together own the pixel.
        let p = planes(&[0.1, 0.25, 0.15, 0.5]);
        let cov = class_coverage(&p, 4, 2, 2, &[1, 2, 3]).unwrap();
        assert!(
            cov.data.iter().all(|&v| (v - 0.9).abs() < 1e-6),
            "0.25 + 0.15 + 0.5 = 0.9, got {:?}",
            cov.data
        );
    }

    #[test]
    fn coverage_is_soft_not_binary() {
        // The whole point of summing probabilities instead of argmax: a
        // boundary pixel lands strictly between 0 and 1.
        let p = planes(&[0.45, 0.55]);
        let cov = class_coverage(&p, 2, 2, 2, &[0]).unwrap();
        assert!(
            cov.data.iter().all(|&v| v > 0.4 && v < 0.5),
            "expected a partial value, got {:?}",
            cov.data
        );
    }

    #[test]
    fn coverage_clamps_float_slop_to_one() {
        // Probabilities that sum marginally past 1.0 must not exceed it.
        let p = planes(&[0.6, 0.6]);
        let cov = class_coverage(&p, 2, 2, 2, &[0, 1]).unwrap();
        assert!(cov.data.iter().all(|&v| v == 1.0));
    }

    #[test]
    fn coverage_rejects_bad_shape_empty_and_out_of_range_classes() {
        let p = planes(&[0.5, 0.5]);
        // Wrong element count for the claimed dims.
        assert!(matches!(
            class_coverage(&p, 3, 2, 2, &[0]),
            Err(AiError::Inference(_))
        ));
        // No classes requested.
        assert!(matches!(
            class_coverage(&p, 2, 2, 2, &[]),
            Err(AiError::Inference(_))
        ));
        // Index past the class dimension — the failure mode of a mis-specified
        // target table, which must be an error rather than a silent wrong mask.
        assert!(matches!(
            class_coverage(&p, 2, 2, 2, &[2]),
            Err(AiError::Inference(_))
        ));
    }

    #[test]
    fn every_target_is_non_empty_in_range_and_disjoint() {
        // A wrong index yields a plausible-looking mask of the wrong thing, so
        // pin the table: in range, non-empty, and no class claimed twice.
        let mut seen: Vec<u16> = Vec::new();
        for t in SemanticTarget::ALL {
            let cls = t.classes();
            assert!(!cls.is_empty(), "{} has no classes", t.label());
            for &c in cls {
                assert!(
                    (c as usize) < ADE20K_CLASSES,
                    "{}: class {c} out of range",
                    t.label()
                );
                assert!(
                    !seen.contains(&c),
                    "{}: class {c} already claimed by another target",
                    t.label()
                );
                seen.push(c);
            }
        }
    }

    #[test]
    fn sky_is_ade20k_class_two() {
        // Verified against object150_info.csv, which is 1-based: row 3 is sky.
        assert_eq!(SemanticTarget::Sky.classes(), &[2]);
    }

    #[test]
    fn output_dims_reads_h_w_from_a_4d_shape() {
        assert_eq!(output_dims(&[1, 150, 72, 72]).unwrap(), (72, 72));
        // Non-square is legitimate too (a non-square input side).
        assert_eq!(output_dims(&[1, 150, 40, 64]).unwrap(), (40, 64));
    }

    #[test]
    fn output_dims_rejects_a_non_4d_shape() {
        // Missing the batch dim.
        assert!(matches!(
            output_dims(&[150, 72, 72]),
            Err(AiError::Inference(_))
        ));
        // Missing the spatial dims entirely.
        assert!(matches!(output_dims(&[1, 150]), Err(AiError::Inference(_))));
    }

    #[test]
    fn load_surfaces_a_missing_model_as_model_load_error() {
        let spec = crate::SEMANTIC_MODEL;
        match SemanticModel::load(Path::new("/nonexistent/sem.onnx"), 8, spec.mean, spec.std) {
            Err(AiError::ModelLoad { path, .. }) => {
                assert_eq!(path, Path::new("/nonexistent/sem.onnx"))
            }
            Err(other) => panic!("expected ModelLoad, got {other}"),
            Ok(_) => panic!("loading a nonexistent model must fail"),
        }
    }
}
