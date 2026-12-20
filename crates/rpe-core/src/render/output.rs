use super::{CoreError, Result};

/// Convert packed float sRGB triples to packed device RGB in [0, 1].
/// Called concurrently on independent rows before rounding to bytes. Fill
/// the full destination or return an error to abandon the render.
pub type OutputTransform<'a> = dyn Fn(&[f32], &mut [f32]) -> Result<()> + Sync + 'a;

/// Per-worker row storage. The regular path has no intermediate allocation.
pub(super) struct Row<'a> {
    transform: Option<&'a OutputTransform<'a>>,
    source: Vec<f32>,
    device: Vec<f32>,
}

impl<'a> Row<'a> {
    pub(super) fn new(transform: Option<&'a OutputTransform<'a>>, width: usize) -> Self {
        let len = if transform.is_some() { width * 3 } else { 0 };
        Self {
            transform,
            source: vec![0.; len],
            device: vec![0.; len],
        }
    }

    #[inline]
    pub(super) fn push(&mut self, x: usize, rgb: [f32; 3], pixel: &mut [u8]) {
        if self.transform.is_some() {
            self.source[x * 3..x * 3 + 3].copy_from_slice(&rgb);
        } else {
            quantize(pixel, &rgb);
        }
    }

    pub(super) fn finish(&mut self, row: &mut [u8]) -> Result<()> {
        if let Some(transform) = self.transform {
            self.device.fill(f32::NAN);
            transform(&self.source, &mut self.device)?;
            if !self.device.iter().all(|v| (0.0..=1.0).contains(v)) {
                return Err(CoreError::OutputColor("Invalid device RGB row".into()));
            }
            for (pixel, rgb) in row.chunks_exact_mut(4).zip(self.device.chunks_exact(3)) {
                quantize(pixel, rgb);
            }
        }
        Ok(())
    }
}

#[inline]
fn quantize(pixel: &mut [u8], rgb: &[f32]) {
    pixel[0] = (rgb[0] * 255.0 + 0.5) as u8;
    pixel[1] = (rgb[1] * 255.0 + 0.5) as u8;
    pixel[2] = (rgb[2] * 255.0 + 0.5) as u8;
    pixel[3] = 255;
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
