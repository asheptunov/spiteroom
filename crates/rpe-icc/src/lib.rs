//! Headless ICC transforms on packed, encoded floating-point RGB.
//! Compile a transform once and share it across rows and render workers.
//! Transforms do no file access, profile discovery or implicit profile fallback.
//! Desktop callers can separately request a snapshot of a display profile.

#[cfg(all(feature = "system-display", any(windows, target_os = "macos")))]
pub mod monitor;

use moxcms::{ColorProfile, Layout, RenderingIntent, TransformF32Executor, TransformOptions};
use std::sync::Arc;

mod profile;
pub use profile::{Profile, MAX_PROFILE_BYTES};

/// Matrix/TRC profiles share one transform for both intents. LUT profiles
/// require the specific tables for the requested intent and direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Intent {
    RelativeColorimetric,
    Perceptual,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("ICC profile exceeds the size limit")]
    TooLarge,
    #[error("Malformed ICC header, tag directory or color data")]
    Malformed,
    #[error("Expected an RGB matrix/TRC or LUT profile with XYZ or Lab connection space")]
    Unsupported,
    #[error("An output device profile cannot be the display profile")]
    WrongDisplayClass,
    #[error("ICC profile lacks the required {0} transform")]
    MissingTable(&'static str),
    #[error("ICC color management failed: {0}")]
    Cms(#[from] moxcms::CmsError),
    #[error("Expected equally sized packed RGB rows")]
    RowLength,
    #[error("Expected finite encoded sRGB samples in [0, 1]")]
    InvalidSample,
    #[error("ICC transform produced a non-finite sample")]
    InvalidResult,
}

/// A prepared conversion to an output or display profile, optionally via
/// a bounded proof device. Cloning shares the underlying read-only tables.
#[derive(Clone)]
pub struct Transform {
    forward: Arc<TransformF32Executor>,
    simulate: Option<Arc<TransformF32Executor>>,
}

fn build(
    source: &ColorProfile,
    destination: &ColorProfile,
    intent: Intent,
) -> Result<Arc<TransformF32Executor>, Error> {
    let options = TransformOptions {
        rendering_intent: match intent {
            Intent::RelativeColorimetric => RenderingIntent::RelativeColorimetric,
            Intent::Perceptual => RenderingIntent::Perceptual,
        },
        prefer_fixed_point: false,
        allow_use_cicp_transfer: false,
        ..Default::default()
    };
    Ok(source.create_transform_f32(Layout::Rgb, destination, Layout::Rgb, options)?)
}

impl Transform {
    /// Convert unquantized encoded sRGB to encoded output-device RGB.
    pub fn output(profile: &Profile, intent: Intent) -> Result<Self, Error> {
        profile.require_output(intent)?;
        Ok(Self {
            forward: build(&ColorProfile::new_srgb(), &profile.inner, intent)?,
            simulate: None,
        })
    }

    /// Convert to explicitly managed display RGB. The caller must ensure
    /// there is no second color conversion downstream.
    pub fn display(profile: &Profile, intent: Intent) -> Result<Self, Error> {
        profile.require_display()?;
        Self::output(profile, intent)
    }

    /// Convert to the proof device using the chosen output intent, then
    /// simulate those device values colorimetrically on the display. None
    /// explicitly selects sRGB as the display. No paper or ink simulation.
    pub fn proof(
        proof: &Profile,
        display: Option<&Profile>,
        intent: Intent,
    ) -> Result<Self, Error> {
        let relative = Intent::RelativeColorimetric;
        proof.require_reverse()?;
        if let Some(display) = display {
            display.require_display()?;
            display.require_output(relative)?;
        }
        let mut transform = Self::output(proof, intent)?;
        let srgb = ColorProfile::new_srgb();
        transform.simulate = Some(build(
            &proof.inner,
            display.map_or(&srgb, |p| &p.inner),
            relative,
        )?);
        Ok(transform)
    }

    /// Consume one row of packed RGB triples before 8-bit quantization.
    /// Input must be finite and in [0, 1]. Device RGB is bounded to [0, 1]
    /// after each transform. The CMS can also limit channels internally.
    /// Discard the destination on failure. Empty rows are valid.
    pub fn apply(&self, source: &[f32], destination: &mut [f32]) -> Result<(), Error> {
        if source.len() != destination.len() || !source.len().is_multiple_of(3) {
            return Err(Error::RowLength);
        }
        if !source.iter().all(|v| (0.0..=1.0).contains(v)) {
            return Err(Error::InvalidSample);
        }
        const BLOCK: usize = 256 * 3;
        let mut device = [0.0; BLOCK];
        for (src, dst) in source.chunks(BLOCK).zip(destination.chunks_mut(BLOCK)) {
            if let Some(simulate) = &self.simulate {
                let proof = &mut device[..src.len()];
                self.forward.transform(src, proof)?;
                bound(proof)?;
                simulate.transform(proof, dst)?;
            } else {
                self.forward.transform(src, dst)?;
            }
            bound(dst)?;
        }
        Ok(())
    }
}

fn bound(row: &mut [f32]) -> Result<(), Error> {
    for v in row {
        if !v.is_finite() {
            return Err(Error::InvalidResult);
        }
        *v = v.clamp(0., 1.);
    }
    Ok(())
}
