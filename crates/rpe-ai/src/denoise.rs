//! Pinned SCUNet real-photo model and cross-platform ONNX session.
use crate::{
    denoise_turn::{self, Turn},
    AiError, ModelSpec,
};
use ort::{ep, session::Session, value::Tensor};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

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
    runtime: Runtime,
    pub provider: String,
    /// Last, so the graphics memory is free before the turn ends.
    _turn: Option<Turn>,
}
enum Runtime {
    Native(Session),
    Isolated(crate::denoise_process::Process),
}
impl Model {
    pub fn load(path: &Path, cpu_only: bool) -> Result<Self, AiError> {
        Self::load_cancellable(path, cpu_only, true, Arc::new(AtomicBool::new(false)))
    }
    pub fn load_cancellable(
        path: &Path,
        cpu_only: bool,
        allow_rtx: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self, AiError> {
        Self::load_with_runtime(path, path.parent(), cpu_only, allow_rtx, cancel)
    }
    /// An installed model and the optional runtime may have different owners.
    pub fn load_with_runtime(
        path: &Path,
        runtime: Option<&Path>,
        cpu_only: bool,
        allow_rtx: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self, AiError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiError::Inference("denoise canceled".into()));
        }
        let turn = if cpu_only {
            None
        } else {
            denoise_turn::wait(&cancel)?
        };
        if cfg!(windows) && !cpu_only && allow_rtx {
            if let Some(dir) = runtime.filter(|p| crate::rtx_store::present(p)) {
                if let Some(graph) = crate::rtx_store::bundled_graph().filter(|p| p.is_file()) {
                    let executable =
                        std::env::current_exe().map_err(|e| AiError::Inference(e.to_string()))?;
                    let mut command = std::process::Command::new(executable);
                    command
                        .arg("--rpe-denoise-worker")
                        .arg(crate::rtx_store::directory(dir))
                        .arg(graph);
                    match crate::denoise_process::Process::spawn(&mut command, cancel.clone()) {
                        Ok(process) => {
                            return Ok(Self {
                                runtime: Runtime::Isolated(process),
                                provider: "TensorRT RTX".into(),
                                _turn: turn,
                            })
                        }
                        Err(error) if cancel.load(Ordering::Relaxed) => return Err(error),
                        Err(error) => eprintln!(
                            "TensorRT RTX unavailable; trying the existing backend: {error}"
                        ),
                    }
                }
            }
        }
        if !cpu_only {
            if let Some(provider) = accelerator() {
                // Half precision needs about 7 GB of graphics memory instead of 11.
                let half = if cfg!(windows) {
                    crate::rtx_store::verified_graph()
                } else {
                    None
                };
                let loaded = half
                    .iter()
                    .map(PathBuf::as_path)
                    .chain([path])
                    .find_map(|graph| session(graph, Some(provider.clone())).ok());
                if let Some(session) = loaded {
                    return Ok(Self {
                        runtime: Runtime::Native(session),
                        provider: if cfg!(target_os = "windows") {
                            "DirectML"
                        } else {
                            "Core ML"
                        }
                        .into(),
                        _turn: turn,
                    });
                }
            }
        }
        drop(turn);
        Ok(Self {
            runtime: Runtime::Native(session(path, None)?),
            provider: "CPU".into(),
            _turn: None,
        })
    }
    pub fn is_isolated(&self) -> bool {
        matches!(self.runtime, Runtime::Isolated(_))
    }
    pub fn set_cancel(&mut self, cancel: Arc<AtomicBool>) {
        if let Runtime::Isolated(process) = &mut self.runtime {
            process.set_cancel(cancel);
        }
    }
}
fn accelerator() -> Option<ep::ExecutionProviderDispatch> {
    #[cfg(windows)]
    let provider = Some(ep::DirectML::default().build().error_on_failure());
    #[cfg(target_os = "macos")]
    let provider = Some(
        ep::CoreML::default()
            .with_static_input_shapes(true)
            .with_model_format(ep::coreml::ModelFormat::MLProgram)
            .build()
            .error_on_failure(),
    );
    #[cfg(not(any(windows, target_os = "macos")))]
    let provider = None;
    provider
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
        if let Runtime::Isolated(process) = &mut self.runtime {
            return process.infer(input);
        }
        if input.len() != 3 * SIDE * SIDE || input.iter().any(|v| !v.is_finite()) {
            return Err(AiError::BadInput(
                "denoise requires finite 512×512 RGB".into(),
            ));
        }
        let fail = |e: ort::Error| AiError::Inference(e.to_string());
        let tensor = Tensor::from_array(([1usize, 3, SIDE, SIDE], input)).map_err(fail)?;
        let Runtime::Native(session) = &mut self.runtime else {
            unreachable!()
        };
        let output = session.run(ort::inputs!["image" => tensor]).map_err(fail)?;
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

#[test]
fn denoise_uses_the_platform_accelerator() {
    let provider = accelerator();
    #[cfg(windows)]
    assert!(provider.unwrap().downcast_ref::<ep::DirectML>().is_some());
    #[cfg(target_os = "macos")]
    assert!(provider.unwrap().downcast_ref::<ep::CoreML>().is_some());
    #[cfg(not(any(windows, target_os = "macos")))]
    assert!(provider.is_none());
}
