//! Pinned SCUNet real-photo model and cross-platform ONNX session.
use crate::{AiError, ModelSpec};
use ort::{ep, session::Session, value::Tensor};
use std::path::{Path, PathBuf};

pub const SIDE: usize = 512;
pub const GRAPH: ModelSpec = ModelSpec {
    name: "scunet_color_real_psnr.onnx",
    url: "https://huggingface.co/Heliosoph/scunet-onnx/resolve/6d11417ee2fbcc73783c502a238ac115097754fe/scunet_color_real_psnr.onnx",
    sha256: "231be201ab413dbc999d7951caa9844846b93a12a40a41e037d6b5888ed4e88c",
    bytes: 3_798_678, side: SIDE, mean: [0.0; 3], std: [1.0; 3],
};
pub const WEIGHTS: ModelSpec = ModelSpec {
    name: "scunet_color_real_psnr.onnx.data",
    url: "https://huggingface.co/Heliosoph/scunet-onnx/resolve/6d11417ee2fbcc73783c502a238ac115097754fe/scunet_color_real_psnr.onnx.data",
    sha256: "98825ea1210b641c71e5f052f582c70c49fd44b35387ebe2c034268c17df3feb",
    bytes: 73_138_176, side: SIDE, mean: [0.0; 3], std: [1.0; 3],
};

pub trait Backend {
    /// NCHW, sRGB in [0,1]; returns cleaned sRGB (not a residual).
    fn infer(&mut self, input: Vec<f32>) -> Result<Vec<f32>, AiError>;
}

pub struct Model {
    session: Session,
    pub provider: String,
}
impl Model {
    pub fn load(path: &Path, cpu_only: bool) -> Result<Self, AiError> {
        let accelerated = if cfg!(target_os = "windows") {
            Some(ep::DirectML::default().build().error_on_failure())
        } else if cfg!(target_os = "macos") {
            Some(
                ep::CoreML::default()
                    .with_static_input_shapes(true)
                    .with_model_format(ep::coreml::ModelFormat::MLProgram)
                    .build()
                    .error_on_failure(),
            )
        } else {
            None
        };
        if !cpu_only {
            if let Some(provider) = accelerated {
                if let Ok(session) = session(path, Some(provider)) {
                    return Ok(Self {
                        session,
                        provider: if cfg!(target_os = "windows") {
                            "DirectML"
                        } else {
                            "Core ML"
                        }
                        .into(),
                    });
                }
            }
        }
        Ok(Self {
            session: session(path, None)?,
            provider: "CPU".into(),
        })
    }
}
fn session(
    path: &Path,
    provider: Option<ep::ExecutionProviderDispatch>,
) -> Result<Session, AiError> {
    let error = |message: String| AiError::ModelLoad {
        path: PathBuf::from(path),
        message,
    };
    let mut builder = Session::builder()
        .map_err(|e| error(e.to_string()))?
        .with_intra_threads(2)
        .map_err(|e| error(e.to_string()))?
        .with_parallel_execution(false)
        .map_err(|e| error(e.to_string()))?
        .with_memory_pattern(false)
        .map_err(|e| error(e.to_string()))?
        .with_dimension_override("batch", 1)
        .map_err(|e| error(e.to_string()))?
        .with_dimension_override("height", SIDE as i64)
        .map_err(|e| error(e.to_string()))?
        .with_dimension_override("width", SIDE as i64)
        .map_err(|e| error(e.to_string()))?;
    if let Some(provider) = provider {
        builder = builder
            .with_execution_providers([provider])
            .map_err(|e| error(e.to_string()))?;
    }
    builder
        .commit_from_file(path)
        .map_err(|e| error(e.to_string()))
}
impl Backend for Model {
    fn infer(&mut self, input: Vec<f32>) -> Result<Vec<f32>, AiError> {
        if input.len() != 3 * SIDE * SIDE || input.iter().any(|v| !v.is_finite()) {
            return Err(AiError::BadInput(
                "denoise requires finite 512×512 RGB".into(),
            ));
        }
        let fail = |e: ort::Error| AiError::Inference(e.to_string());
        let tensor = Tensor::from_array(([1usize, 3, SIDE, SIDE], input)).map_err(fail)?;
        let output = self
            .session
            .run(ort::inputs!["image" => tensor])
            .map_err(fail)?;
        let (shape, values) = output
            .get("denoised")
            .ok_or_else(|| AiError::Inference("model has no denoised output".into()))?
            .try_extract_tensor::<f32>()
            .map_err(fail)?;
        if shape.as_ref() != [1, 3, SIDE as i64, SIDE as i64]
            || values.iter().any(|v| !v.is_finite())
        {
            return Err(AiError::Inference(
                "incompatible denoise output shape or non-finite pixels".into(),
            ));
        }
        Ok(values.to_vec())
    }
}
