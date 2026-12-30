//! Dynamic ONNX C API used only inside the isolated Windows worker process.
use libloading::Library;
use ort_sys::*;
use std::{
    ffi::{CStr, CString},
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr,
};

pub struct Native {
    api: &'static OrtApi,
    env: *mut OrtEnv,
    session: *mut OrtSession,
    memory: *mut OrtMemoryInfo,
    libraries: Vec<Library>,
}

impl Native {
    pub fn load(directory: &Path, graph: &Path) -> Result<Self, String> {
        let directory = directory.canonicalize().map_err(|e| e.to_string())?;
        // Absolute dependency paths plus DLL_LOAD_DIR avoid the current-directory search.
        let load = |path: &Path| unsafe {
            libloading::os::windows::Library::load_with_flags(path, 0x00000100 | 0x00001000)
                .map(Library::from)
                .map_err(|e| format!("{}: {e}", path.display()))
        };
        let runtime = load(&directory.join("onnxruntime.dll"))?;
        let base = unsafe {
            let entry = runtime
                .get::<unsafe extern "system" fn() -> *const OrtApiBase>(b"OrtGetApiBase\0")
                .map_err(|e| e.to_string())?;
            entry().as_ref().ok_or("missing ONNX API base")?
        };
        // A newer runtime returns the stable API-24 prefix expected by these bindings.
        let api = unsafe {
            (base.GetApi)(24)
                .as_ref()
                .ok_or("ONNX runtime does not support API 24")?
        };
        let mut state = Self {
            api,
            env: ptr::null_mut(),
            session: ptr::null_mut(),
            memory: ptr::null_mut(),
            libraries: vec![runtime],
        };
        for name in [
            "tensorrt_rtx_1_6.dll",
            "tensorrt_plugins.dll",
            "tensorrt_onnxparser_rtx_1_6.dll",
        ] {
            state.libraries.push(load(&directory.join(name))?);
        }
        unsafe {
            let status = (api.CreateEnv)(
                OrtLoggingLevel::ORT_LOGGING_LEVEL_ERROR,
                concat!(env!("RPE_BRAND_RTX_SESSION_NAME"), "\0")
                    .as_ptr()
                    .cast(),
                &mut state.env,
            );
            state.check(status)?;
        }
        state.configure(&directory, graph)?;
        unsafe {
            let status = (api.CreateCpuMemoryInfo)(
                OrtAllocatorType::OrtArenaAllocator,
                OrtMemType::OrtMemTypeDefault,
                &mut state.memory,
            );
            state.check(status)?;
        }
        Ok(state)
    }
    fn configure(&mut self, directory: &Path, graph: &Path) -> Result<(), String> {
        let api = self.api;
        let mut options = ptr::null_mut();
        unsafe {
            self.check((api.CreateSessionOptions)(&mut options))?;
        }
        let result = (|| unsafe {
            self.check((api.SetIntraOpNumThreads)(options, 2))?;
            self.check((api.DisableMemPattern)(options))?;
            let plugin = wide(&directory.join("onnxruntime_providers_nv_tensorrt_rtx.dll"));
            self.check((api.RegisterExecutionProviderLibrary)(
                self.env,
                c"NvTensorRTRTXExecutionProvider".as_ptr(),
                plugin.as_ptr(),
            ))?;
            let mut devices = ptr::null();
            let mut count = 0;
            self.check((api.GetEpDevices)(self.env, &mut devices, &mut count))?;
            let devices = if count == 0 {
                &[][..]
            } else {
                std::slice::from_raw_parts(devices, count)
            };
            let selected: Vec<_> = devices
                .iter()
                .copied()
                .filter(|&d| {
                    CStr::from_ptr((api.EpDevice_EpName)(d))
                        .to_bytes()
                        .starts_with(b"NvTensorRTRTX")
                })
                .collect();
            if selected.is_empty() {
                return Err("No compatible TensorRT RTX device".into());
            }
            let cache = directory.join("cache");
            std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
            let cache =
                CString::new(cache.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
            let keys = [
                c"enable_cuda_graph".as_ptr(),
                c"nv_persistent_context_memory".as_ptr(),
                c"nv_runtime_cache_path".as_ptr(),
            ];
            let values = [c"0".as_ptr(), c"1".as_ptr(), cache.as_ptr()];
            self.check((api.SessionOptionsAppendExecutionProvider_V2)(
                options,
                self.env,
                selected.as_ptr(),
                selected.len(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len(),
            ))?;
            let status =
                (api.CreateSession)(self.env, wide(graph).as_ptr(), options, &mut self.session);
            self.check(status)
        })();
        unsafe {
            (api.ReleaseSessionOptions)(options);
        }
        result
    }
    pub fn infer(&self, values: &mut [f32]) -> Result<Vec<f32>, String> {
        let api = self.api;
        let mut input = ptr::null_mut();
        let mut output = ptr::null_mut();
        let mut shape_info = ptr::null_mut();
        let result = (|| unsafe {
            let shape = [1, 3, 512, 512];
            self.check((api.CreateTensorWithDataAsOrtValue)(
                self.memory,
                values.as_mut_ptr().cast(),
                std::mem::size_of_val(values),
                shape.as_ptr(),
                4,
                ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT,
                &mut input,
            ))?;
            self.check((api.Run)(
                self.session,
                ptr::null(),
                [c"image".as_ptr()].as_ptr(),
                [input.cast_const()].as_ptr(),
                1,
                [c"denoised".as_ptr()].as_ptr(),
                1,
                &mut output,
            ))?;
            self.check((api.GetTensorTypeAndShape)(output, &mut shape_info))?;
            let mut rank = 0;
            self.check((api.GetDimensionsCount)(shape_info, &mut rank))?;
            if rank != 4 {
                return Err("incompatible TensorRT output rank".into());
            }
            let mut actual = [0i64; 4];
            self.check((api.GetDimensions)(shape_info, actual.as_mut_ptr(), 4))?;
            let mut dtype = ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_UNDEFINED;
            self.check((api.GetTensorElementType)(shape_info, &mut dtype))?;
            if actual != shape
                || dtype != ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT
            {
                return Err("incompatible TensorRT output shape or type".into());
            }
            let mut data = ptr::null_mut();
            self.check((api.GetTensorMutableData)(output, &mut data))?;
            let predicted = std::slice::from_raw_parts(data.cast::<f32>(), values.len());
            if predicted.iter().any(|v| !v.is_finite()) {
                return Err("nonfinite TensorRT prediction".into());
            }
            Ok(predicted.to_vec())
        })();
        unsafe {
            if !shape_info.is_null() {
                (api.ReleaseTensorTypeAndShapeInfo)(shape_info);
            }
            if !output.is_null() {
                (api.ReleaseValue)(output);
            }
            if !input.is_null() {
                (api.ReleaseValue)(input);
            }
        }
        result
    }
    fn check(&self, status: OrtStatusPtr) -> Result<(), String> {
        if status.0.is_null() {
            return Ok(());
        }
        unsafe {
            let error = CStr::from_ptr((self.api.GetErrorMessage)(status.0))
                .to_string_lossy()
                .into_owned();
            (self.api.ReleaseStatus)(status.0);
            Err(error)
        }
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                (self.api.ReleaseSession)(self.session);
            }
            if !self.memory.is_null() {
                (self.api.ReleaseMemoryInfo)(self.memory);
            }
            if !self.env.is_null() {
                (self.api.ReleaseEnv)(self.env);
            }
        }
    }
}
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
