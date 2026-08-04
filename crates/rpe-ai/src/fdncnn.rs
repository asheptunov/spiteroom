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

/// Backend seam used by the tiled denoiser. Tests can inject an identity or
/// deterministic residual predictor without loading Core ML.
pub trait DenoiseBackend {
    fn infer(&mut self, rgb_chw: &[f32], sigma: f32) -> Result<Vec<f32>, FdncnnError>;
}

impl DenoiseBackend for Fdncnn {
    fn infer(&mut self, rgb_chw: &[f32], sigma: f32) -> Result<Vec<f32>, FdncnnError> {
        Fdncnn::infer(self, rgb_chw, sigma)
    }
}

/// Apply a fixed-shape FDnCNN residual model over an HWC linear-RGB image.
/// Tiles are 256px with a 32px overlap and feathered accumulation, so the
/// result has no seams at tile boundaries. The backend returns predicted noise
/// (the FDnCNN convention), which is subtracted from the input.
pub fn denoise_tiled<B, C>(
    backend: &mut B,
    input: &[[f32; 3]],
    width: usize,
    height: usize,
    sigma: f32,
    mut cancelled: C,
) -> Result<Vec<[f32; 3]>, FdncnnError>
where
    B: DenoiseBackend,
    C: FnMut() -> bool,
{
    if input.len() != width.saturating_mul(height) || width == 0 || height == 0 {
        return Err(FdncnnError::BadInput);
    }
    const SIDE: usize = 256;
    const OVERLAP: usize = 32;
    const STRIDE: usize = SIDE - OVERLAP;
    let mut sums = vec![[0.0f32; 3]; input.len()];
    let mut weights = vec![0.0f32; input.len()];
    let mut y0 = 0;
    while y0 < height {
        let mut x0 = 0;
        while x0 < width {
            if cancelled() {
                return Err(FdncnnError::Inference);
            }
            let mut tile = vec![0.0f32; 3 * SIDE * SIDE];
            for ty in 0..SIDE {
                let y = (y0 + ty).min(height - 1);
                for tx in 0..SIDE {
                    let x = (x0 + tx).min(width - 1);
                    let p = input[y * width + x];
                    let i = ty * SIDE + tx;
                    tile[i] = p[0];
                    tile[SIDE * SIDE + i] = p[1];
                    tile[2 * SIDE * SIDE + i] = p[2];
                }
            }
            let residual = backend.infer(&tile, sigma)?;
            if residual.len() != tile.len() {
                return Err(FdncnnError::Inference);
            }
            for ty in 0..SIDE {
                let y = y0 + ty;
                if y >= height {
                    continue;
                }
                for tx in 0..SIDE {
                    let x = x0 + tx;
                    if x >= width {
                        continue;
                    }
                    let edge = tx.min(SIDE - 1 - tx).min(ty.min(SIDE - 1 - ty));
                    let weight = (edge as f32 / OVERLAP as f32).clamp(0.05, 1.0);
                    let i = y * width + x;
                    let t = ty * SIDE + tx;
                    for c in 0..3 {
                        sums[i][c] +=
                            (tile[c * SIDE * SIDE + t] - residual[c * SIDE * SIDE + t]) * weight;
                    }
                    weights[i] += weight;
                }
            }
            if x0 + STRIDE >= width {
                break;
            }
            x0 += STRIDE;
        }
        if y0 + STRIDE >= height {
            break;
        }
        y0 += STRIDE;
    }
    Ok(sums
        .into_iter()
        .zip(weights)
        .map(|(sum, weight)| {
            let w = weight.max(f32::EPSILON);
            [sum[0] / w, sum[1] / w, sum[2] / w]
        })
        .collect())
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
        #[cfg(target_os = "macos")]
        {
            let mut output = vec![0.0; rgb.len()];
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

#[cfg(test)]
mod tests {
    use super::*;

    struct ZeroResidual;
    impl DenoiseBackend for ZeroResidual {
        fn infer(&mut self, input: &[f32], _sigma: f32) -> Result<Vec<f32>, FdncnnError> {
            Ok(vec![0.0; input.len()])
        }
    }

    #[test]
    fn identity_backend_has_no_tile_seams() {
        let input: Vec<_> = (0..(513 * 389))
            .map(|i| [i as f32 / 1000.0, 0.2, 0.8])
            .collect();
        let mut backend = ZeroResidual;
        let output = denoise_tiled(&mut backend, &input, 513, 389, 25.0, || false).unwrap();
        let max_error = output
            .iter()
            .zip(input.iter())
            .flat_map(|(a, b)| a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()))
            .fold(0.0f32, f32::max);
        assert!(max_error < 1e-3, "max tile error: {max_error}");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn infer_checks_input_length_before_reporting_unsupported() {
        let denoiser = Fdncnn {};

        assert!(matches!(
            denoiser.infer(&vec![0.0; 3 * 256 * 256], 25.0),
            Err(FdncnnError::Unsupported)
        ));
        assert!(matches!(
            denoiser.infer(&[], 25.0),
            Err(FdncnnError::BadInput)
        ));
    }
}
