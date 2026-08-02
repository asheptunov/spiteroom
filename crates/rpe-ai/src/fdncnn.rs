use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum FdncnnError {
    #[error("FDnCNN is only available on macOS")]
    Unsupported,
    #[error("failed to load FDnCNN Core ML model")]
    Load,
    #[error("FDnCNN inference failed")]
    Inference,
    #[error("expected exactly 256x256 RGB input")]
    BadInput,
}

#[cfg(target_os = "macos")]
mod native {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_int, c_void};

    extern "C" {
        pub fn rpe_fdncnn_create(path: *const c_char) -> *mut c_void;
        pub fn rpe_fdncnn_destroy(pointer: *mut c_void);
        pub fn rpe_fdncnn_infer(
            pointer: *mut c_void,
            input: *const f32,
            sigma: f32,
            output: *mut f32,
        ) -> c_int;
    }

    pub struct Handle(pub *mut c_void);
    unsafe impl Send for Handle {}
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { rpe_fdncnn_destroy(self.0) }
        }
    }

    pub fn load(path: &std::path::Path) -> Option<Handle> {
        let path = CString::new(path.to_string_lossy().as_bytes()).ok()?;
        let pointer = unsafe { rpe_fdncnn_create(path.as_ptr()) };
        (!pointer.is_null()).then_some(Handle(pointer))
    }
}

pub struct Fdncnn {
    #[cfg(target_os = "macos")]
    handle: native::Handle,
}

impl Fdncnn {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, FdncnnError> {
        #[cfg(target_os = "macos")]
        {
            let handle = native::load(path.as_ref()).ok_or(FdncnnError::Load)?;
            return Ok(Self { handle });
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = path;
            Err(FdncnnError::Unsupported)
        }
    }

    pub fn infer(&self, rgb: &[f32], sigma: f32) -> Result<Vec<f32>, FdncnnError> {
        if rgb.len() != 3 * 256 * 256 {
            return Err(FdncnnError::BadInput);
        }
        let mut output = vec![0.0; rgb.len()];
        #[cfg(target_os = "macos")]
        {
            let code = unsafe {
                native::rpe_fdncnn_infer(self.handle.0, rgb.as_ptr(), sigma, output.as_mut_ptr())
            };
            if code != 0 {
                return Err(FdncnnError::Inference);
            }
            return Ok(output);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = sigma;
            Err(FdncnnError::Unsupported)
        }
    }
}
