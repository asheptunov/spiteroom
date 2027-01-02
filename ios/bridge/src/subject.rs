//! Subject selection on the already-developed final frame. The iPad model
//! produces coverage in that frame, and the shared mask engine owns storage,
//! crop remapping and local adjustments.

use rpe_core::{
    render::bounded_preview::BoundedPreview, CombineOp, CpuRenderer, DecodedRaw, DevelopSettings,
    MaskComponent, MaskGeometry, RasterSource, RenderedImage,
};
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_INFERENCE_DIM: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Subject,
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionError {
    Cancelled,
    NoSubject,
    InvalidCoverage,
    Render,
    Vision,
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "Selection cancelled",
            Self::NoSubject => "No subject detected",
            Self::InvalidCoverage => "Subject coverage did not match the photo",
            Self::Render => "Could not render the photo for selection",
            Self::Vision => "Subject selection failed",
        })
    }
}

impl std::error::Error for SelectionError {}

pub trait Foreground {
    /// Return a soft, top-to-bottom mask at the image's exact dimensions.
    fn coverage(
        &self,
        image: &RenderedImage,
        cancel: &AtomicBool,
    ) -> Result<Vec<f32>, SelectionError>;
}

#[cfg(target_os = "ios")]
pub struct Vision;

#[cfg(target_os = "ios")]
impl Foreground for Vision {
    fn coverage(
        &self,
        image: &RenderedImage,
        cancel: &AtomicBool,
    ) -> Result<Vec<f32>, SelectionError> {
        extern "C" {
            fn spiteroom_subject_coverage(
                rgba: *const u8,
                width: usize,
                height: usize,
                coverage: *mut f32,
                cancelled: extern "C" fn(*const std::ffi::c_void) -> bool,
                context: *const std::ffi::c_void,
            ) -> i32;
        }
        extern "C" fn cancelled(context: *const std::ffi::c_void) -> bool {
            // The synchronous adapter drains its cancellation queue before
            // returning, so this borrow outlives every callback.
            unsafe { &*context.cast::<AtomicBool>() }.load(Ordering::Relaxed)
        }
        let count = pixel_count(image)?;
        let mut coverage = vec![0.0; count];
        // The native adapter borrows both contiguous buffers synchronously.
        match unsafe {
            spiteroom_subject_coverage(
                image.rgba.as_ptr(),
                image.width,
                image.height,
                coverage.as_mut_ptr(),
                cancelled,
                (cancel as *const AtomicBool).cast(),
            )
        } {
            0 => Ok(coverage),
            2 => Err(SelectionError::NoSubject),
            3 => Err(SelectionError::Cancelled),
            _ => Err(SelectionError::Vision),
        }
    }
}

fn pixel_count(image: &RenderedImage) -> Result<usize, SelectionError> {
    let count = image
        .width
        .checked_mul(image.height)
        .filter(|count| *count > 0 && count.checked_mul(4) == Some(image.rgba.len()))
        .ok_or(SelectionError::InvalidCoverage)?;
    if image.width > u32::MAX as usize || image.height > u32::MAX as usize {
        return Err(SelectionError::InvalidCoverage);
    }
    Ok(count)
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), SelectionError> {
    if cancel.load(Ordering::Relaxed) {
        Err(SelectionError::Cancelled)
    } else {
        Ok(())
    }
}

/// Render at a bounded sensor resolution using the same settings as the
/// selection click. Rendering applies RAW orientation and the captured crop;
/// no second orientation or crop transform is needed for the model input.
pub fn render_input(
    renderer: &CpuRenderer,
    raw: &DecodedRaw,
    settings: &DevelopSettings,
    cancel: &AtomicBool,
) -> Result<RenderedImage, SelectionError> {
    check_cancel(cancel)?;
    let mut preview = BoundedPreview::new(MAX_INFERENCE_DIM, MAX_INFERENCE_DIM * MAX_INFERENCE_DIM)
        .map_err(|_| SelectionError::Render)?;
    let result = preview
        .prepare(renderer, raw, settings, Some(cancel))
        .and_then(|head| {
            preview
                .render(renderer, &head, raw, settings, Some(cancel))
                .ok()
                .flatten()
        });
    check_cancel(cancel)?;
    result.ok_or(SelectionError::Render)
}

pub fn select(
    model: &impl Foreground,
    image: &RenderedImage,
    settings: &DevelopSettings,
    frame: u32,
    target: Target,
    cancel: &AtomicBool,
) -> Result<MaskComponent, SelectionError> {
    check_cancel(cancel)?;
    let count = pixel_count(image)?;
    let coverage = model.coverage(image, cancel);
    // Vision is synchronous and can finish after a request was cancelled.
    check_cancel(cancel)?;
    let coverage = coverage?;
    if coverage.len() != count || coverage.iter().any(|value| !value.is_finite()) {
        return Err(SelectionError::InvalidCoverage);
    }
    if !coverage.iter().any(|&value| value >= 0.5 / 255.0) {
        return Err(SelectionError::NoSubject);
    }
    let source = match target {
        Target::Subject => RasterSource::Subject,
        Target::Background => RasterSource::Background,
    };
    let mut geometry = MaskGeometry::raster_from_coverage_with_source(
        image.width as u32,
        image.height as u32,
        &coverage,
        Some(source),
    )
    .with_frame(frame);
    // Invert the quantized subject bytes for an exact complement, including
    // the midpoint at which independent rounding can differ by one.
    if target == Target::Background {
        if let MaskGeometry::Raster { data, .. } = &mut geometry {
            for byte in data {
                *byte = 255 - *byte;
            }
        }
    }
    check_cancel(cancel)?;
    Ok(MaskComponent::anchored(
        geometry,
        CombineOp::Add,
        settings.crop.unwrap_or_default(),
    ))
}
