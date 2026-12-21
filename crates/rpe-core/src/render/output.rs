use super::*;

/// Convert packed float sRGB triples to packed device RGB in [0, 1].
/// Called concurrently on independent rows before rounding to bytes. Fill
/// the full destination or return an error to abandon the render.
pub type OutputTransform<'a> = dyn Fn(&[f32], &mut [f32]) -> Result<()> + Sync + 'a;

/// Keep only the trimmed first image while developing a large second one.
pub(super) fn separate_previews<'a>(
    render: impl Fn(Option<&'a OutputTransform<'a>>) -> Result<Option<RenderedImage>>,
    convert: &'a OutputTransform<'a>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<(RenderedImage, RenderedImage)>> {
    let Some(original) = render(None)? else {
        return Ok(None);
    };
    if is_cancelled(cancel) {
        return Ok(None);
    }
    Ok(render(Some(convert))?
        .filter(|_| !is_cancelled(cancel))
        .map(|display| (original, display)))
}

/// Managed previews also retain sRGB for the picker, histogram and overlays.
/// Both byte buffers are final outputs. Only the active rows need float storage.
#[derive(Default)]
pub(super) struct Target<'a> {
    pub convert: Option<&'a OutputTransform<'a>>,
    pub original: Option<&'a mut RenderedImage>,
}

impl<'a> Target<'a> {
    pub fn single(convert: Option<&'a OutputTransform<'a>>) -> Self {
        Self {
            convert,
            original: None,
        }
    }

    pub fn rows<'b>(
        &'b mut self,
        rgba: &'b mut [u8],
        width: usize,
        top: usize,
    ) -> impl IndexedParallelIterator<Item = (&'b mut [u8], Option<&'b mut [u8]>)> {
        use rayon::iter::Either;
        let stride = width * 4;
        let bytes = rgba.len();
        let rows = rgba.par_chunks_mut(stride);
        if let Some(image) = &mut self.original {
            let start = top * stride;
            let paired = image.rgba[start..start + bytes].par_chunks_mut(stride);
            Either::Left(rows.zip(paired.map(Some)))
        } else {
            Either::Right(rows.map(|row| (row, None)))
        }
    }
}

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

    pub(super) fn finish(&mut self, row: &mut [u8], original: Option<&mut [u8]>) -> Result<()> {
        if let Some(transform) = self.transform {
            if let Some(bytes) = original {
                for (pixel, rgb) in bytes.chunks_exact_mut(4).zip(self.source.chunks_exact(3)) {
                    quantize(pixel, rgb);
                }
            }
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

// Retain the fractional sample for the ICC transform. Only the standard
// sharpening decision uses byte values. A large move near a half-code
// boundary can lose the last bit when added to a float, so keep the
// result within the rounding interval of the sharpened byte.
fn corrected(value: f32, target: u8) -> f32 {
    let scaled = value * 255.;
    let from = (scaled + 0.5) as u8;
    if from == target {
        return value;
    }
    const LIMIT: f32 = 0.5 - 255. * f32::EPSILON;
    let fraction = (scaled - f32::from(from)).clamp(-LIMIT, LIMIT);
    ((f32::from(target) + fraction) / 255.).clamp(0., 1.)
}

/// Sharpen overlapping strips, retaining float RGB only for the current
/// strip. Discard padding before conversion, so the transform sees every
/// output row exactly once and never sees the sharpening support rows.
pub(super) fn sharpened(
    working: &WorkingImage,
    settings: &DevelopSettings,
    locals: &[LocalPass<'_>],
    global: Option<SharpenPass>,
    pixel: impl Fn(usize, usize) -> [f32; 3] + Sync,
    mut output: Target<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<RenderedImage>> {
    let (width, height) = (working.width, working.height);
    let pad = locals
        .iter()
        .filter_map(|m| m.sharpen.as_ref())
        .chain(&global)
        .map(|pass| gaussian_half_width(pass.sigma) + usize::from(pass.mask_threshold.is_some()))
        .sum::<usize>();
    let mut rgba = vec![0; 4 * width * height];
    const ROWS: usize = 256;
    let mut source = Vec::new();
    let mut previous_start = 0;
    let mut previous_end = 0;
    for top in (0..height).step_by(ROWS) {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        let bottom = height.min(top + ROWS);
        let start = top.saturating_sub(pad);
        let end = height.min(bottom + pad);
        let rows = end - start;
        // Adjacent strips need the same unsharpened pixels for both sides
        // of the seam. Move that overlap instead of developing it twice.
        source.copy_within((start - previous_start) * width.., 0);
        source.resize(width * rows, [0.; 3]);
        let mut strip = RenderedImage {
            width,
            height: rows,
            rgba: vec![0; 4 * width * rows],
        };
        source
            .par_chunks_mut(width)
            .zip(strip.rgba.par_chunks_mut(4 * width))
            .enumerate()
            .for_each(|(y, (samples, row))| {
                if is_cancelled(cancel) {
                    return;
                }
                for (x, (rgb, px)) in samples.iter_mut().zip(row.chunks_exact_mut(4)).enumerate() {
                    if start + y >= previous_end {
                        *rgb = pixel(x, start + y);
                    }
                    quantize(px, rgb);
                }
            });
        previous_start = start;
        previous_end = end;
        if is_cancelled(cancel)
            || sharpen_locals(&mut strip, start * width, locals, settings, cancel).is_none()
        {
            return Ok(None);
        }
        if let Some(pass) = &global {
            if pass.apply(&mut strip, settings, cancel).is_none() {
                return Ok(None);
            }
        }
        let convert = output.convert;
        output
            .rows(&mut rgba[4 * top * width..4 * bottom * width], width, top)
            .enumerate()
            .try_for_each_init(
                || Row::new(convert, width),
                |line, (y, (row, original))| {
                    if is_cancelled(cancel) {
                        return Ok(());
                    }
                    let offset = (top - start + y) * width;
                    if let Some(bytes) = original {
                        bytes.copy_from_slice(&strip.rgba[4 * offset..4 * (offset + width)]);
                    }
                    for (x, rgb) in line.source.chunks_exact_mut(3).enumerate() {
                        let i = offset + x;
                        for (k, v) in rgb.iter_mut().enumerate() {
                            *v = corrected(source[i][k], strip.rgba[4 * i + k]);
                        }
                    }
                    line.finish(row, None)
                },
            )?;
    }
    Ok((!is_cancelled(cancel)).then_some(RenderedImage {
        width,
        height,
        rgba,
    }))
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
